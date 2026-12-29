//! Keputusan kepercayaan, izin dan opsi koneksi per perangkat.

use super::*;
use crate::proto::Perms;

/// Muat entri kepercayaan satu per satu (K30-21): entri rusak atau id ganda
/// DIBUANG (bukan gagal total); jumlah yang dibuang dikembalikan untuk `Notice`.
pub(crate) fn load_trust(records: &[api::PeerRecord]) -> (TrustStore, usize) {
    let trust = TrustStore::new();
    let mut dropped = 0;
    for r in records {
        match TrustedPeer::from_record(r) {
            Ok(p) if !trust.contains(&p.id) => {
                trust.insert(p);
            }
            _ => dropped += 1,
        }
    }
    (trust, dropped)
}

impl Engine {
    pub(super) fn require_peer(&self, peer: &DeviceId) -> Result<TrustedPeer, EngineError> {
        self.core.trust.get(peer).ok_or_else(|| {
            engine_err(
                api::codes::UNKNOWN_PEER,
                "That computer is unknown or has been forgotten.",
            )
        })
    }

    pub(super) fn require_live(&self, peer: &DeviceId) -> Result<(), EngineError> {
        self.require_peer(peer)?;
        let up = self.core.exposed(peer).is_some();
        if up {
            Ok(())
        } else {
            Err(engine_err(err::OFFLINE, "The computer is not connected."))
        }
    }

    /// Hanya aktor yang mengubah trust. Pekerja jabat tangan tetap bisa membacanya
    /// selama I/O, jadi keputusan pengguna dan alamat baru diterapkan setelah simpan.
    pub(super) fn commit_peers(
        &mut self,
        mut candidate: Option<TrustedPeer>,
        settings: Option<&Settings>,
    ) -> io::Result<()> {
        let mut records = self.core.trust.to_records();
        if let Some(peer) = candidate.as_mut() {
            peer.options.files = peer.options.files.for_permissions(peer.perms);
            peer.addresses = self.core.net.persisted_addresses(peer.id);
            match records.binary_search_by_key(&peer.id, |r| r.id) {
                Ok(i) => records[i] = peer.to_record(),
                Err(i) => records.insert(i, peer.to_record()),
            }
        }
        let mut changed_addresses = Vec::new();
        for record in &mut records {
            if candidate.as_ref().is_some_and(|p| p.id == record.id) {
                continue;
            }
            let addresses = self.core.net.persisted_addresses(record.id);
            if addresses != record.addresses {
                record.addresses = addresses.clone();
                changed_addresses.push((record.id, addresses));
            }
        }
        match settings {
            Some(settings) => self.core.store.save_pairing(&records, settings)?,
            None => self.core.store.save_peers(&records)?,
        }
        if let Some(peer) = candidate {
            self.core.trust.insert(peer);
        }
        for (id, addresses) in changed_addresses {
            let _ = self.core.trust.update(&id, |p| p.addresses = addresses);
        }
        Ok(())
    }

    pub(super) fn trusted_id8(&self) -> BTreeMap<String, DeviceId> {
        self.core
            .trust
            .snapshot()
            .keys()
            .map(|id| (crate::discovery::id8_of(id), *id))
            .collect()
    }

    pub(super) fn entry_mut(&mut self, peer: DeviceId) -> &mut PeerEntry {
        let cfg = self.core.backoff_cfg;
        self.core
            .peers
            .entry(peer)
            .or_insert_with(|| PeerEntry::new(peer, cfg))
    }

    pub(super) fn push_peer_params(&mut self, peer: DeviceId) {
        let Some(e) = self.core.peers.get(&peer) else {
            return;
        };
        let (Some(live), Some(h)) = (e.live.as_ref().filter(|l| l.exposed), e.last_hello.as_ref())
        else {
            return;
        };
        let Some(tp) = self.core.trust.get(&peer) else {
            return;
        };
        let cmd = CtlCmd::PeerParams {
            peer,
            gen: live.gen,
            input_ready: h.caps.contains(Caps::CONTROL_TARGET),
            pointer_absolute: h.caps.contains(Caps::POINTER_ABSOLUTE),
            swap_ctrl_cmd: tp.options.swap_ctrl_cmd,
            broadcast_approved: h.perms.broadcast
                && h.perms.control
                && h.caps.contains(Caps::BROADCAST_TARGET),
            monitors: h.monitors.clone(),
            shared: self.is_shared_peer(peer),
        };
        self.ctl_cmd(cmd);
    }

    pub(super) fn cmd_connect(&mut self, peer: DeviceId) -> Result<Reply, EngineError> {
        self.require_peer(&peer)?;
        let e = self.entry_mut(peer);
        if e.live.is_none() {
            e.dial.hold = false;
            e.dial.forced = true;
            e.dial.backoff.reset();
        }
        self.dirty();
        Ok(Reply::Done)
    }

    pub(super) fn cmd_disconnect(&mut self, peer: DeviceId) -> Result<Reply, EngineError> {
        self.require_peer(&peer)?;
        let e = self.entry_mut(peer);
        e.dial.hold = true;
        e.paths = Default::default();
        e.dial.stop_retries();
        e.dial.forced = false;
        self.end_session(peer, Some(ByeReason::Shutdown), CloseWhy::Local);
        self.dirty();
        Ok(Reply::Done)
    }

    /// Manual removal saves first. Expired pairings revoke trust even if saving fails.
    pub(super) fn records_without(&self, peer: DeviceId) -> Vec<api::PeerRecord> {
        let mut records = self.core.trust.to_records();
        records.retain(|r| r.id != peer);
        records
    }

    pub(super) fn cmd_forget(&mut self, peer: DeviceId) -> Result<Reply, EngineError> {
        self.require_peer(&peer)?;
        let remaining = self.records_without(peer);
        self.core
            .store
            .save_peers(&remaining)
            .map_err(|e| storage_err(&e))?;
        // T5: kait membatalkan transfer + melepas clipboard sebelum keadaan peer dibuang.
        self.forward_to_hooks(&Cmd::Forget { peer });
        self.core.trust.remove(&peer);
        self.remove_peer_state(peer, ByeReason::Revoked);
        Ok(Reply::Done)
    }

    /// Cabut seluruh state hidup peer yang kepercayaannya sudah dihapus: lease
    /// berakhir `Revoked`, sesi ditutup dengan `Bye`, rute dan entri dibuang.
    pub(super) fn remove_peer_state(&mut self, peer: DeviceId, bye: ByeReason) {
        self.cancel_pairing_for(peer, None);
        self.tgt_cmd(TgtCmd::EndPeer {
            peer,
            why: EndReason::Revoked,
        });
        self.end_session(peer, Some(bye), CloseWhy::Local);
        self.core.net.forget(peer);
        self.core.peers.remove(&peer);
        self.core.outgoing.remove(&peer);
        self.refresh_target_roster();
        self.core.peers_dirty = true;
        self.push_layout();
        self.dirty();
    }

    pub(super) fn cmd_edit_peer(
        &mut self,
        peer: DeviceId,
        edit: api::PeerEdit,
    ) -> Result<Reply, EngineError> {
        let current = self.require_peer(&peer)?;
        match edit {
            api::PeerEdit::Permissions(e) if e.before == current.perms => {
                self.cmd_set_perms(peer, e.after)
            }
            api::PeerEdit::Files(e) if e.before == current.options.files => {
                self.cmd_set_file_options(peer, e.after)
            }
            api::PeerEdit::Connection {
                auto_connect,
                swap_ctrl_cmd,
            } if auto_connect.before == current.options.auto_connect
                && swap_ctrl_cmd.before == current.options.swap_ctrl_cmd =>
            {
                self.cmd_set_peer_options(peer, auto_connect.after, swap_ctrl_cmd.after)
            }
            _ => Err(engine_err(
                api::codes::SETTINGS_CONFLICT,
                "These settings changed. Review the current values before trying again.",
            )),
        }
    }

    pub(super) fn cmd_set_perms(
        &mut self,
        peer: DeviceId,
        perms: Perms,
    ) -> Result<Reply, EngineError> {
        let mut candidate = self.require_peer(&peer)?;
        let old = candidate.perms;
        candidate.perms = perms;
        self.commit_peers(Some(candidate), None)
            .map_err(|e| storage_err(&e))?;
        if old != perms {
            self.cancel_pairing_for(peer, None);
        }
        self.apply_committed_perms(peer, old, perms);
        Ok(Reply::Done)
    }

    /// SetPerms dan pairing ulang hanya boleh mengubah sesi setelah izin tersimpan.
    pub(super) fn apply_committed_perms(&mut self, peer: DeviceId, old: Perms, perms: Perms) {
        if old.files_receive != perms.files_receive || old.files_send != perms.files_send {
            self.core.revoke_drags(peer);
        }
        if old.control && !perms.control {
            self.tgt_cmd(TgtCmd::EndPeer {
                peer,
                why: EndReason::Revoked,
            });
        } else if old.broadcast && !perms.broadcast {
            self.tgt_cmd(TgtCmd::EndBroadcast { peer });
        }
        if !perms.control {
            if let Some(live) = self.entry_mut(peer).live.as_mut() {
                live.advertised_routes.clear();
            }
        }
        self.refresh_target_roster();
        if let Some(live) = self.core.live(&peer) {
            // Hello sudah dibuat ketika sesi dimulai. Bila izin baru tidak bisa
            // dikirim berurutan sesudahnya, sesi baru akan membawa izin terkini.
            if old != perms
                && (!live.exposed || live.mux.send_msg(Message::PermsChanged { perms }).is_err())
            {
                self.end_session(peer, None, CloseWhy::Local);
            }
        }
        // `perms.control` saya ikut menentukan `shared` peer ini.
        self.push_peer_params(peer);
        // T5: kait membaca ulang izin (peer tersambung maupun terputus).
        self.forward_to_hooks(&Cmd::SetPerms { peer, perms });
        if !old.control && perms.control && !self.reconcile_layout(true) {
            self.send_layout_sync_to(peer);
        }
        // Roster tujuan memuat `files_receive` hub dari izin ini.
        self.core.peers_dirty = true;
        self.dirty();
    }

    pub(super) fn cmd_set_file_options(
        &mut self,
        peer: DeviceId,
        files: api::FileOptions,
    ) -> Result<Reply, EngineError> {
        let mut candidate = self.require_peer(&peer)?;
        if candidate.pending
            || (files.edge_send && files.cross_screen)
            || (files.on_contact && !files.edge_send)
            || ((files.edge_send || files.cross_screen) && !candidate.perms.files_send)
            || (files.allow_drop && !candidate.perms.files_receive)
            || (files.accept_direct && !candidate.perms.files_receive)
        {
            return Err(invalid("Allow the matching file access first."));
        }
        candidate.options.files = files;
        self.commit_peers(Some(candidate), None)
            .map_err(|e| storage_err(&e))?;
        self.core.revoke_drags(peer);
        self.dirty();
        Ok(Reply::Done)
    }

    pub(super) fn cmd_set_peer_options(
        &mut self,
        peer: DeviceId,
        auto_connect: bool,
        swap_ctrl_cmd: bool,
    ) -> Result<Reply, EngineError> {
        let mut candidate = self.require_peer(&peer)?;
        let old = candidate.options;
        // Save the user's keyboard choice and cancel the automatic
        // first-Hello mapping in the same transaction.
        candidate.awaiting_peer_os = false;
        candidate.options = PeerOptions {
            auto_connect,
            swap_ctrl_cmd,
            ..old
        };
        self.commit_peers(Some(candidate), None)
            .map_err(|e| storage_err(&e))?;
        if auto_connect && !old.auto_connect {
            let e = self.entry_mut(peer);
            e.dial.hold = false;
            e.dial.backoff.reset();
        }
        if !auto_connect {
            self.entry_mut(peer).paths = Default::default();
        }
        self.push_peer_params(peer);
        self.dirty();
        Ok(Reply::Done)
    }
}

impl PeerEntry {
    pub(super) fn new(id: DeviceId, backoff: BackoffCfg) -> Self {
        PeerEntry {
            id,
            live: None,
            paths: Default::default(),
            dial: DialState {
                backoff: Backoff::new(backoff),
                inflight: None,
                forced: false,
                hold: false,
            },
            last_hello: None,
            last_error: None,
            pending_deadline: None,
            roster_sent: None,
        }
    }
}
