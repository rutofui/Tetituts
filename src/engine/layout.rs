//! Perintah tata letak, rekonsiliasi monitor dan sinkronisasi antarsesi.

use super::*;

impl Engine {
    pub(super) fn layout_inputs(
        &self,
    ) -> (BTreeSet<DeviceId>, BTreeMap<DeviceId, Vec<MonitorInfo>>) {
        let mut online = BTreeSet::new();
        let mut detected = BTreeMap::new();
        detected.insert(self.core.id, self.core.local_monitors.clone());
        for (id, h) in self.open_peers() {
            online.insert(id);
            detected.insert(id, h.monitors);
        }
        (online, detected)
    }

    pub(super) fn layout_view(&self, doc: &LayoutDoc) -> LayoutView {
        let (online, detected) = self.layout_inputs();
        let (geometry, conflicts) = doc.to_geometry(self.core.id, &online, &detected);
        let routes = route_views(&geometry, self.core.id);
        let mut det = vec![DetectedMonitors {
            device: DeviceRef::SelfDevice,
            monitors: self.core.local_monitors.clone(),
        }];
        for (id, m) in detected.iter().filter(|(id, _)| **id != self.core.id) {
            det.push(DetectedMonitors {
                device: DeviceRef::Peer(*id),
                monitors: m.clone(),
            });
        }
        LayoutView {
            doc: doc.clone(),
            detected: det,
            routes,
            conflicts,
        }
    }

    /// Kirim geometri terbaru ke thread pengendali (`RouterIn::LayoutApplied`).
    pub(super) fn push_layout(&mut self) {
        let (online, mut detected) = self.layout_inputs();
        let (geometry, _) = self
            .core
            .layout
            .to_geometry(self.core.id, &online, &detected);
        detected.remove(&self.core.id);
        self.ctl_cmd(CtlCmd::LayoutApplied {
            geometry,
            local_monitors: self.core.local_monitors.clone(),
            peer_monitors: detected,
        });
    }

    pub(super) fn is_layout_sync_peer(&self, peer: DeviceId) -> bool {
        let Some(e) = self.core.peers.get(&peer) else {
            return false;
        };
        let exposed = e.live.as_ref().is_some_and(|l| l.exposed);
        let Some(h) = e.last_hello.as_ref() else {
            return false;
        };
        let has_cap = h.caps.contains(Caps::LAYOUT_SYNC);
        let ctrl_perm = self
            .core
            .trust
            .get(&peer)
            .is_some_and(|tp| tp.perms.control)
            || h.perms.control;
        exposed && has_cap && ctrl_perm
    }

    pub(super) fn send_layout_sync_to(&mut self, peer: DeviceId) {
        if !self.is_layout_sync_peer(peer) {
            return;
        }
        let rank = layout_sync::layout_rank(&self.core.layout, self.core.id);
        if rank.tier == 0 {
            return;
        }
        let already_sent = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .is_some_and(|l| l.layout_sent == Some(rank));
        if already_sent {
            return;
        }
        let msg = layout_sync::to_wire(&self.core.layout, self.core.id);
        let sent_ok = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .is_some_and(|l| l.mux.send_msg(msg).is_ok());
        if sent_ok {
            if let Some(live) = self.core.peers.get_mut(&peer).and_then(|e| e.live.as_mut()) {
                live.layout_sent = Some(rank);
            }
        }
    }

    pub(super) fn broadcast_layout_sync(&mut self, exclude: Option<DeviceId>) {
        let peers: Vec<DeviceId> = self.core.peers.keys().copied().collect();
        for id in peers {
            if exclude == Some(id) {
                continue;
            }
            self.send_layout_sync_to(id);
        }
    }

    pub(super) fn reconcile_layout(&mut self, broadcast: bool) -> bool {
        let (online, detected) = self.layout_inputs();
        if online.is_empty() && self.core.layout.devices.is_empty() {
            return false;
        }
        let Some(mut next) =
            layout_sync::smart_reconcile(&self.core.layout, self.core.id, &online, &detected)
        else {
            return false;
        };
        let now_ms = self.core.clock.unix_ms();
        let had_manual_devices = !self.core.layout.devices.is_empty()
            && !self.core.layout.sync.as_ref().is_some_and(|s| s.auto);
        // Pemulihan otomatis tata letak MANUAL (tier 3) bukan suntingan pengguna:
        // revisi tetap, hanya `updated_at_ms` yang maju, supaya suntingan sengaja
        // di perangkat lain (revisi + 1) selalu menang atas berapa pun pemulihan.
        let (revision, updated_at_ms) = match &self.core.layout.sync {
            Some(s) if had_manual_devices && s.revision > 0 => {
                (s.revision, now_ms.max(s.updated_at_ms.saturating_add(1)))
            }
            s => (
                s.as_ref()
                    .map_or(1, |s| s.revision.saturating_add(1).max(1)),
                now_ms,
            ),
        };
        next.sync = Some(LayoutSyncMeta {
            revision,
            updated_at_ms,
            origin: self.core.id,
            auto: !had_manual_devices,
        });
        if self.core.store.save_layout(&next).is_err() {
            self.notice(notice::STORE_FAILED, "Could not save the layout.");
        }
        self.core.layout = next;
        self.push_layout();
        self.dirty();
        if broadcast {
            self.broadcast_layout_sync(None);
        }
        true
    }

    pub(super) fn cmd_get_layout(&mut self) -> Result<Reply, EngineError> {
        let v = self.layout_view(&self.core.layout);
        Ok(Reply::Layout {
            doc: v.doc,
            detected: v.detected,
            routes: v.routes,
            conflicts: v.conflicts,
        })
    }

    pub(super) fn cmd_preview_layout(
        &mut self,
        req: u64,
        doc: LayoutDoc,
    ) -> Result<Reply, EngineError> {
        let v = self.layout_view(&doc);
        let _ = self.core.out.send(EngineEvent::LayoutPreview {
            req,
            routes: v.routes,
            conflicts: v.conflicts,
        });
        Ok(Reply::Done)
    }

    pub(super) fn cmd_apply_layout(&mut self, mut doc: LayoutDoc) -> Result<Reply, EngineError> {
        let prev_rev = self.core.layout.sync.as_ref().map_or(0, |s| s.revision);
        let doc_rev = doc.sync.as_ref().map_or(0, |s| s.revision);
        doc.sync = Some(LayoutSyncMeta {
            revision: prev_rev.max(doc_rev).saturating_add(1),
            updated_at_ms: self.core.clock.unix_ms(),
            origin: self.core.id,
            auto: false,
        });
        self.core
            .store
            .save_layout(&doc)
            .map_err(|e| storage_err(&e))?;
        self.core.layout = doc;
        self.push_layout();
        self.broadcast_layout_sync(None);
        self.dirty();
        let v = self.layout_view(&self.core.layout);
        Ok(Reply::Layout {
            doc: v.doc,
            detected: v.detected,
            routes: v.routes,
            conflicts: v.conflicts,
        })
    }

    pub(super) fn cmd_identify(&mut self) -> Result<Reply, EngineError> {
        let open = self.open_peers();
        let counts: Vec<(DeviceId, usize)> =
            open.iter().map(|(id, h)| (*id, h.monitors.len())).collect();
        let (mine, per, total) = identify_plan(self.core.local_monitors.len(), &counts);
        self.notice(notice::IDENTIFY, identify_text(IDENTIFY_SECS, &mine));
        for (id, labels) in per {
            if labels.is_empty() {
                continue;
            }
            if let Some(live) = self
                .core
                .peers
                .get(&id)
                .and_then(|e| e.live.as_ref())
                .filter(|l| l.exposed)
            {
                let _ = live.mux.send_msg(Message::Identify {
                    secs: IDENTIFY_SECS,
                    labels,
                });
            }
        }
        Ok(Reply::Count { count: total })
    }
}
