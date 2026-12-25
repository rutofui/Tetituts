//! Perintah pairing dan penerapan hasilnya, termasuk kedaluwarsa kepercayaan sementara.

use super::*;

impl Engine {
    pub(super) fn cmd_open_pairing(&mut self) -> Result<Reply, EngineError> {
        if !self.core.settings.listening || self.core.net.listening_port().is_none() {
            return Err(invalid(
                "Enable incoming connections before allowing pairing.",
            ));
        }
        let now = self.now();
        self.core.pairing.open(now)?;
        // Jaring pengaman K30-16: gerbang transport selalu bertenggat sama dengan jendela.
        if !self.core.gate.is_open() {
            let unix = self.core.clock.unix_ms();
            if let Some(until) = self.core.pairing.view(now, unix).open_until {
                let left = Duration::from_millis(until.saturating_sub(unix));
                self.core.gate.open_until(Instant::now() + left);
            }
        }
        self.dirty();
        Ok(Reply::Done)
    }

    pub(super) fn cmd_close_pairing(&mut self) -> Result<Reply, EngineError> {
        let now = self.now();
        let outs = self.core.pairing.close(now);
        self.apply_pairing(outs);
        self.core.gate.close();
        self.dirty();
        Ok(Reply::Done)
    }

    pub(super) fn cmd_pair_with(&mut self, endpoint: api::Endpoint) -> Result<Reply, EngineError> {
        let target = match &endpoint {
            api::Endpoint::Ip(s) => Some(
                RouteTarget::parse_input(s, api::DEFAULT_PORT)
                    .map_err(|e| invalid(e.to_string()))?,
            ),
            api::Endpoint::Ble(_) => None,
        };
        let now = self.now();
        let attempt = self.core.pairing.next_attempt();
        self.core.pairing.expect_outbound(attempt, now)?;
        if let Err(e) = self.core.net.start_pair_outbound(&endpoint, attempt) {
            // Lepas penantian lewat jalur normal, tanpa `PairingResult` ke UI (perintah sendiri gagal).
            let outs = self.core.pairing.on_net(
                PairNetEvent::OutboundFailed {
                    attempt,
                    error: DialError {
                        kind: io::ErrorKind::Other,
                        unknown_ca: false,
                        duplicate: false,
                        detail: e.code.clone(),
                    },
                },
                now,
            );
            let outs = outs
                .into_iter()
                .filter(|o| !matches!(o, PairingOut::Result { .. }))
                .collect();
            self.apply_pairing(outs);
            return Err(e);
        }
        self.core.pairing.dial_started(attempt);
        if let Some(t) = target {
            self.core.pair_targets.insert(attempt, t);
        }
        self.dirty();
        Ok(Reply::Attempt { attempt })
    }

    pub(super) fn cmd_accept_pairing(
        &mut self,
        attempt: u64,
        before: Option<crate::proto::Perms>,
        perms: crate::proto::Perms,
        make_controller: bool,
        request: Option<api::PairingRequest>,
    ) -> Result<Reply, EngineError> {
        // A dialog can open from an older snapshot even when the revocation
        // completed before this pairing began. Compare on the actor, where
        // the attempt selects the peer. Never take an identity from the UI.
        if let Some(peer) = self.core.pair_peers.get(&attempt) {
            if self.core.trust.get(peer).map(|p| p.perms) != before {
                let now = self.now();
                let outs = self.core.pairing.cancel_access_change(attempt, now);
                self.apply_pairing(outs);
                return Err(engine_err(
                    api::codes::SETTINGS_CONFLICT,
                    "Access changed. Pair again to review the current access.",
                ));
            }
        }
        self.cmd_confirm_pairing(attempt, true, perms, make_controller, request)
    }

    pub(super) fn cmd_confirm_pairing(
        &mut self,
        attempt: u64,
        accept: bool,
        perms: crate::proto::Perms,
        make_controller: bool,
        request: Option<api::PairingRequest>,
    ) -> Result<Reply, EngineError> {
        if let Some(r) = request {
            if !accept
                || !r.is_consistent()
                || (r.control && !(make_controller || self.core.settings.controller))
                || (r.shared_pointer && !perms.control)
                || r.clipboard != perms.clip_read
                || r.files != perms.files_send
                || r.clipboard_return != (perms.clip_read && perms.clip_write)
                || r.files_return != (perms.files_send && perms.files_receive)
            {
                return Err(invalid(
                    "Check the pairing request and the access on this computer.",
                ));
            }
        }
        let now = self.now();
        // Alamat Manual ke-9 ditolak, bukan mengusir yang lama: pairing
        // dibatalkan lewat jalur penolakan biasa lalu perintah ini gagal.
        let full = accept
            && match (
                self.core.pair_peers.get(&attempt),
                self.core.pair_targets.get(&attempt),
            ) {
                (Some(peer), Some(target)) => {
                    manual_full(&self.core.net.persisted_addresses(*peer), target)
                }
                _ => false,
            };
        if full {
            let outs = self
                .core
                .pairing
                .confirm(attempt, false, perms, false, None, now)?;
            self.apply_pairing(outs);
            return Err(engine_err(
                err::MANUAL_FULL,
                "That computer already has 8 manual addresses. Remove one before adding another.",
            ));
        }
        let outs =
            self.core
                .pairing
                .confirm(attempt, accept, perms, make_controller, request, now)?;
        self.apply_pairing(outs);
        // Expiry and failed confirmations have already removed the attempt.
        // A newly approved choice supersedes older links still waiting for
        // an ACK, even if their reply arrives before this one is stored.
        if let (true, Some(&peer)) = (accept, self.core.pair_peers.get(&attempt)) {
            self.cancel_pairing_for(peer, Some(attempt));
        }
        Ok(Reply::Done)
    }

    /// Setelah perubahan lokal tersimpan, keputusan lama untuk sidik jari
    /// yang sama tidak boleh memulihkan izin atau entri yang sudah dihapus.
    pub(super) fn cancel_pairing_for(&mut self, peer: DeviceId, keep: Option<u64>) {
        let attempts: Vec<_> = self
            .core
            .pair_peers
            .iter()
            .filter_map(|(&attempt, &id)| (id == peer && Some(attempt) != keep).then_some(attempt))
            .collect();
        let now = self.now();
        for attempt in attempts {
            let outs = self.core.pairing.cancel_access_change(attempt, now);
            self.apply_pairing(outs);
        }
    }

    /// Terapkan keluaran `PairingFlow` secara berurutan.
    pub(super) fn apply_pairing(&mut self, outs: Vec<PairingOut>) {
        let now = self.now();
        let mut save_failed: Option<u64> = None;
        for out in outs {
            match out {
                PairingOut::Prompt {
                    attempt,
                    name,
                    code,
                    fingerprint,
                    initiator,
                    supports_requests,
                } => {
                    if let Ok(id) = api::hexid::decode::<32>(&fingerprint) {
                        self.core.pair_peers.insert(attempt, id);
                    }
                    let _ = self.core.out.send(EngineEvent::PairingPrompt {
                        attempt,
                        name,
                        code,
                        fingerprint,
                        initiator,
                        supports_requests,
                    });
                }
                PairingOut::Review { attempt, request } => {
                    let _ = self
                        .core
                        .out
                        .send(EngineEvent::PairingReview { attempt, request });
                }
                PairingOut::Paired(p) => {
                    let attempt = p.attempt;
                    // Admission already closed on Confirm. A later window
                    // may have been opened while waiting for this ACK.
                    let inbound = p.inbound;
                    if self.store_paired(p, now).is_err() {
                        if let Some(id) = inbound {
                            self.core.pairing.save_failed(id);
                        }
                        save_failed = Some(attempt);
                    }
                }
                PairingOut::Result {
                    attempt,
                    ok,
                    peer,
                    why,
                } => {
                    self.core.pair_peers.remove(&attempt);
                    self.core.pair_targets.remove(&attempt);
                    let (ok, why) = if ok && save_failed == Some(attempt) {
                        (false, Some(notice::STORE_FAILED.to_string()))
                    } else {
                        (ok, why)
                    };
                    self.core.pairing.record_result(attempt, ok, why.as_deref());
                    let _ = self.core.out.send(EngineEvent::PairingResult {
                        attempt,
                        ok,
                        peer,
                        why,
                    });
                }
                PairingOut::WindowClosed(_reason) => {
                    self.core.gate.close();
                    self.dirty();
                }
                PairingOut::Dirty => self.dirty(),
            }
        }
        self.dirty();
    }

    /// Simpan hasil pairing: entri kepercayaan + izin + peran + (pemrakarsa) alamat,
    /// Publikasikan trust hanya setelah store menyimpan peers, serta peran controller
    /// dalam transaksi yang sama bila peran berubah.
    pub(super) fn store_paired(&mut self, p: PairedPeer, now: Instant) -> Result<(), EngineError> {
        let id = p.paired.fingerprint;
        if id == self.core.id {
            return Err(invalid("You cannot pair this computer with itself."));
        }
        let mut tp = TrustedPeer::new(
            p.paired.peer_cert.clone(),
            clamp_bytes(&p.paired.name, MAX_NAME_BYTES),
            p.perms,
        )
        .map_err(|e| invalid(format!("Invalid certificate: {:?}", e.kind())))?;
        if tp.id != id {
            return Err(invalid("The fingerprint does not match the certificate."));
        }
        tp.pending = p.paired.pending;
        tp.added_at = self.unix_secs();
        let old = self.core.trust.get(&id);
        // Persist this with the pairing itself. The remote OS is known
        // only at Hello, which can arrive after the next app startup.
        tp.awaiting_peer_os = old.as_ref().is_none_or(|o| o.awaiting_peer_os);
        if let Some(o) = &old {
            tp.options = o.options;
            tp.addresses = o.addresses.clone();
            // pairing ulang peer yang sudah terkonfirmasi tidak turun ke `pending`
            // (dengan `added_at` lama entri itu langsung kedaluwarsa setelah restart).
            tp.pending &= o.pending;
            if !tp.pending {
                tp.added_at = o.added_at;
            }
        }
        let new_settings = (p.make_controller && !self.core.settings.controller).then(|| {
            let mut s = self.core.settings.clone();
            s.version = api::SETTINGS_VERSION;
            s.controller = true;
            s
        });
        if let Some(settings) = &new_settings {
            validate_settings(settings)?;
        }
        // `add_manual` memutasi `net` sebelum simpan; dipulihkan bila simpan gagal.
        let routes_before = self.core.net.checkpoint_routes();
        if let (None, Some(target)) = (p.inbound, &p.dialed) {
            let have = self.core.net.persisted_addresses(id);
            let manual = have
                .iter()
                .filter(|a| !a.starts_with(REMEMBERED_PREFIX))
                .count();
            if have.iter().any(|a| *a == target.to_string()) || manual < MAX_MANUAL_TARGETS {
                self.core.net.add_manual(id, target.clone());
            } else {
                self.notice(
                    notice::MANUAL_FULL,
                    "That computer has reached its manual address limit. The new address was not added.",
                );
            }
        }
        let pending = tp.pending;
        if let Err(error) = self.commit_peers(Some(tp), new_settings.as_ref()) {
            self.core.net.rollback_routes(routes_before);
            self.notice(notice::STORE_FAILED, "Could not save the pairing.");
            return Err(storage_err(&error));
        }
        if let Some(settings) = new_settings {
            self.apply_committed_settings(settings)?;
        }
        self.core
            .net
            .refresh_lan_routes(id, &crate::discovery::id8_of(&id));
        let e = self.entry_mut(id);
        e.pending_deadline = pending.then_some(now + PENDING_TTL);
        e.last_error = None;
        e.dial.hold = false;
        e.dial.forced = p.inbound.is_none() && e.live.is_none();
        e.dial.backoff.reset();
        if let Some(previous) = old {
            self.apply_committed_perms(id, previous.perms, p.perms);
        } else {
            self.core.peers_dirty = true;
            self.dirty();
        }
        Ok(())
    }

    /// Hapus entri `pending`: ditolak `unknown_ca` atau kedaluwarsa 10 menit.
    pub(super) fn remove_pending(&mut self, peer: DeviceId, message: &str) {
        let Some(tp) = self.core.trust.get(&peer) else {
            return;
        };
        if !tp.pending {
            return;
        }
        let remaining = self.records_without(peer);
        // Kepercayaan dicabut di memori apa pun hasil simpan (lebih aman).
        self.core.trust.remove(&peer);
        if self.core.store.save_peers(&remaining).is_err() {
            self.notice(
                notice::STORE_FAILED,
                "Could not save the removal of the pending pairing.",
            );
        }
        self.remove_peer_state(peer, ByeReason::Revoked);
        self.notice(notice::PAIR_INCOMPLETE, message);
    }

    pub(super) fn expire_pending(&mut self, now: Instant) {
        let expired: Vec<DeviceId> = self
            .core
            .peers
            .iter()
            .filter(|(_, e)| e.live.is_none() && e.pending_deadline.is_some_and(|d| now >= d))
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.remove_pending(
                id,
                "Pairing was not confirmed within 10 minutes. The entry was removed.",
            );
        }
    }
}
