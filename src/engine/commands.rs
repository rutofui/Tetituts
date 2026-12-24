//! Pemetaan perintah ke subsistem. Perintah lifecycle boleh menunda balasan.

use super::*;

impl Engine {
    /// Balas `call.reply` dengan hasil `dispatch`. Perintah yang gagal divalidasi tidak
    /// pernah menyentuh kait.
    pub(super) fn handle_call(&mut self, call: Call) {
        let Call { cmd, reply } = call;
        if cmd == Cmd::GetEdgeAttempts {
            self.ctl_cmd(CtlCmd::EdgeAttempts(reply));
            return;
        }
        if cmd == Cmd::AcquireLifecycle {
            self.acquire_lifecycle(reply);
            return;
        }
        if let Cmd::ShutdownLifecycle(epoch) = cmd {
            if self.lifecycle.permits(epoch) {
                self.core.shutting_down = true;
                self.stop_reply = Some(reply);
                return;
            }
        }
        let result = self.dispatch(cmd);
        if result.is_err() {
            self.core.cfg.diagnostics.record(Diagnostic::CommandFailed);
        }
        let _ = reply.send(result);
    }

    /// Satu `EngineCommand` -> satu metode `cmd_*` -> `Reply`. Pemetaan tetap
    /// (dokumen desain, tabel perintah). Kait (`SharingHooks::on_command`) dipanggil
    /// di dalam metode yang berhak (lihat [`Engine::forward_to_hooks`]).
    fn dispatch(&mut self, cmd: Cmd) -> Result<Reply, EngineError> {
        if self.lifecycle.fenced()
            && !matches!(
                cmd,
                Cmd::ReleaseLifecycle(_)
                    | Cmd::Shutdown
                    | Cmd::ShutdownLifecycle(_)
                    | Cmd::TakeOver
                    | Cmd::Focus(api::FocusTarget::Local)
                    | Cmd::BroadcastStop
                    | Cmd::GetLayout
            )
        {
            return Err(engine_err(
                "sesi_aktif",
                "Restart or installation is in progress.",
            ));
        }
        match cmd {
            // `handle_call` forwards this to the control thread first.
            Cmd::CopyDiagnostics(report) => {
                let clipboard = &mut self.core.clipboard;
                let token = clipboard.change_token();
                clipboard.write_text(&report, token).map_err(|_| {
                    engine_err(api::codes::NOT_AVAILABLE, "Could not copy diagnostics.")
                })?;
                Ok(Reply::Done)
            }
            Cmd::GetEdgeAttempts => Err(invalid("Edge diagnostics are unavailable here.")),
            Cmd::ReleaseLifecycle(epoch) if self.lifecycle.permits(epoch) => {
                self.unfence();
                Ok(Reply::Done)
            }
            Cmd::ReleaseLifecycle(_) | Cmd::AcquireLifecycle | Cmd::ShutdownLifecycle(_) => Err(
                engine_err("sesi_aktif", "Lifecycle permission is unavailable."),
            ),
            Cmd::SetListening(on) => self.cmd_set_listening(on),
            Cmd::RetryListening(port) => self.cmd_retry_listening(port),
            Cmd::RetryBluetooth => self.cmd_retry_bluetooth(),
            Cmd::OpenPairing => self.cmd_open_pairing(),
            Cmd::ClosePairing => self.cmd_close_pairing(),
            Cmd::RefreshPairing => {
                let now = self.now();
                let events = self.core.pairing.refresh_prompt(now);
                self.apply_pairing(events);
                Ok(Reply::Done)
            }
            Cmd::PairWith { endpoint } => self.cmd_pair_with(endpoint),
            Cmd::AcceptPairing {
                attempt,
                before,
                perms,
                make_controller,
                request,
            } => self.cmd_accept_pairing(attempt, before, perms, make_controller, request),
            Cmd::ConfirmPairing {
                attempt,
                accept,
                perms,
                make_controller,
                request,
            } => self.cmd_confirm_pairing(attempt, accept, perms, make_controller, request),
            Cmd::Connect { peer } => self.cmd_connect(peer),
            Cmd::Disconnect { peer } => self.cmd_disconnect(peer),
            Cmd::Forget { peer } => self.cmd_forget(peer),
            Cmd::EditPeer { peer, edit } => self.cmd_edit_peer(peer, edit),
            Cmd::SetPerms { peer, perms } => self.cmd_set_perms(peer, perms),
            Cmd::SetPeerOptions {
                peer,
                auto_connect,
                swap_ctrl_cmd,
            } => self.cmd_set_peer_options(peer, auto_connect, swap_ctrl_cmd),
            Cmd::SetFileOptions { peer, files } => self.cmd_set_file_options(peer, files),
            Cmd::SetController(on) => self.cmd_set_controller(on),
            Cmd::GetLayout => self.cmd_get_layout(),
            Cmd::PreviewLayout { req, doc } => self.cmd_preview_layout(req, doc),
            Cmd::ApplyLayout(doc) => self.cmd_apply_layout(doc),
            Cmd::ApplyLayoutIfCurrent {
                base,
                base_detected,
                doc,
            } => {
                if base != self.core.layout
                    || base_detected.is_some_and(|seen| seen != self.layout_view(&base).detected)
                {
                    return Err(engine_err(
                        "layout_conflict",
                        "The layout changed while you were editing. Review the latest layout before applying your draft.",
                    ));
                }
                self.cmd_apply_layout(doc)
            }
            Cmd::Identify => self.cmd_identify(),
            Cmd::Focus(target) => self.cmd_focus(target, None),
            Cmd::RequestFocus { peer, request_id } => {
                self.cmd_focus(api::FocusTarget::Peer(peer), Some(request_id))
            }
            Cmd::TakeOver => self.cmd_take_over(),
            Cmd::RetryCapture => self.retry_capture(),
            Cmd::RetryRemoteInput => {
                use crate::ports::RemoteInputStatus;
                if self.core.session_blocks.blocked()
                    || !self
                        .core
                        .ctl
                        .remote_input
                        .is_some_and(RemoteInputStatus::can_retry)
                    || !self.core.ctl.handle().target(TgtCmd::RetryRemoteInput)
                {
                    return Err(engine_err(
                        api::codes::NOT_AVAILABLE,
                        "Remote input access cannot be requested right now.",
                    ));
                }
                self.core.ctl.remote_input = Some(RemoteInputStatus::Starting);
                self.dirty();
                Ok(Reply::Done)
            }
            Cmd::BroadcastStart { members, mode } => self.cmd_broadcast_start(members, mode),
            Cmd::BroadcastReviewed { members, mode } => self.cmd_broadcast_reviewed(members, mode),
            Cmd::BroadcastStop => self.cmd_broadcast_stop(),
            Cmd::BrowseLan(on) => self.cmd_browse_lan(on),
            Cmd::RefreshLan => {
                self.core.net.refresh_lan()?;
                self.dirty();
                Ok(Reply::Done)
            }
            Cmd::BrowseBle(on) => self.cmd_browse_ble(on),
            Cmd::ProbeTailscale => self.cmd_probe_tailscale(),
            Cmd::Diagnose { endpoint } => self.cmd_diagnose(endpoint, None),
            Cmd::RequestDiagnosis {
                endpoint,
                request_id,
            } => self.cmd_diagnose(endpoint, Some(request_id)),
            Cmd::UpdateSettings(settings) => self.cmd_update_settings(settings),
            Cmd::PatchSettings(patch) => self.cmd_patch_settings(*patch),
            Cmd::Shutdown => self.cmd_shutdown(),
            Cmd::SendReviewedFiles {
                peer,
                paths,
                review,
                via,
            } => self.send_on_route(peer, paths, Some(via.is_some()), via, Some(review)),
            Cmd::SendFilesOnRoute {
                peer,
                paths,
                relayed,
            } => self.send_on_route(peer, paths, Some(relayed), None, None),
            Cmd::SendGesture { edge, offer, event } => self.send_gesture(*edge, offer, event),
            Cmd::AnswerGesture { notice, folder } => self.answer_gesture(*notice, folder),
            Cmd::SendDroppedFiles { edge, offer, paths } => self.send_drop(edge, offer, paths),
            Cmd::SendEdgeFiles { edge, paths } => {
                // Revalidate immediately before sending, on the same actor turn.
                if edge.cross_screen || !self.build_state().file_edges().contains(&edge) {
                    return Err(invalid(
                        "The screen edge, connection or file permissions changed. Drag again.",
                    ));
                }
                self.send_on_route(edge.peer, paths, Some(false), None, None)
            }
            Cmd::SendFilesVia { peer, paths, via } => {
                self.send_on_route(peer, paths, Some(true), Some(via), None)
            }
            Cmd::SendFiles { peer, paths } => self.send_on_route(peer, paths, None, None, None),
            Cmd::ClipboardSendOnSession { peer, session } => {
                if self
                    .core
                    .exposed(&peer)
                    .is_none_or(|live| live.gen != session)
                {
                    return Err(engine_err(
                        api::codes::NOT_AVAILABLE,
                        "The connection changed. Review the device and try again.",
                    ));
                }
                self.cmd_sharing(Cmd::ClipboardSend { peer })
            }
            // Subsistem berbagi: hanya validasi dasar di engine, selebihnya kait.
            sharing @ (Cmd::ClipboardSend { .. }
            | Cmd::ClipboardPause(_)
            | Cmd::AnswerTransfer { .. }
            | Cmd::ResolveTransfer { .. }
            | Cmd::CancelTransfer { .. }) => self.cmd_sharing(sharing),
        }
    }

    // ---- perintah (satu metode per perintah; urutan rinci di dokumen desain) ----

    fn cmd_focus(
        &mut self,
        target: api::FocusTarget,
        request_id: Option<u64>,
    ) -> Result<Reply, EngineError> {
        // Pointer bersama: non-pengendali pun boleh menarik fokus kembali ke lokal.
        if !(shared_mode(&self.core.settings) && matches!(target, api::FocusTarget::Local)) {
            self.require_controller()?;
        }
        if let api::FocusTarget::Peer(p) = &target {
            self.require_peer(p)?;
        }
        if request_id.is_some() {
            self.core.pending_focus_request = request_id;
        }
        if matches!(target, api::FocusTarget::Local) {
            self.core.cfg.diagnostics.record(Diagnostic::BringHere);
        }
        self.ctl_cmd(CtlCmd::Focus(target, request_id));
        Ok(Reply::Done)
    }

    pub(super) fn retry_capture(&mut self) -> Result<Reply, EngineError> {
        use api::CaptureStatus;
        if !source_runs(&self.core.settings)
            || self.core.session_blocks.blocked()
            || !matches!(
                self.core.capture,
                Some(CaptureStatus::PermissionDenied | CaptureStatus::Failed)
            )
        {
            return Err(engine_err(
                api::codes::NOT_AVAILABLE,
                "Input capture cannot be retried right now.",
            ));
        }
        if !self.core.ctl.handle().controller(CtlCmd::RestartSource) {
            return Err(EngineError::not_available());
        }
        self.core.capture = Some(CaptureStatus::Starting);
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_take_over(&mut self) -> Result<Reply, EngineError> {
        self.core.takeover_until = Some(self.now() + self.core.env_takeover_pause);
        self.core.cfg.diagnostics.record(Diagnostic::TakeOver);
        self.ctl_cmd(CtlCmd::TakeOver);
        self.tgt_cmd(TgtCmd::End {
            why: EndReason::Takeover,
        });
        Ok(Reply::Done)
    }

    /// Validate the entire selection on the actor thread, before requesting
    /// any leases. A new session or display order requires a new review.
    fn cmd_broadcast_reviewed(
        &mut self,
        members: Vec<(api::BroadcastMember, api::DisplayReview)>,
        mode: Mode,
    ) -> Result<Reply, EngineError> {
        self.require_controller()?;
        let mut seen = std::collections::BTreeSet::new();
        let mut targets = Vec::with_capacity(members.len());
        for (member, review) in members {
            let peer = member.peer;
            if !seen.insert(peer) {
                return Err(invalid("Select each computer only once for Broadcast."));
            }
            let current = self
                .core
                .exposed(&peer)
                .is_some_and(|l| l.gen.to_string() == review.session);
            let hello = self
                .core
                .peers
                .get(&peer)
                .and_then(|entry| entry.last_hello.as_ref());
            if !current
                || !hello.is_some_and(|h| {
                    h.perms.control
                        && h.perms.broadcast
                        && h.caps
                            .contains(Caps::CONTROL_TARGET | Caps::BROADCAST_TARGET)
                        && h.monitors
                            .get(usize::from(member.monitor))
                            .is_some_and(|m| m.id == review.monitor_id)
                })
            {
                return Err(engine_err(
                    api::codes::NOT_AVAILABLE,
                    "A connection, monitor or permission changed. Review the Broadcast targets and try again.",
                ));
            }
            targets.push(member.into());
        }
        self.cmd_broadcast_start(targets, mode)
    }

    fn cmd_broadcast_start(
        &mut self,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    ) -> Result<Reply, EngineError> {
        self.require_controller()?;
        if members.is_empty() {
            return Err(invalid("Select at least one device to start Broadcast."));
        }
        for (p, _) in &members {
            self.require_peer(p)?;
        }
        self.ctl_cmd(CtlCmd::BroadcastStart { members, mode });
        Ok(Reply::Done)
    }

    fn cmd_broadcast_stop(&mut self) -> Result<Reply, EngineError> {
        self.ctl_cmd(CtlCmd::BroadcastStop);
        Ok(Reply::Done)
    }

    fn cmd_browse_lan(&mut self, on: bool) -> Result<Reply, EngineError> {
        self.core
            .net
            .browse_lan(on || self.core.net.background_lan())?;
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_browse_ble(&mut self, on: bool) -> Result<Reply, EngineError> {
        if on {
            self.ensure_ble()?;
        }
        let result = self.core.net.browse_ble(on);
        self.dirty();
        result.map(|_| Reply::Done)
    }

    fn cmd_probe_tailscale(&mut self) -> Result<Reply, EngineError> {
        self.core.net.probe_tailscale()?;
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_diagnose(
        &mut self,
        endpoint: String,
        request_id: Option<u64>,
    ) -> Result<Reply, EngineError> {
        if endpoint.trim().is_empty() {
            return Err(invalid("Enter an address to check the connection."));
        }
        // Diteruskan apa adanya: `Diagnosis.endpoint` memantulkan string yang sama.
        self.core
            .net
            .diagnose(endpoint, request_id)
            .map_err(|_| invalid("Connection checks are busy. Try again shortly."))?;
        Ok(Reply::Done)
    }

    fn cmd_shutdown(&mut self) -> Result<Reply, EngineError> {
        self.core.shutting_down = true;
        Ok(Reply::Done)
    }
}
