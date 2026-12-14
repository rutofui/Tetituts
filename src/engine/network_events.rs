//! Hasil pekerja jaringan, penemuan perangkat, dan jadwal probe Tailscale.

use super::*;

impl Engine {
    // ---- event masuk ----

    /// `Incoming`, `Dialed`, `DialFailed`, `DataConn`, `Pair`, `Lan`, `Tailscale`,
    /// `Diagnosis`, `LocalAddresses`, `ListenFailed`.
    pub(super) fn handle_net(&mut self, ev: NetEvent) {
        let now = self.now();
        match ev {
            NetEvent::Incoming { .. } | NetEvent::DataConn { .. } if self.lifecycle.fenced() => {}
            NetEvent::Incoming { remote, .. } if !self.core.net.current_incoming(remote) => {}
            NetEvent::Dialed {
                peer, ref target, ..
            } if self.lifecycle.fenced()
                || (matches!(target, RouteTarget::Ble(_))
                    && !self.core.net.current_ble_dial(peer)) =>
            {
                if let Some(e) = self.core.peers.get_mut(&peer) {
                    e.dial.inflight = false;
                }
            }
            NetEvent::ListenFailed { error, detail } => {
                self.notice(
                    notice::LISTEN_FAILED,
                    format!("The connection listener failed ({error:?}): {detail}"),
                );
                // Pendengar sudah berhenti: status harus jujur dan pengaktifan ulang harus
                // mengikat ulang, bukan menganggap port lama masih hidup.
                let _ = self.core.net.set_listening(false, 0);
                self.dirty();
            }
            NetEvent::Incoming { conn, peer, remote } => self.on_incoming(conn, peer, remote),
            NetEvent::Dialed {
                peer,
                target,
                conn,
                first,
                remote,
            } => self.on_dialed(peer, target, conn, first, remote),
            NetEvent::DialFailed { peer, errors } => self.on_dial_failed(peer, errors),
            NetEvent::DataConn { peer, offer, conn } => self.on_data_conn(peer, offer, conn),
            NetEvent::Pair(
                PairNetEvent::Inbound { link, .. } | PairNetEvent::Outbound { link, .. },
            ) if self.lifecycle.fenced() => link.close(),
            NetEvent::Pair(p) => {
                let outs = self.core.pairing.on_net(p, now);
                self.apply_pairing(outs);
            }
            NetEvent::Lan(change) => {
                let ids = self.trusted_id8();
                let peer = match &change {
                    crate::discovery::DiscoveryChange::Upsert(found) => {
                        found.id8.as_ref().and_then(|id| ids.get(id)).copied()
                    }
                    crate::discovery::DiscoveryChange::Removed(_) => None,
                };
                if self.core.net.apply_lan_change(change, &ids) {
                    if let Some(e) = peer.and_then(|id| self.core.peers.get_mut(&id)) {
                        e.dial.backoff.reset();
                    }
                    self.dirty();
                }
            }
            NetEvent::LanStopped => {
                // Langganan mDNS berakhir: bersihkan agar `BrowseLan(true)` berikutnya
                // memulai ulang alih-alih dianggap masih berjalan.
                let _ = self.core.net.browse_lan(false);
                self.dirty();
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
            NetEvent::Diagnosis { endpoint, steps } => {
                let _ = self
                    .core
                    .out
                    .send(EngineEvent::Diagnosis { endpoint, steps });
            }
            NetEvent::LocalAddresses(addresses) => {
                self.core.local_addresses = addresses;
                self.dirty();
            }
            NetEvent::BleFound(scan, found) => {
                if self.core.net.apply_ble_found(&scan, found) {
                    self.dirty();
                }
            }
            NetEvent::BleStatus(role, status) => {
                if self.core.net.apply_ble_status(&role, status) {
                    self.dirty();
                }
            }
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
        self.core.net.probe_tailscale();
    }
}
