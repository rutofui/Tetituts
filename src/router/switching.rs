//! Perpindahan fokus dan kepemilikan lease, termasuk kembali ke input lokal.

use super::*;

impl Router {
    /// A -> B: lepas tuts di A, akhiri lease A, tunggu `Ended`/masa lease.
    pub(super) fn begin_a_to_b(
        &mut self,
        r: Remote,
        action: Action,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> State {
        self.release_ups(&r, out);
        self.stale.extend(r.sent.keys());
        out.push(RouterOut::EndLease {
            peer: r.peer,
            req: r.req,
        });
        match self.peers.get(&r.peer).copied() {
            Some(p) => State::Switching(Switching {
                phase: Phase::Ending {
                    action,
                    old: r.peer,
                    old_req: r.req,
                },
                deadline: add(now, p.lease_lifetime),
            }),
            None => self.advance_after_end(action, now, held, out),
        }
    }

    fn advance_after_end(
        &mut self,
        action: Action,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> State {
        match self.wait_for_input(action, now) {
            Some(sw) => self.step_switching(sw, now, held, out),
            None => self.fail_switch(out),
        }
    }

    fn wait_for_input(&self, action: Action, now: Instant) -> Option<Switching> {
        let timeout = match &action {
            Action::Focus { to, .. } => self.peers.get(to).map(|p| p.grant_timeout),
            Action::Broadcast { members, .. } => members
                .iter()
                .filter_map(|(p, _)| self.peers.get(p))
                .map(|p| p.grant_timeout)
                .max(),
        }?;
        Some(Switching {
            phase: Phase::Free(action),
            deadline: add(now, timeout),
        })
    }

    // -------------------------------------------------------------- switching

    pub(super) fn launch_focus(
        &mut self,
        to: DeviceId,
        cursor: Pt,
        edge: Option<DirectedEdge>,
        follow: bool,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let Some(params) = self.peers.get(&to).copied() else {
            return self.fail_switch(out);
        };
        let req = self.new_req();
        out.push(RouterOut::RequestLease {
            peer: to,
            req,
            purpose: if follow {
                LeasePurpose::Follow
            } else {
                LeasePurpose::Focus
            },
        });
        State::Switching(Switching {
            phase: Phase::Granting(PendingFocus {
                to,
                cursor,
                req,
                edge,
                granted: false,
                follow,
            }),
            deadline: add(now, params.grant_timeout),
        })
    }

    pub(super) fn fail_switch(&mut self, out: &mut Vec<RouterOut>) -> State {
        self.restore_local(Leave::Release, out);
        State::Local
    }

    /// Kembali ke keadaan lokal: lepas capture, fokus lokal. Memperbarui
    /// `self.state` ke `Local`.
    pub(super) fn restore_local(&mut self, how: Leave, out: &mut Vec<RouterOut>) {
        let at = match how {
            Leave::At(at) => Some(at),
            _ => self.home,
        };
        let was_suppress = self.capture == CaptureMode::Suppress;
        if !matches!(how, Leave::SourceStopped) {
            match self.method {
                Method::Barriers => {
                    if let Some(a) = self.activation {
                        out.push(RouterOut::Release {
                            activation: Some(a),
                            at,
                        });
                    } else if was_suppress {
                        out.push(RouterOut::SetCapture(CaptureMode::Observe));
                    }
                }
                Method::Observe => {
                    if was_suppress {
                        out.push(RouterOut::Release {
                            activation: None,
                            at,
                        });
                    }
                }
                Method::None => {
                    if was_suppress {
                        out.push(RouterOut::SetCapture(CaptureMode::Observe));
                    }
                }
            }
        }
        self.capture = CaptureMode::Observe;
        self.activation = None;
        self.set_focus(FocusView::Local, out);
        self.state = State::Local;
        self.home = None;
        self.armed = false;
        self.entry_motion = None;
        self.push = None;
        self.stale.clear();
        self.motion_acc = (0, 0);
        if let Some(p) = at {
            self.last_pos = Some(p);
        }
    }

    fn enter_remote(
        &mut self,
        pending: PendingFocus,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let PendingFocus {
            to,
            cursor,
            req,
            edge,
            follow,
            ..
        } = pending;
        let park_at = edge.and(self.home);
        // A display can move or shrink while the grant is in flight. Use
        // the same bounds for the initial placement and subsequent motion.
        // Following a shared pointer never places it or requires a monitor.
        let (cursor, entry) = if follow {
            (cursor, None)
        } else {
            let surfaces = self.peer_surfaces(to);
            let Some((cursor, surface)) = nearest_surface(&surfaces, cursor) else {
                out.push(RouterOut::EndLease { peer: to, req });
                return self.fail_switch(out);
            };
            let (x, y) = norm_in(&surface.rect, cursor);
            (
                cursor,
                Some(Input::MoveTo {
                    monitor: surface.index,
                    x,
                    y,
                }),
            )
        };
        if self.capture == CaptureMode::Observe {
            out.push(RouterOut::SetCapture(CaptureMode::Suppress));
            self.capture = CaptureMode::Suppress;
            if let Some((x, y)) = park_at {
                out.push(RouterOut::WarpLocal { x, y });
            }
        }
        self.set_focus(FocusView::Peer(to), out);
        self.motion_acc = (0, 0);
        if let Some(input) =
            entry.filter(|_| self.peers.get(&to).is_none_or(|p| p.pointer_absolute))
        {
            out.push(RouterOut::SendEntry { peer: to, input });
        }
        State::Remote(Remote {
            peer: to,
            req,
            cursor,
            entered_at: now,
            sent: BTreeMap::new(),
            // Masuk `Focus` ke peer bersama: sesudah `MoveTo` masuk, kursor
            // milik pemegang dan gerakan berikutnya mentah.
            follow: follow || self.peers.get(&to).is_some_and(|p| p.shared),
        })
    }

    pub(super) fn poll(&mut self, now: Instant, held: &dyn HeldProbe, out: &mut Vec<RouterOut>) {
        match self.take() {
            State::Switching(sw) => self.state = self.step_switching(sw, now, held, out),
            State::Broadcast(b) => {
                let b = self.bcast_poll(b, now, held, out);
                self.state = self.bcast_settle(b, out);
            }
            other => self.state = other,
        }
    }

    fn step_switching(
        &mut self,
        sw: Switching,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let Switching { phase, deadline } = sw;
        match phase {
            // A timer may wake after the OS has stopped reporting a held key.
            // A clean probe cannot extend an expired handoff.
            Phase::Free(action) if now >= deadline => {
                let unavailable = match action {
                    // `Follow` gagal diam-diam: pengendali mencoba lagi.
                    Action::Focus { follow: true, .. } => None,
                    Action::Focus { to, .. } => {
                        Some(UnavailableAction::Focus(FocusTarget::Peer(to)))
                    }
                    Action::Broadcast { .. } => Some(UnavailableAction::Broadcast),
                };
                if let Some(action) = unavailable {
                    out.push(RouterOut::Unavailable {
                        action,
                        reason: UnavailableReason::Held,
                    });
                }
                self.fail_switch(out)
            }
            Phase::Free(action) => {
                // Sudah `Suppress` (A -> B): tuts milik sesi lama sudah dilepas,
                // tidak ada yang perlu ditunggu.
                if self.capture == CaptureMode::Observe && self.blocked_visible(held) {
                    return State::Switching(Switching {
                        phase: Phase::Free(action),
                        deadline,
                    });
                }
                match action {
                    Action::Focus { to, cursor, follow } => {
                        self.launch_focus(to, cursor, None, follow, now, out)
                    }
                    Action::Broadcast { members, mode } => {
                        self.launch_broadcast(members, mode, now, out)
                    }
                }
            }
            Phase::Ending { action, .. } if now >= deadline => {
                self.advance_after_end(action, now, held, out)
            }
            Phase::Granting(pending) if now >= deadline => {
                // A retry may still be queued behind a previous request when
                // its own deadline expires. Cancel it before returning locally.
                out.push(RouterOut::EndLease {
                    peer: pending.to,
                    req: pending.req,
                });
                if pending.granted && !pending.follow {
                    out.push(RouterOut::Unavailable {
                        action: UnavailableAction::Focus(FocusTarget::Peer(pending.to)),
                        reason: UnavailableReason::Held,
                    });
                }
                self.fail_switch(out)
            }
            Phase::Granting(pending) if pending.granted && !self.blocked_visible(held) => {
                self.enter_remote(pending, now, out)
            }
            phase => State::Switching(Switching { phase, deadline }),
        }
    }

    // ------------------------------------------------------------------ lease

    pub(super) fn on_lease(
        &mut self,
        peer: DeviceId,
        req: u64,
        event: LeaseEvent,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        match self.take() {
            State::Switching(Switching {
                phase: Phase::Granting(mut pending),
                deadline,
            }) if pending.to == peer && pending.req == req => {
                self.state = if event != LeaseEvent::Granted {
                    self.fail_switch(out)
                } else if pending.granted
                    || (self.capture == CaptureMode::Observe && self.blocked_visible(held))
                {
                    // A duplicate grant must neither restart the deadline nor bypass a held key.
                    pending.granted = true;
                    State::Switching(Switching {
                        phase: Phase::Granting(pending),
                        deadline,
                    })
                } else {
                    self.enter_remote(pending, now, out)
                };
            }
            State::Switching(Switching {
                phase:
                    Phase::Ending {
                        action,
                        old,
                        old_req,
                    },
                ..
            }) if old == peer && old_req == req && event != LeaseEvent::Granted => {
                self.state = self.advance_after_end(action, now, held, out);
            }
            State::Remote(r) if r.peer == peer && r.req == req => match event {
                LeaseEvent::Granted => self.state = State::Remote(r),
                LeaseEvent::Denied(_) | LeaseEvent::Ended(_) | LeaseEvent::Expired => {
                    self.leave_remote(r, Leave::LeaseEnded, out);
                }
            },
            State::Broadcast(mut b) => {
                let matched = b.has_request(peer, req);
                if matched {
                    self.bcast_lease(&mut b, peer, event, held, out, now);
                } else {
                    self.stray(peer, req, event, out);
                }
                self.state = self.bcast_settle(b, out);
            }
            other => {
                // This also covers grants for the old lease while waiting for
                // release. End it again without extending the deadline.
                self.stray(peer, req, event, out);
                self.state = other;
            }
        }
    }

    /// Hasil lease untuk `req` yang tidak aktif: `Granted` dijawab `EndLease`
    /// (tanpa `Suppress`), lainnya diabaikan.
    fn stray(&self, peer: DeviceId, req: u64, event: LeaseEvent, out: &mut Vec<RouterOut>) {
        if event == LeaseEvent::Granted {
            out.push(RouterOut::EndLease { peer, req });
        }
    }

    /// A live connection that withdrew input still needs explicit lease
    /// cleanup. Other destinations, including Broadcast members, stay usable.
    pub(super) fn on_target_unavailable(
        &mut self,
        peer: DeviceId,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        let connected = self.peers.contains_key(&peer);
        if self
            .push
            .as_ref()
            .is_some_and(|p| p.edge.destination().device == hexid::encode(&peer))
        {
            self.reset_push();
        }
        match self.take() {
            State::Switching(mut sw) => {
                self.state = if !sw.phase.retain_destinations(peer) {
                    if connected {
                        if let Phase::Granting(pending) = &sw.phase {
                            out.push(RouterOut::EndLease {
                                peer,
                                req: pending.req,
                            });
                        }
                    }
                    // The request was already accepted, so losing its
                    // destination before the grant must not fail silently.
                    if let Some(to) = sw.phase.requested_focus() {
                        out.push(RouterOut::Unavailable {
                            action: UnavailableAction::Focus(FocusTarget::Peer(to)),
                            reason: if connected {
                                UnavailableReason::TargetNotReady
                            } else {
                                UnavailableReason::PeerOffline
                            },
                        });
                    }
                    self.fail_switch(out)
                } else {
                    match sw.phase {
                        Phase::Ending { old, action, .. } if old == peer && !connected => {
                            self.advance_after_end(action, now, held, out)
                        }
                        _ => State::Switching(sw),
                    }
                };
            }
            State::Remote(r) if r.peer == peer => {
                self.leave_remote(
                    r,
                    if connected {
                        Leave::Release
                    } else {
                        Leave::LeaseEnded
                    },
                    out,
                );
            }
            State::Broadcast(mut b) => {
                self.bcast_remove(&mut b, peer, connected, out);
                self.state = self.bcast_settle(b, out);
            }
            other => self.state = other,
        }
        self.apply_barriers(false, out);
    }

    // ------------------------------------------------------------------ leave

    /// Keluar dari `Switching`/`Remote`/`Broadcast` ke `Local`; tidak berbuat
    /// apa pun bila sudah `Local`.
    pub(super) fn go_local(&mut self, how: Leave, out: &mut Vec<RouterOut>) {
        match self.take() {
            State::Local => self.reset_push(),
            State::Switching(sw) => {
                if let Phase::Granting(PendingFocus { to, req, .. }) = sw.phase {
                    if !matches!(how, Leave::LeaseEnded) {
                        out.push(RouterOut::EndLease { peer: to, req });
                    }
                }
                self.restore_local(how, out);
            }
            State::Remote(r) => self.leave_remote(r, how, out),
            State::Broadcast(b) => self.leave_bcast(b, how, out),
        }
    }

    // ------------------------------------------------------------------ focus

    pub(super) fn on_focus(
        &mut self,
        target: FocusTarget,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        let to = match target {
            FocusTarget::Peer(peer) if peer != self.self_id => peer,
            _ => {
                self.go_local(Leave::Release, out);
                return;
            }
        };
        let unavailable = |reason| RouterOut::Unavailable {
            action: UnavailableAction::Focus(target),
            reason,
        };
        match self.state {
            State::Remote(ref r) if r.peer == to => return,
            State::Local | State::Remote(_) => {}
            State::Switching(_) | State::Broadcast(_) => {
                out.push(unavailable(UnavailableReason::Busy));
                return;
            }
        }
        if let Some(reason) = self.source_unavailable() {
            out.push(unavailable(reason));
            return;
        }
        let Some(params) = self.peers.get(&to) else {
            out.push(unavailable(UnavailableReason::PeerOffline));
            return;
        };
        if !params.input_ready {
            out.push(unavailable(UnavailableReason::TargetNotReady));
            return;
        }
        // Pengendali mati: ke peer non-bersama sama seperti tanpa sumber.
        if !self.reachable(&to) {
            out.push(unavailable(UnavailableReason::NoSource));
            return;
        }
        let surfaces = self.peer_surfaces(to);
        let primary = self
            .peer_monitors
            .get(&to)
            .and_then(|list| list.iter().position(|m| m.primary))
            .and_then(|i| u16::try_from(i).ok());
        let Some(surface) = primary
            .and_then(|i| surfaces.iter().find(|s| s.index == i))
            .or_else(|| surfaces.first())
        else {
            out.push(unavailable(UnavailableReason::NoGeometry));
            return;
        };
        let cursor = (
            surface.rect.x + surface.rect.width / 2,
            surface.rect.y + surface.rect.height / 2,
        );
        let action = Action::Focus {
            to,
            cursor,
            follow: false,
        };
        self.start_switch(action, now, held, out);
    }

    /// Dari `Local`: tunggu tidak ada yang tertahan lalu minta lease; dari
    /// `Remote`: lewat A -> B.
    pub(super) fn start_switch(
        &mut self,
        action: Action,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        self.state = match self.take() {
            State::Remote(r) => self.begin_a_to_b(r, action, now, held, out),
            State::Local => {
                self.home = self.home.or(self.last_pos);
                match self.wait_for_input(action, now) {
                    Some(sw) => State::Switching(sw),
                    None => self.fail_switch(out),
                }
            }
            other => other,
        };
    }

    /// `RouterIn::Follow`: seperti fokus manual tetapi lease `Follow`, tanpa
    /// penempatan kursor, dan tanpa `Unavailable` bila tidak dapat dilakukan
    /// (pengendali mencoba lagi sendiri).
    pub(super) fn on_follow(
        &mut self,
        to: DeviceId,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        match &self.state {
            State::Local => {}
            State::Remote(r) if r.peer != to => {}
            State::Remote(_) | State::Switching(_) | State::Broadcast(_) => return,
        }
        if self.source_unavailable().is_some()
            || !self
                .peers
                .get(&to)
                .is_some_and(|p| p.shared && p.input_ready)
        {
            return;
        }
        // Kursor virtual tidak dipakai pada `follow`.
        let action = Action::Focus {
            to,
            cursor: (0, 0),
            follow: true,
        };
        self.start_switch(action, now, held, out);
    }
}
