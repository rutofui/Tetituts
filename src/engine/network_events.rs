//! Hasil pekerja jaringan, penemuan perangkat, dan jadwal probe Tailscale.

use super::*;

impl Engine {
    // ---- event masuk ----

    /// `Incoming`, `Dialed`, `DialFailed`, `DataConn`, `Pair`, `Lan`, `Tailscale`,
    /// `Diagnosis`, `LocalAddresses`, `ListenFailed`.
    pub(super) fn handle_net(&mut self, ev: NetEvent) {
        let now = self.now();
        if let NetEvent::Dialed { peer, attempt, .. } | NetEvent::DialFailed { peer, attempt, .. } =
            &ev
        {
            let Some(entry) = self.core.peers.get_mut(peer) else {
                return;
            };
            // A peer can be forgotten and paired again while a worker is
            // finishing. Never clear a newer attempt or report its errors.
            if entry
                .dial
                .inflight
                .take_if(|current| current.same_as(attempt))
                .is_none()
            {
                return;
            }
            self.core.snapshot.mark();
            if attempt.stopped() && matches!(ev, NetEvent::DialFailed { .. }) {
                return;
            }
        }
        match ev {
            NetEvent::Incoming { .. } | NetEvent::DataConn { .. } if self.lifecycle.fenced() => {}
            NetEvent::Incoming { remote, .. } if !self.core.net.current_incoming(remote) => {}
            NetEvent::Dialed {
                peer, ref target, ..
            } if self.lifecycle.fenced()
                || (matches!(target, RouteTarget::Ble(_))
                    && !self.core.net.current_ble_dial(peer)) => {}
            NetEvent::ListenFailed { listener, .. } | NetEvent::LocalAddresses { listener, .. }
                if !self.core.net.current_listener(&listener) => {}
            NetEvent::ListenFailed { error, detail, .. } => {
                self.notice(
                    notice::LISTEN_FAILED,
                    format!("The connection listener failed ({error:?}): {detail}"),
                );
                // Pendengar sudah berhenti: status harus jujur dan pengaktifan ulang harus
                // mengikat ulang, bukan menganggap port lama masih hidup.
                let _ = self.core.net.set_listening(false, 0);
                self.dirty();
            }
            NetEvent::Incoming { conn, peer, remote } if conn.is_standby() => {
                self.accept_standby(peer, conn, remote);
            }
            NetEvent::Alternate {
                peer,
                attempt,
                result,
            } => {
                self.on_alternate(peer, attempt, result);
            }
            NetEvent::Incoming { conn, peer, remote } => self.on_incoming(conn, peer, remote),
            NetEvent::Dialed {
                peer,
                target,
                conn,
                first,
                remote,
                ..
            } => self.on_dialed(peer, target, conn, *first, remote),
            NetEvent::DialFailed { peer, errors, .. } => self.on_dial_failed(peer, errors),
            NetEvent::DataConn { peer, offer, conn } => self.on_data_conn(peer, offer, conn),
            NetEvent::Pair(
                PairNetEvent::Inbound { link, .. } | PairNetEvent::Outbound { link, .. },
            ) if self.lifecycle.fenced() => link.close(),
            NetEvent::Pair(p) => {
                let outs = self.core.pairing.on_net(p, now);
                self.apply_pairing(outs);
            }
            NetEvent::Lan(token, change) => {
                if !self.core.net.current_lan(&token) {
                    return;
                }
                let ids = self.trusted_id8();
                // Discovery is a routing hint only. Keep the authenticated
                // connection's retry budget across advertisement updates.
                if self.core.net.apply_lan_change(change, &ids) {
                    self.dirty();
                }
            }
            NetEvent::LanStopped(token) => {
                if self.core.net.lan_stopped(&token) {
                    self.dirty();
                }
            }
            NetEvent::Tailscale(status) => {
                self.core.ts_misses = if status.state == api::TailscaleState::Running {
                    0
                } else {
                    self.core.ts_misses.saturating_add(1)
                };
                if let Some(every) = self.core.net.tailscale_auto() {
                    self.core.ts_next =
                        Some(self.now() + every * (1 << self.core.ts_misses.min(4)));
                }
                self.core.net.apply_tailscale(status);
                self.dirty();
            }
            NetEvent::Diagnosis {
                endpoint,
                request_id,
                steps,
            } => {
                let _ = self.core.out.send(EngineEvent::Diagnosis {
                    endpoint,
                    request_id,
                    steps,
                });
            }
            NetEvent::LocalAddresses {
                listener,
                addresses,
            } => {
                if self.core.net.update_addresses(&listener, addresses, now) {
                    // Only clear the wait for an eligible LAN connection. Normal
                    // dial policy still owns manual disconnects and permissions.
                    let net = &self.core.net;
                    for e in self.core.peers.values_mut() {
                        if e.live.is_none()
                            && !e.dial.hold
                            && net.has_lan_route(e.id)
                            && self
                                .core
                                .trust
                                .get(&e.id)
                                .is_some_and(|p| p.options.auto_connect)
                        {
                            self.core.cfg.diagnostics.record(Diagnostic::Connection {
                                peer: e.id,
                                event: ConnectionEvent::LanRestored,
                            });
                            e.dial.backoff.lan_restored(now);
                        }
                    }
                }
                self.dirty();
            }
            NetEvent::BleFound(scan, found) => {
                if self.core.net.apply_ble_found(&scan, found) {
                    self.dirty();
                }
            }
            NetEvent::BleStatus(role, status) => {
                if self.core.net.apply_ble_status(&role, status, now) {
                    self.dirty();
                }
            }
        }
    }

    pub(super) fn recover_bluetooth(&mut self, now: Instant) {
        let c = &mut self.core;
        let Some(before) = c.net.ble_view() else {
            return;
        };
        if self.lifecycle.fenced() || c.shutting_down {
            c.net.stop_ble_recovery();
            return;
        }
        // Give ordinary direct reconnects the first try. A failed dial can
        // still be in backoff when the radio sees the computer come back.
        let trusted = c.trust.snapshot();
        let missing = c
            .peers
            .values()
            .filter(|e| !e.dial.hold)
            .filter(|e| {
                let known = c.net.known_ble(e.id);
                let advertises = e
                    .last_hello
                    .as_ref()
                    .is_some_and(|h| h.caps.contains(Caps::MULTI_ROUTE | Caps::BLE_STANDBY));
                match &e.live {
                    None => {
                        !e.paths.recovering()
                            && (e.dial.backoff.failures() > 0 || e.paths.failed.is_some())
                            && (known || advertises)
                    }
                    Some(live) => {
                        live.exposed
                            && live.sent_caps.contains(Caps::MULTI_ROUTE)
                            && advertises
                            && e.paths.needs_radio(known)
                            && c.net
                                .active_route(e.id)
                                .is_some_and(|r| r.kind != RouteKind::Ble)
                    }
                }
            })
            .filter(|e| {
                trusted
                    .get(&e.id)
                    .is_some_and(|p| !p.pending && p.options.auto_connect)
            })
            .map(|e| e.id)
            .collect::<Vec<_>>();
        c.net.recover_ble(now, missing.into_iter());
        if c.net.ble_view() != Some(before) {
            self.dirty();
        }
    }

    /// Probe Tailscale otomatis: saat start lalu tiap `tailscale_auto`; selang
    /// digandakan (maks x16) selama Tailscale tidak `Running` (CLI tidak ada, mati, belum masuk).
    /// Jadwal pasti dihitung saat hasil tiba (`NetEvent::Tailscale`); di sini jadwal sementara
    /// agar probe yang tidak pernah menjawab tidak diulang tiap tick.
    pub(super) fn auto_probe_tailscale(&mut self, now: Instant) {
        let Some(every) = self.core.net.tailscale_auto() else {
            return;
        };
        if self.core.ts_next.is_some_and(|t| now < t) {
            return;
        }
        self.core.ts_next = Some(now + every * (1 << self.core.ts_misses.min(4)));
        if self.core.net.probe_tailscale().is_ok() {
            self.dirty();
        }
    }
}
