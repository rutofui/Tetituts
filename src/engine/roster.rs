//! Daftar tujuan transfer melalui hub dan sinkronisasi dengan sesi terbuka.

use super::*;

/// Roster untuk `target`: entri hub sendiri lebih dulu (`hub`, agar tujuan dapat
/// mengirim berkas ke hub; tiket WS-52), lalu semua peer terbuka lain, urutan id,
/// dibatasi `MAX_ROSTER`.
pub(crate) fn roster_for(
    target: Option<DeviceId>,
    open: &[(DeviceId, HelloInfo)],
    hub: Option<RosterView>,
) -> Vec<RosterView> {
    hub.into_iter()
        .chain(
            open.iter()
                .filter(|(id, _)| Some(*id) != target)
                .map(|(id, h)| RosterView {
                    id: *id,
                    name: clamp_bytes(&h.name, MAX_NAME_BYTES),
                    files_receive: h.caps.contains(Caps::FILE_RECEIVE) && h.perms.files_receive,
                    receive_label: clamp_bytes(&h.receive_label, MAX_LABEL_BYTES),
                }),
        )
        .take(MAX_ROSTER)
        .collect()
}

fn roster_wire(list: &[RosterView]) -> Vec<RosterEntry> {
    list.iter()
        .map(|r| RosterEntry {
            id: r.id,
            name: r.name.clone(),
            files_receive: r.files_receive,
            receive_label: r.receive_label.clone(),
        })
        .collect()
}

impl Engine {
    /// Peer terbuka (sesi hidup + `Hello` ada), urutan id.
    pub(super) fn open_peers(&self) -> Vec<(DeviceId, HelloInfo)> {
        self.core
            .peers
            .iter()
            .filter_map(|(id, e)| {
                e.live.as_ref().filter(|l| l.exposed)?;
                Some((*id, e.last_hello.clone()?))
            })
            .collect()
    }

    /// Kosongkan roster tujuan bila tidak lagi menjadi controller maupun terhubung ke hub aktif.
    pub(super) fn maybe_clear_target_roster(&mut self) {
        if self.core.settings.controller {
            return;
        }
        let has_hub = self.core.peers.iter().any(|(id, e)| {
            e.live.as_ref().is_some_and(|l| l.exposed)
                && e.last_hello.as_ref().is_some_and(|h| h.controller)
                && self.core.trust.get(id).is_some_and(|t| t.perms.control)
        });
        if !has_hub && !self.core.roster.is_empty() {
            self.core.roster.clear();
            self.dirty();
        }
    }

    /// Hub: hitung ulang roster dan kirim ke tiap tujuan bila berubah.
    pub(super) fn sync_rosters(&mut self) {
        if !self.core.settings.controller {
            return;
        }
        let open = self.open_peers();
        let local = roster_for(None, &open, None);
        let hub_name = clamp_bytes(&self.core.settings.name, MAX_NAME_BYTES);
        let hub_label = self.hello_info(self.core.id).receive_label;
        let hub_can_receive = self.local_caps().contains(Caps::FILE_RECEIVE);
        if local != self.core.roster {
            self.core.roster = local;
            self.dirty();
        }
        for (id, hello) in &open {
            if !hello.caps.contains(Caps::CONTROL_TARGET) {
                continue;
            }
            // Hub ikut tampil sebagai tujuan kiriman; izin = `files_receive` hub untuk peer itu.
            let allow = self
                .core
                .trust
                .get(id)
                .is_some_and(|t| t.perms.files_receive);
            let hub = RosterView {
                id: self.core.id,
                name: hub_name.clone(),
                files_receive: hub_can_receive && allow,
                receive_label: hub_label.clone(),
            };
            let list = roster_for(Some(*id), &open, Some(hub));
            let Some(e) = self.core.peers.get_mut(id) else {
                continue;
            };
            if e.roster_sent.as_ref() == Some(&list) {
                continue;
            }
            let sent = e.live.as_ref().is_some_and(|l| {
                l.mux
                    .send_msg(Message::Roster {
                        peers: roster_wire(&list),
                    })
                    .is_ok()
            });
            if sent {
                e.roster_sent = Some(list);
            }
        }
    }
}
