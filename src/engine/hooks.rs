//! Jembatan antara state privat aktor dan kait clipboard serta transfer.

use super::*;

/// Sisi engine dari `HookCtx`. Meminjam `Core` selama satu panggilan kait.
/// Aturan: `send` -> `LiveSession.mux.send_msg` (hanya sesi `exposed`; selain itu
/// `Err(Closed)`); `data_dialer` `Some` HANYA bila `dialer_is_local` (predikat arah,
/// B-1) -> `net.data_dialer`; `binding` = `mux.binding()`; `route_class` =
/// `net.route_class`; `emit` -> `Core::out` (dan, selama `on_command(SendFiles)`,
/// menangkap `EngineEvent::Transfer.offer` pertama sebagai balasan `Reply::Offer`;
/// lihat desain "Kesenjangan balasan SendFiles"); `perms` dari `TrustStore`
/// (milik saya, milik lawan = `Hello.perms`); `peers` = peer `exposed`;
/// `lease_active` = `incoming` atau lease pengendali aktif; `spawn` = thread
/// bernama dengan `JobTx::new(core.jobs_tx.clone(), core.ev.waker())`.
struct HostView<'a> {
    pub core: &'a mut Core,
    /// Offer pertama yang di-emit kait selama panggilan ini (balasan `SendFiles`).
    pub first_offer: Option<OfferId>,
}

impl HookHost for HostView<'_> {
    fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), crate::link::SendError> {
        match self.core.exposed(&peer) {
            Some(live) => live.mux.send_msg(msg),
            None => Err(crate::link::SendError::Closed),
        }
    }
    fn data_dialer(&self, peer: DeviceId) -> Option<api::DataDialer> {
        let live = self.core.exposed(&peer)?;
        if !live.dialer_is_local {
            return None;
        }
        self.core
            .net
            .data_dialer(peer, live.mux.binding(), live.class)
    }
    fn binding(&self, peer: DeviceId) -> Option<crate::link::ControlBinding> {
        self.core.exposed(&peer).map(|l| l.mux.binding())
    }
    fn negotiated_caps(&self, peer: DeviceId) -> Caps {
        self.core
            .exposed(&peer)
            .and_then(|l| {
                self.core
                    .peers
                    .get(&peer)?
                    .last_hello
                    .as_ref()
                    .map(|h| l.sent_caps & h.caps)
            })
            .unwrap_or_default()
    }
    fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
        let live = self.core.exposed(&peer)?;
        Some(self.core.net.route_class(peer).unwrap_or(live.class))
    }
    fn emit(&mut self, ev: EngineEvent) {
        // T2: `State` dari kait = tampilan parsial; masuk snapshot engine, bukan ke UI.
        if let EngineEvent::State(st) = ev {
            self.core.share = Some((st.transfers, st.clipboard));
            self.core.snapshot.mark();
            return;
        }
        if self.first_offer.is_none() {
            if let EngineEvent::Transfer { offer, .. } = &ev {
                self.first_offer = Some(*offer);
            }
        }
        let _ = self.core.out.send(ev);
    }
    fn perms(&self, peer: DeviceId) -> Option<(crate::proto::Perms, crate::proto::Perms)> {
        self.core.exposed(&peer)?;
        let mine = self.core.trust.get(&peer)?.perms;
        let theirs = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.last_hello.as_ref())
            .map(|h| h.perms)
            .unwrap_or_default();
        Some((mine, theirs))
    }
    fn peers(&self) -> Vec<DeviceId> {
        self.core
            .peers
            .iter()
            .filter(|(_, e)| e.live.as_ref().is_some_and(|l| l.exposed))
            .map(|(id, _)| *id)
            .collect()
    }
    fn focus(&self) -> FocusView {
        self.core.focus.clone()
    }
    fn is_controller(&self) -> bool {
        self.core.settings.controller
    }
    fn lease_active(&self, peer: DeviceId) -> bool {
        self.core.incoming.is_some_and(|(p, _, _)| p == peer)
            || self.core.shared_incoming.contains_key(&peer)
            || self.core.outgoing.contains_key(&peer)
    }
    fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
        &mut *self.core.clipboard
    }
    fn spawn(&mut self, name: &str, job: Box<dyn FnOnce(JobTx) + Send>) {
        let tx = JobTx::new(self.core.jobs_tx.clone(), self.core.ev.waker());
        // Gagal membuat thread: pekerja tidak jalan; kait menerima kehilangan hasil
        // seperti pekerja yang mati (tidak ada `on_job`).
        self.core.hook_workers.retain(|h| !h.is_finished());
        if let Ok(handle) = std::thread::Builder::new()
            .name(format!("tetituts-job-{name}"))
            .spawn(move || job(tx))
        {
            self.core.hook_workers.push(handle);
        }
    }
    fn now(&self) -> Instant {
        self.core.clock.now()
    }
    fn close_peer(&mut self, peer: DeviceId) {
        if let Some(live) = self.core.exposed(&peer) {
            live.mux.close();
        }
    }
}

impl Engine {
    /// Check the selected route on the same actor turn as the sharing hook.
    pub(super) fn check_file_route(
        &self,
        peer: &DeviceId,
        relayed: bool,
    ) -> Result<(), EngineError> {
        let direct = self.core.exposed(peer).is_some();
        let can_relay = || {
            self.core
                .roster
                .iter()
                .any(|r| r.id == *peer && r.files_receive)
        };
        if direct == relayed || (relayed && !can_relay()) {
            return Err(engine_err(
                api::codes::NOT_AVAILABLE,
                "The delivery route changed. Review the destination and try again.",
            ));
        }
        Ok(())
    }

    pub(super) fn cmd_sharing(&mut self, cmd: Cmd) -> Result<Reply, EngineError> {
        match &cmd {
            Cmd::ClipboardSend { peer } => {
                self.require_live(peer)?;
            }
            Cmd::ClipboardPause(on) => {
                let mut s = self.core.settings.clone();
                s.clipboard_paused = *on;
                self.apply_settings(s)?;
            }
            Cmd::SendFiles { peer, paths } => {
                if paths.is_empty() {
                    return Err(invalid("There are no files to send."));
                }
                // T4: peer yang hanya ada di roster hub = zona drop B -> C lewat hub.
                if !self.core.roster.iter().any(|r| r.id == *peer) {
                    self.require_live(peer)?;
                }
            }
            Cmd::AnswerTransfer { .. }
            | Cmd::ResolveTransfer { .. }
            | Cmd::CancelTransfer { .. } => {}
            _ => return Err(invalid("This is not a sharing command.")),
        }
        let offer = self.forward_to_hooks(&cmd);
        match cmd {
            Cmd::SendFiles { .. } => match offer {
                Some(offer) => Ok(Reply::Offer { offer }),
                None => Err(engine_err(
                    api::codes::NOT_AVAILABLE,
                    "File transfer is unavailable or was declined.",
                )),
            },
            _ => Ok(Reply::Done),
        }
    }

    /// Panggil `SharingHooks::on_command(&cmd)` dengan `HostView` baru. Mengembalikan
    /// offer pertama yang di-emit kait selama panggilan (untuk `SendFiles`).
    pub(super) fn forward_to_hooks(&mut self, cmd: &Cmd) -> Option<OfferId> {
        self.call_hooks(|h, cx| h.on_command(cx, cmd))
    }

    /// Jalankan satu panggilan kait dengan `HookCtx` nyata; offer pertama yang di-emit
    /// dikembalikan.
    pub(super) fn call_hooks(
        &mut self,
        f: impl FnOnce(&mut dyn SharingHooks, &mut HookCtx<'_>),
    ) -> Option<OfferId> {
        let mut host = HostView {
            core: &mut self.core,
            first_offer: None,
        };
        let mut cx = HookCtx::new(&mut host);
        f(&mut *self.hooks, &mut cx);
        host.first_offer
    }

    pub(super) fn drain_jobs(&mut self) {
        while let Ok(job) = self.core.jobs_rx.try_recv() {
            self.call_hooks(|h, cx| h.on_job(cx, job));
        }
    }
}
