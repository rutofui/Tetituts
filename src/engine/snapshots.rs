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
    fn build_state(&mut self) -> AppState {
        let now = self.now();
        let unix = self.core.clock.unix_ms();
        let snap = self.core.trust.snapshot();
        let mut peers = Vec::with_capacity(snap.len());
        for (id, tp) in snap.iter() {
            let e = self.core.peers.get(id);
            let live = e.and_then(|e| e.live.as_ref()).filter(|l| l.exposed);
            let h = e.and_then(|e| e.last_hello.as_ref());
            peers.push(PeerView {
                id: *id,
                name: tp.name.clone(),
                online: live.is_some(),
                pending_pair: tp.pending,
                route: live.and_then(|_| self.core.net.active_route(*id)),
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
                            && (e.live.is_some() || e.dial.inflight || self.dial_candidate(e))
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
            addresses: self.core.local_addresses.clone(),
            tailscale: self.core.net.tailscale_view(),
        };
        let ids = self.trusted_id8();
        let candidates = self.core.net.candidates(&ids);
        let layout = self.layout_view(&self.core.layout);
        let pairing: PairingView = self.core.pairing.view(now, unix);
        let mut st = AppState::new(me, self.core.os_status, self.core.settings.clone());
        st.settings_rev = self.settings_rev();
        st.peers = peers;
        st.roster = self.core.roster.clone();
        st.candidates = candidates;
        st.focus = focus_state(&self.core.focus, self.core.broadcast.as_ref());
        st.focus_request_finished = self.core.focus_request_finished;
        st.broadcast_finished = self.core.broadcast_finished;
        st.controlled_by = self.core.controlled_by;
        st.pointer_on = self.pointer_on();
        // T2: `transfers` dan `clipboard` dari kait WS-31; `paused` tetap dari settings.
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
