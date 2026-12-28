//! Terapkan hasil kendali, perubahan fokus, dan lease pada state aktor.

use super::*;

const TARGET_NOT_READY: &str = "The destination is connected but cannot receive input. Check input access in Settings on that computer.";
const REPEATED_HELD: &str = "The system still reports a key or button as held. Press and release each mouse button and modifier key once. If this persists, restart the computer to clear it.";

fn edge_text(why: control::EdgeFailure) -> String {
    use control::EdgeFailure::*;
    match why {
        Held => "Release the held key or mouse button, then cross again.",
        Offline => "The destination is offline. Reconnect it and cross again.",
        Mode => "Turn on Shared pointer on both computers to cross here.",
        Display => "The destination display is missing. Check the screen layout.",
        Denied(DenyReason::Unsupported) => TARGET_NOT_READY,
        Denied(DenyReason::Locked) => "Unlock the destination computer, then cross again.",
        Denied(DenyReason::NoPermission) => {
            "Allow control in Devices on the other computer, then cross again."
        }
        Denied(DenyReason::Busy) => {
            "The destination is busy. Finish the current control session and try again."
        }
        Denied(DenyReason::TakenOver) => {
            "Control was taken back on the other computer. Wait a moment before crossing again."
        }
        Timeout => "The destination did not answer in time. Check the connection.",
        Layout => "The screen layout changed. Move away from the edge and try again.",
        Suppress => "Could not capture local input. Check system permissions and try again.",
        Park => "Could not hold the pointer at the edge. Move away and try again.",
        Relative => "The destination cannot position the pointer. Move the mouse to locate it.",
        Interrupted => "Pointer sharing stopped. Check the connection and try again.",
    }
    .into()
}

pub(super) fn deny_text(why: DenyReason) -> &'static str {
    match why {
        DenyReason::NoPermission => "access not allowed",
        DenyReason::Busy => "the computer is busy",
        DenyReason::Locked => "screen is locked",
        DenyReason::TakenOver => "control was recently taken back",
        DenyReason::Unsupported => "unsupported",
    }
}

fn unavailable_text(reason: crate::router::UnavailableReason) -> &'static str {
    use crate::router::UnavailableReason as R;
    match reason {
        R::NoSource => "The input capture source does not support switching computers.",
        R::NoActivation => "The compositor has not activated input capture yet.",
        R::PeerOffline => "The destination computer is offline.",
        R::TargetNotReady => TARGET_NOT_READY,
        R::NoGeometry => "The destination computer is not in the layout yet.",
        R::Held => "A key or mouse button is still held down, so control did not switch.",
        R::Busy => "A computer switch or broadcast is already in progress.",
        R::NoMembers => "No computers are ready to join Broadcast.",
    }
}

pub(super) fn end_text(why: EndReason) -> &'static str {
    match why {
        EndReason::Released => "control was released",
        EndReason::Takeover => "control was taken back",
        EndReason::Locked => "screen is locked",
        EndReason::Sleep => "the computer went to sleep",
        EndReason::MonitorsChanged => "monitor arrangement changed",
        EndReason::Revoked => "access was removed",
        EndReason::Expired => "control lease expired",
        EndReason::Error => "could not apply input",
    }
}

impl Engine {
    /// `Focus` (kait `on_focus_changed`), `LeaseOutcome`, `Unavailable`, `Source`,
    /// `LinkFault`, `Target` (kait `on_target_lease_changed`, `controlled_by`).
    pub(super) fn handle_ctl(&mut self, ev: CtlEvent) {
        match ev {
            CtlEvent::EdgeFailed(why) => self.notice(notice::EDGE_FAILED, edge_text(why)),
            CtlEvent::RepeatedHeld => self.notice(notice::EDGE_FAILED, REPEATED_HELD),
            CtlEvent::RemoteInput(status) => {
                self.core.ctl.remote_input = status;
                self.dirty();
            }
            CtlEvent::SinkCaps(caps) => {
                self.core.ctl.set_sink_caps(caps);
                self.refresh_advertised_caps();
            }
            CtlEvent::SourceCaps(caps) => {
                self.core.ctl.set_source_caps(caps);
                self.push_layout();
                self.refresh_advertised_caps();
            }
            CtlEvent::BroadcastStarted {
                attempt,
                members,
                mode,
            } => {
                self.core.broadcast = Some(BroadcastInfo {
                    attempt,
                    members,
                    mode,
                    evicted: Vec::new(),
                });
                self.dirty();
            }
            CtlEvent::BroadcastRemoved { attempt, peer } => {
                if let Some(bc) = self
                    .core
                    .broadcast
                    .as_mut()
                    .filter(|bc| bc.attempt == attempt)
                {
                    bc.note_evicted(peer);
                    self.dirty();
                }
            }
            CtlEvent::BroadcastEnded(attempt) => {
                self.core.broadcast_finished = self.core.broadcast_finished.max(attempt);
                if self
                    .core
                    .broadcast
                    .as_ref()
                    .is_some_and(|bc| bc.attempt == attempt)
                {
                    self.core.broadcast = None;
                }
                self.dirty();
            }
            CtlEvent::FocusRequestFinished(id) => {
                // Snapshots can combine a Busy denial with an older lease ending.
                if self.core.pending_focus_request == Some(id) {
                    self.core.pending_focus_request = None;
                    self.core.focus_request_finished = Some(id);
                    self.dirty();
                }
            }
            CtlEvent::Focus(view) => self.on_focus(view),
            CtlEvent::LeaseOutcome {
                peer,
                gen,
                req,
                outcome,
                quiet,
            } => {
                self.on_lease_outcome(peer, gen, req, outcome, quiet);
            }
            CtlEvent::Unavailable { action, reason } => {
                let message = match action {
                    crate::router::UnavailableAction::Broadcast => {
                        format!("Could not start Broadcast. {}", unavailable_text(reason))
                    }
                    crate::router::UnavailableAction::Focus(_) => {
                        unavailable_text(reason).to_owned()
                    }
                };
                self.notice(notice::FOCUS_UNAVAILABLE, message);
                self.dirty();
            }
            CtlEvent::Source(state) => self.on_source_state(state),
            CtlEvent::LinkFault { peer, gen, fault } => {
                if !self.core.is_current(peer, gen) {
                    return;
                }
                match fault {
                    LinkFault::Redial => {
                        self.end_session(peer, None, CloseWhy::Protocol("lease"));
                    }
                    LinkFault::Overflow => {
                        self.notice(
                            notice::LINK_STALLED,
                            "Control ended because the connection to the destination computer stalled.",
                        );
                    }
                }
            }
            CtlEvent::Target(t) => self.on_target_event(t),
            // Keyakinannya milik thread pengendali; di sini hanya untuk `AppState`.
            CtlEvent::Holder(h) => {
                if self.core.holder != h {
                    self.core.holder = h;
                    self.dirty();
                }
            }
        }
    }

    fn on_focus(&mut self, view: FocusView) {
        let old = std::mem::replace(&mut self.core.focus, view.clone());
        if let (FocusView::Broadcast { members: prev }, FocusView::Broadcast { members: next }) =
            (&old, &view)
        {
            if let Some(bc) = self.core.broadcast.as_mut() {
                bc.evicted.retain(|p| !next.contains(p));
                for p in prev {
                    if !next.contains(p) {
                        bc.note_evicted(*p);
                    }
                }
            }
        }
        if old != view {
            self.call_hooks(|h, cx| h.on_focus_changed(cx, old, view));
        }
        self.update_power_guard();
        self.dirty();
    }

    fn on_lease_outcome(
        &mut self,
        peer: DeviceId,
        gen: u64,
        req: u64,
        outcome: LeaseOutcome,
        quiet: bool,
    ) {
        if !self.core.is_current(peer, gen) {
            return;
        }
        let id = (gen, req);
        if outcome == LeaseOutcome::Granted {
            self.core.outgoing.insert(peer, id);
        } else if self.core.outgoing.get(&peer) == Some(&id) {
            self.core.outgoing.remove(&peer);
        }
        // A shared pointer retries silently, but still updates the active lease.
        if !quiet {
            if let Some((code, text)) = lease_notice(outcome) {
                if let Some(broadcast) = &mut self.core.broadcast {
                    broadcast.note_evicted(peer);
                }
                self.notice(code, text);
            }
        }
        self.update_power_guard();
        self.dirty();
    }

    fn on_source_state(&mut self, state: SourceState) {
        use api::CaptureStatus;
        // Source events arrive asynchronously. A late stop/start must never
        // override a user's decision to turn capture off.
        let active = source_runs(&self.core.settings);
        match state {
            SourceState::Recovering => {
                self.core.source_recovering = true;
                self.notice(notice::SOURCE_RECOVERY, "Waiting for local input to be released. Retrying automatically. Control of other computers is paused.");
            }
            SourceState::Recovered => {
                self.core.source_recovering = false;
                self.notice(notice::SOURCE_RECOVERY, "Local input is available again.");
            }
            SourceState::Started(_) => {
                self.core.capture = active.then_some(CaptureStatus::Running);
                self.push_layout();
                self.dirty();
            }
            SourceState::Stopped(reason) => {
                self.core.capture = active.then_some(if reason == StopReason::PermissionLost {
                    CaptureStatus::PermissionDenied
                } else {
                    CaptureStatus::Failed
                });
                if active {
                    self.notice(
                        notice::SOURCE_STOPPED,
                        "Input capture stopped. Retry in Settings → Mouse & keyboard.",
                    );
                }
                self.dirty();
            }
            SourceState::StartFailed(kind) => {
                if !active {
                    return;
                }
                self.core.capture = Some(if kind == io::ErrorKind::PermissionDenied {
                    CaptureStatus::PermissionDenied
                } else {
                    CaptureStatus::Failed
                });
                let wayland = self.core.cfg.desktop.is_some_and(|d| d.wayland);
                let msg = if wayland && kind == io::ErrorKind::PermissionDenied {
                    "Wayland input capture was declined. Retry in Settings → Mouse & keyboard."
                        .to_string()
                } else if wayland && kind == io::ErrorKind::Unsupported {
                    "The Wayland InputCapture portal is unavailable. Check your desktop portal or sign in to an X11 session.".to_string()
                } else if kind == io::ErrorKind::PermissionDenied {
                    "Enable Input Monitoring in System permissions.".to_string()
                } else if self.core.source_recovering {
                    "Input capture did not restart. Retry in Settings → Mouse & keyboard."
                        .to_string()
                } else {
                    format!("Could not start input capture ({kind:?}).")
                };
                self.notice(notice::SOURCE_STOPPED, msg);
                self.dirty();
            }
            SourceState::Off => {
                self.core.capture = active.then_some(CaptureStatus::Starting);
                self.dirty();
            }
        }
        self.refresh_advertised_caps();
    }

    /// Lease bersama `peer` pada sesi `gen` berakhir (atau sesinya putus).
    pub(super) fn end_shared_incoming(&mut self, peer: DeviceId, gen: u64) {
        if self.core.shared_incoming.get(&peer) == Some(&gen) {
            self.core.shared_incoming.remove(&peer);
            self.end_shared_focus(peer, gen);
        }
    }

    fn end_shared_focus(&mut self, peer: DeviceId, gen: u64) {
        if self.core.shared_focus == Some((peer, gen)) {
            self.core.shared_focus = None;
            self.call_hooks(|h, cx| h.on_target_lease_changed(cx, None));
        }
    }

    fn on_target_event(&mut self, ev: TargetEvent) {
        match ev {
            TargetEvent::LeaseStarted {
                peer,
                gen,
                purpose,
                shared,
            } => {
                if !self.core.is_current(peer, gen) {
                    return;
                }
                let allowed = self.core.trust.get(&peer).is_some_and(|tp| {
                    tp.perms.control
                        && (!matches!(purpose, LeasePurpose::Broadcast { .. })
                            || tp.perms.broadcast)
                });
                if !allowed
                    || self
                        .core
                        .takeover_until
                        .is_some_and(|until| self.now() < until)
                {
                    self.tgt_cmd(TgtCmd::EndPeer {
                        peer,
                        why: if allowed {
                            EndReason::Takeover
                        } else {
                            EndReason::Revoked
                        },
                    });
                    return;
                }
                if shared {
                    // Shared controllers have a separate list in AppState.
                    // Kait `on_target_lease_changed` berslot tunggal dan berarti
                    // "fokus pengendali P pindah ke saya": hanya lease `Focus`
                    // (pointer diserahkan ke sini) yang dilaporkan, dan hanya
                    // selagi tidak ada lease klasik; lease `Follow` (N serentak)
                    // tak terlihat kait. Pengikut tetap melihat `on_focus_changed`.
                    self.core.shared_incoming.insert(peer, gen);
                    if purpose == LeasePurpose::Focus && self.core.incoming.is_none() {
                        self.core.shared_focus = Some((peer, gen));
                        self.call_hooks(|h, cx| {
                            h.on_target_lease_changed(cx, Some((peer, purpose)))
                        });
                    }
                    self.update_power_guard();
                    self.dirty();
                    return;
                }
                self.core.shared_focus = None;
                self.core.incoming = Some((peer, gen, purpose));
                self.core.controlled_by = Some(ControlledBy {
                    peer,
                    broadcast: matches!(purpose, LeasePurpose::Broadcast { .. }),
                });
                self.call_hooks(|h, cx| h.on_target_lease_changed(cx, Some((peer, purpose))));
            }
            TargetEvent::SharedFocusEnded { peer, gen } => self.end_shared_focus(peer, gen),
            TargetEvent::LeaseEnded {
                peer,
                gen,
                why,
                shared,
                interrupted_button,
            } => {
                if shared {
                    if self.core.shared_incoming.get(&peer) != Some(&gen) {
                        return;
                    }
                    self.end_shared_incoming(peer, gen);
                } else if self
                    .core
                    .incoming
                    .is_some_and(|(p, g, _)| p == peer && g == gen)
                {
                    self.core.incoming = None;
                    self.core.controlled_by = None;
                    self.call_hooks(|h, cx| h.on_target_lease_changed(cx, None));
                    if why != EndReason::Released && !interrupted_button {
                        self.notice(
                            notice::LEASE_ENDED,
                            format!(
                                "This computer is no longer controlled remotely: {}.",
                                end_text(why)
                            ),
                        );
                    }
                } else {
                    // A late event from an old connection must not tell the
                    // user to release buttons during a new control session.
                    return;
                }
                if interrupted_button {
                    self.notice(
                        notice::REMOTE_BUTTON_INTERRUPTED,
                        "Remote control stopped. If a drag is stuck, release the mouse buttons and move the pointer using this computer’s mouse or touchpad.",
                    );
                }
            }
            TargetEvent::ApplyFailed(kind) => {
                self.notice(
                    notice::LEASE_ENDED,
                    format!("Could not apply input from the controller ({kind:?})."),
                );
            }
            TargetEvent::ReleaseFailed(kind) => {
                self.notice(
                    notice::LEASE_ENDED,
                    format!("Could not release held keys ({kind:?}). Tetituts will retry."),
                );
            }
        }
        self.update_power_guard();
        self.dirty();
    }
}

impl BroadcastInfo {
    fn note_evicted(&mut self, peer: DeviceId) {
        if self.members.iter().any(|(m, _)| *m == peer) && !self.evicted.contains(&peer) {
            self.evicted.push(peer);
        }
    }
}

fn lease_notice(outcome: LeaseOutcome) -> Option<(&'static str, String)> {
    match outcome {
        LeaseOutcome::Granted | LeaseOutcome::Ended(EndReason::Released) => None,
        LeaseOutcome::Denied(why) => Some((
            notice::FOCUS_UNAVAILABLE,
            format!(
                "The destination computer did not allow control: {}.",
                deny_text(why)
            ),
        )),
        LeaseOutcome::Expired => Some((
            notice::LEASE_ENDED,
            "Control ended because the destination computer stopped responding.".into(),
        )),
        LeaseOutcome::Ended(why) => Some((
            notice::LEASE_ENDED,
            format!("Control ended: {}.", end_text(why)),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_notice_keeps_first_advice_and_names_no_specific_keys() {
        assert_eq!(
            edge_text(control::EdgeFailure::Held),
            "Release the held key or mouse button, then cross again."
        );
        assert_eq!(
            unavailable_text(crate::router::UnavailableReason::Held),
            "A key or mouse button is still held down, so control did not switch."
        );
        assert_eq!(REPEATED_HELD, "The system still reports a key or button as held. Press and release each mouse button and modifier key once. If this persists, restart the computer to clear it.");
    }
}
