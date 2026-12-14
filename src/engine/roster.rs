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
                    via: None,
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

    /// Merge live advertisements in stable controller order. Prefer a usable
    /// route when more than one controller knows the same destination.
    pub(super) fn refresh_target_roster(&mut self) {
        if self.core.settings.controller {
            return;
        }
        let mut routes: Vec<RosterView> = Vec::new();
        for (id, e) in &self.core.peers {
            let Some(live) = e.live.as_ref().filter(|l| l.exposed) else {
                continue;
            };
            let Some(h) = e.last_hello.as_ref().filter(|h| h.controller) else {
                continue;
            };
            let Some(t) = self.core.trust.get(id).filter(|t| t.perms.control) else {
                continue;
            };
            let can_relay = t.perms.files_send
                && h.perms.files_receive
                && h.caps.contains(Caps::FILE_RECEIVE | Caps::FILE_SEND);
            for entry in &live.advertised_routes {
                let mut route = entry.clone();
                if entry.id != *id {
                    route.files_receive &= can_relay;
                }
                if let Some(prev) = routes.iter_mut().find(|r| r.id == route.id) {
                    if !prev.files_receive && route.files_receive {
                        *prev = route;
                    }
                } else if routes.len() < MAX_ROSTER {
                    routes.push(route);
                }
            }
        }
        if self.core.roster != routes {
            self.core.roster = routes;
            self.dirty();
        }
    }

    /// Hub: hitung ulang roster dan kirim ke tiap tujuan bila berubah.
    pub(super) fn sync_rosters(&mut self) {
        if !self.core.settings.controller {
            return;
        }
        let mut open = self.open_peers();
        for (id, hello) in &mut open {
            hello.perms.files_receive &=
                self.core.trust.get(id).is_some_and(|t| t.perms.files_send);
        }
        let local = roster_for(None, &open, None);
        let hub_name = clamp_bytes(&self.core.settings.name, MAX_NAME_BYTES);
        let hub_label = self.hello_info(self.core.id).receive_label;
        let hub_can_receive = self.local_caps().contains(Caps::FILE_RECEIVE);
        if local != self.core.roster {
            self.core.roster = local;
            self.dirty();
        }
        for (id, hello) in &open {
            if !hello.perms.control || !hello.caps.contains(Caps::CONTROL_TARGET) {
                continue;
            }
            // Hub ikut tampil sebagai tujuan kiriman; izin = `files_receive` hub untuk peer itu.
            let allow = self
                .core
                .trust
                .get(id)
                .is_some_and(|t| t.perms.files_receive);
            let hub = RosterView {
                via: None,
                id: self.core.id,
                name: hub_name.clone(),
                files_receive: hub_can_receive && allow,
                receive_label: hub_label.clone(),
            };
            let mut list = roster_for(Some(*id), &open, Some(hub));
            if !allow || !hub_can_receive || !hello.perms.files_send {
                for dest in list.iter_mut().skip(1) {
                    dest.files_receive = false;
                }
            }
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
            } else {
                self.core.peers_dirty = true;
            }
        }
    }
}
