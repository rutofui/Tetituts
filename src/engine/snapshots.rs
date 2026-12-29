//! Bentuk snapshot publik dari keadaan aktor dan terbitkan sesuai tenggat.

use super::*;

impl Engine {
    /// `AppState.pointer_on`: pemegang yang BENAR-BENAR berlaku di sini. Diri
    /// sendiri hanya selagi fokus lokal dan ada peer bersama tersambung; peer
    /// hanya selagi perangkat ini mengikutinya (gagal-terbuka ke lokal = `None`).
    fn pointer_on(&self) -> Option<DeviceId> {
        if self.core.broadcast.is_some() {
            return None;
        }
        let h = self.core.holder?;
        let ok = match &self.core.focus {
            FocusView::Local => {
                h == self.core.id && self.core.peers.keys().any(|p| self.is_shared_peer(*p))
            }
            FocusView::Peer(p) => *p == h && self.is_shared_peer(*p),
            FocusView::Broadcast { .. } => false,
        };
        ok.then_some(h)
    }

    /// `AppState` penuh dari `Core` (`peers` dari `TrustStore` + `PeerEntry`).
    pub(super) fn build_state(&mut self) -> AppState {
        let now = self.now();
        let unix = self.core.clock.unix_ms();
        let snap = self.core.trust.snapshot();
        let mut peers = Vec::with_capacity(snap.len());
        for (id, tp) in snap.iter() {
            let e = self.core.peers.get(id);
            let live = e.and_then(|e| e.live.as_ref()).filter(|l| l.exposed);
            let h = e.and_then(|e| e.last_hello.as_ref());
            peers.push(PeerView {
                session: live.map(|l| l.gen.to_string()),
                edge_session: live
                    .filter(|_| tp.options.files.edge_send || tp.options.files.cross_screen)
                    .map(|l| l.gen),
                id: *id,
                // Keep the persisted pairing name as fallback for older peers.
                name: crate::tailscale::sanitize_name(
                    h.filter(|h| h.caps.contains(Caps::PEER_METADATA) && !h.name.trim().is_empty())
                        .map_or(tp.name.as_str(), |h| h.name.as_str()),
                ),
                online: live.is_some(),
                pending_pair: tp.pending,
                route: live.and_then(|session| {
                    let mut route = self.core.net.socket_route(*id, session.remote)?;
                    route.class = session.lease_class;
                    route.rtt_ms = session.rtt_ms;
                    Some(route)
                }),
                standby_routes: e
                    .filter(|_| live.is_some())
                    .map(|e| e.paths.ready())
                    .unwrap_or_default(),
                addresses: self.core.net.persisted_addresses(*id),
                my_perms: tp.perms,
                their_perms: h.map(|h| h.perms).unwrap_or_default(),
                options: tp.options,
                caps: h.map_or(Caps::empty(), |h| h.caps),
                monitors: h.map(|h| h.monitors.clone()).unwrap_or_default(),
                receive_label: h.map(|h| h.receive_label.clone()).unwrap_or_default(),
                last_error: e.and_then(|e| e.last_error.clone()),
                os: h.map(|h| h.os),
                // `hold` (Hentikan) menang atas dial yang masih berjalan: UI tidak boleh
                // menampilkan percobaan yang sudah dihentikan pengguna.
                connecting: live.is_none()
                    && e.is_some_and(|e| {
                        !e.dial.hold
                            && (e.live.is_some()
                                || e.dial.inflight.is_some()
                                || self.dial_candidate(e))
                    }),
            });
        }
        let listening_port = self.core.net.listening_port();
        let me = MeView {
            name: self.core.settings.name.clone(),
            id: self.core.id,
            listening: listening_port.is_some(),
            port: listening_port.unwrap_or(self.core.settings.port),
            controller: self.core.settings.controller,
            addresses: self.core.net.local_addresses().to_vec(),
            tailscale: self.core.net.tailscale_view(),
        };
        let ids = self.trusted_id8();
        let candidates = self.core.net.candidates(&ids);
        let layout = self.layout_view(&self.core.layout);
        let pairing: PairingView = self.core.pairing.view(now, unix);
        let mut st = AppState::new(me, self.core.os_status, self.core.settings.clone());
        st.discovery = Some(self.core.net.discovery_view());
        st.backends = self.core.cfg.desktop.map(|mut desktop| {
            // A saved preference is not evidence that the radio started.
            let radio = self.core.net.ble_view();
            desktop.ble = radio.is_some();
            api::BackendView {
                named_profile: !self.core.cfg.profile.is_empty(),
                desktop,
                radio,
                caps: self.local_caps(),
            }
        });
        st.settings_rev = self.settings_rev();
        st.peers = peers;
        st.roster = self.core.roster.clone();
        st.candidates = candidates;
        st.focus = focus_state(&self.core.focus, self.core.broadcast.as_ref());
        st.focus_request_finished = self.core.focus_request_finished;
        st.broadcast_finished = self.core.broadcast_finished;
        st.controlled_by = self.core.controlled_by;
        st.session_blocked = self.core.session_blocks.blocked();
        st.capture = self.core.capture;
        st.remote_input = self.core.ctl.remote_input;
        st.shared_controllers = st
            .peers
            .iter()
            .filter(|p| self.core.shared_incoming.contains_key(&p.id))
            .map(|p| api::PeerName {
                device: p.id,
                name: p.name.clone(),
            })
            .collect();
        st.pointer_on = self.pointer_on();
        // An OS pause is temporary. Settings still holds the user's choice.
        st.clipboard.paused |= st.session_blocked;
        if let Some((t, c)) = &self.core.share {
            st.transfers = t.clone();
            st.refresh_answer_times(now);
            st.clipboard = api::ClipboardView {
                paused: st.clipboard.paused,
                ..c.clone()
            };
        }
        st.layout = layout;
        st.pairing = pairing;
        st.support = self.core.cfg.support.clone();
        st
    }

    /// Terbitkan `EngineEvent::State` bila `snapshot.due(now)`.
    pub(super) fn maybe_snapshot(&mut self, now: Instant) {
        if !self.core.snapshot.due(now) {
            return;
        }
        let st = self.build_state();
        let _ = self.core.out.send(EngineEvent::State(st));
        self.core.snapshot.emitted(now);
    }
}

// ------------------------------------------------------------------ snapshot <= 10 Hz

/// Selang minimum antar `EngineEvent::State` (<= 10 Hz).
pub(crate) const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(100);

/// Penahan laju snapshot: tandai kotor di tiap perubahan, terbitkan paling cepat
/// tiap [`SNAPSHOT_INTERVAL`]. Murni.
#[derive(Debug, Default)]
pub(crate) struct SnapshotGate {
    dirty: bool,
    last: Option<Instant>,
}

impl SnapshotGate {
    pub fn mark(&mut self) {
        self.dirty = true;
    }

    /// `true` bila kotor dan (belum pernah terbit atau sudah >= interval).
    pub fn due(&self, now: Instant) -> bool {
        self.dirty && self.last.is_none_or(|t| now >= t + SNAPSHOT_INTERVAL)
    }

    /// Catat penerbitan.
    pub fn emitted(&mut self, now: Instant) {
        self.dirty = false;
        self.last = Some(now);
    }

    /// Kapan aktor harus bangun untuk menerbitkan (`None` bila tidak kotor).
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if !self.dirty {
            return None;
        }
        Some(self.last.map_or(now, |t| (t + SNAPSHOT_INTERVAL).max(now)))
    }
}

/// Tampilan IPC dari fokus router (+ parameter Broadcast bila ada).
pub(crate) fn focus_state(view: &FocusView, bc: Option<&BroadcastInfo>) -> FocusState {
    // Surface Stop even while the router is retiring a previous remote lease.
    // Only confirmed grants count as recipients.
    let members: &[DeviceId] = match view {
        FocusView::Local | FocusView::Peer(_) if bc.is_some() => &[],
        FocusView::Local => return FocusState::local(),
        FocusView::Peer(p) => return FocusState::remote(*p),
        FocusView::Broadcast { members } => members,
    };
    FocusState {
        mode: FocusMode::Broadcast,
        peer: None,
        members: Some(
            members
                .iter()
                .map(|m| api::BroadcastMember {
                    peer: *m,
                    monitor: bc
                        .and_then(|b| b.members.iter().find(|(p, _)| p == m))
                        .map_or(0, |(_, mon)| *mon),
                })
                .collect(),
        ),
        broadcast_mode: bc.map(|b| b.mode.into()),
        evicted: bc.map(|b| b.evicted.clone()).unwrap_or_default(),
    }
}
