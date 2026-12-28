//! Seleksi anggota, lease per tujuan, dan pengiriman input Broadcast.

use super::*;
use crate::broadcast::Broadcast;
use std::num::NonZeroUsize;

enum MemberState {
    Requested,
    /// `Granted` tiba, menunggu tidak ada yang tertahan sebelum `Suppress`.
    Granted,
    Joined(Session),
}

struct Member {
    req: u64,
    monitor: u16,
    deadline: Instant,
    state: MemberState,
    chord_swap: bool,
    sent: BTreeMap<Control, Control>,
}

pub(super) struct BroadcastSession {
    group: Broadcast,
    members: BTreeMap<DeviceId, Member>,
    pub(super) entered_at: Option<Instant>,
    /// Kontrol yang masih Down pada sumber, termasuk yang disaring mode.
    held: BTreeSet<Control>,
    /// Monitor lokal tempat Broadcast dimulai (koordinat OS: x, y, w, h).
    mon: Rect,
    cursor: Pt,
}

impl BroadcastSession {
    pub(super) fn has_request(&self, peer: DeviceId, req: u64) -> bool {
        self.members
            .get(&peer)
            .is_some_and(|member| member.req == req)
    }

    pub(super) fn waiting_for_release(&self) -> bool {
        self.members
            .values()
            .any(|member| matches!(member.state, MemberState::Granted))
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.members
            .values()
            .filter(|member| !matches!(member.state, MemberState::Joined(_)))
            .map(|member| member.deadline)
            .min()
    }

    fn joined(&self) -> Vec<DeviceId> {
        self.members
            .iter()
            .filter(|(_, m)| matches!(m.state, MemberState::Joined(_)))
            .map(|(p, _)| *p)
            .collect()
    }
}
impl Router {
    #[cfg(feature = "net")]
    pub(crate) fn broadcast_selected(&self, peer: DeviceId) -> bool {
        match &self.state {
            State::Broadcast(b) => b.members.contains_key(&peer),
            State::Switching(Switching {
                phase:
                    Phase::Free(Action::Broadcast { members, .. })
                    | Phase::Ending {
                        action: Action::Broadcast { members, .. },
                        ..
                    },
                ..
            }) => members.iter().any(|(id, _)| *id == peer),
            _ => false,
        }
    }

    /// A lease names a display by index. Do not let a replacement display
    /// inherit the original selection, even while waiting for the first grant.
    pub(super) fn check_broadcast_displays(
        &mut self,
        next: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
        out: &mut Vec<RouterOut>,
    ) {
        let state = self.take();
        let unchanged = |peer: &DeviceId, index: u16| {
            let index = usize::from(index);
            let old = self.peer_monitors.get(peer).and_then(|ms| ms.get(index));
            let new = next.get(peer).and_then(|ms| ms.get(index));
            old.map(|m| &m.id) == new.map(|m| &m.id)
        };
        self.state = match state {
            State::Broadcast(mut b) => {
                let lost: Vec<_> = b
                    .members
                    .iter()
                    .filter(|(peer, m)| !unchanged(peer, m.monitor))
                    .map(|(peer, _)| *peer)
                    .collect();
                for peer in lost {
                    self.bcast_remove(&mut b, peer, true, out);
                }
                self.bcast_settle(b, out)
            }
            State::Switching(mut sw) => match &mut sw.phase {
                Phase::Free(Action::Broadcast { members, .. })
                | Phase::Ending {
                    action: Action::Broadcast { members, .. },
                    ..
                } => {
                    members.retain(|(peer, index)| unchanged(peer, *index));
                    if members.is_empty() {
                        self.fail_switch(out)
                    } else {
                        State::Switching(sw)
                    }
                }
                _ => State::Switching(sw),
            },
            other => other,
        };
    }

    pub(super) fn on_broadcast_start(
        &mut self,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        let unavailable = |reason| RouterOut::Unavailable {
            action: UnavailableAction::Broadcast,
            reason,
        };
        let mut seen = BTreeSet::new();
        let members: Vec<(DeviceId, u16)> = members
            .into_iter()
            .filter(|(p, _)| *p != self.self_id && self.reachable(p) && seen.insert(*p))
            .collect();
        match self.take() {
            State::Broadcast(b) => {
                let b = self.bcast_reselect(b, members, mode, now, out);
                self.state = self.bcast_settle(b, out);
            }
            // `Remote`: sama dengan `Local`, tetapi lewat A -> B (lepas tuts di A,
            // `EndLease` A, tunggu `Ended`/masa lease, baru Broadcast). Pada
            // Barriers aktivasi lease A masih hidup, jadi lolos NoActivation.
            st @ (State::Local | State::Remote(_)) => {
                self.state = st;
                let invalid = if members.is_empty() {
                    Some(UnavailableReason::NoMembers)
                } else if let Some(reason) = self.source_unavailable() {
                    Some(reason)
                } else if self.local_start().is_none() {
                    Some(UnavailableReason::NoGeometry)
                } else {
                    None
                };
                if let Some(reason) = invalid {
                    out.push(unavailable(reason));
                } else {
                    self.start_switch(Action::Broadcast { members, mode }, now, held, out);
                }
            }
            other => {
                self.state = other;
                out.push(unavailable(UnavailableReason::Busy));
            }
        }
    }

    pub(super) fn launch_broadcast(
        &mut self,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let (Some(group), Some((mon, cursor))) = (
            Broadcast::new(mode, NonZeroUsize::new(BROADCAST_QUEUE).expect("non-zero")),
            self.local_start(),
        ) else {
            return self.fail_switch(out);
        };
        let mut b = BroadcastSession {
            group,
            members: BTreeMap::new(),
            entered_at: None,
            held: BTreeSet::new(),
            mon,
            cursor,
        };
        for (peer, monitor) in members {
            self.bcast_request(&mut b, peer, monitor, now, out);
        }
        if b.members.is_empty() {
            return self.fail_switch(out);
        }
        State::Broadcast(b)
    }

    fn bcast_request(
        &mut self,
        b: &mut BroadcastSession,
        peer: DeviceId,
        monitor: u16,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) {
        let Some(params) = self.peers.get(&peer).copied() else {
            return;
        };
        let req = self.new_req();
        out.push(RouterOut::RequestLease {
            peer,
            req,
            purpose: LeasePurpose::Broadcast { monitor },
        });
        b.members.insert(
            peer,
            Member {
                req,
                monitor,
                deadline: add(now, params.grant_timeout),
                state: MemberState::Requested,
                chord_swap: params.swap_ctrl_cmd,
                sent: BTreeMap::new(),
            },
        );
    }

    fn bcast_reselect(
        &mut self,
        mut b: BroadcastSession,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> BroadcastSession {
        // Lepas dulu kontrol tertahan yang tidak lagi diteruskan mode baru:
        // sesudah `set_mode`, `Up`-nya akan disaring.
        let dropped: Vec<Control> = b
            .held
            .iter()
            .copied()
            .filter(|c| !mode.includes(Input::Up(*c)))
            .collect();
        for c in dropped {
            self.bcast_dispatch(&mut b, Input::Up(c), out);
            // Pengulangan fisik tetap milik tekanan lama hingga Up asli.
            b.held.insert(c);
        }
        b.group.set_mode(mode);
        let wanted: BTreeMap<DeviceId, u16> = members.into_iter().collect();
        let drop: Vec<DeviceId> = b
            .members
            .iter()
            .filter(|(p, m)| wanted.get(*p) != Some(&m.monitor))
            .map(|(p, _)| *p)
            .collect();
        for p in drop {
            self.bcast_remove(&mut b, p, true, out);
        }
        for (peer, monitor) in wanted {
            if !b.members.contains_key(&peer) {
                self.bcast_request(&mut b, peer, monitor, now, out);
            }
        }
        b
    }

    /// Cancel pending requests too. ControllerLease answers late grants with End.
    pub(super) fn bcast_remove(
        &mut self,
        b: &mut BroadcastSession,
        peer: DeviceId,
        end_lease: bool,
        out: &mut Vec<RouterOut>,
    ) {
        let Some(m) = b.members.remove(&peer) else {
            return;
        };
        if let MemberState::Joined(session) = m.state {
            b.group.detach(peer, session);
        }
        if end_lease {
            out.push(RouterOut::EndLease { peer, req: m.req });
        }
        if !matches!(m.state, MemberState::Requested) && b.entered_at.is_some() {
            let members = b.joined();
            self.set_focus(FocusView::Broadcast { members }, out);
        }
    }

    pub(super) fn bcast_lease(
        &mut self,
        b: &mut BroadcastSession,
        peer: DeviceId,
        event: LeaseEvent,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
        now: Instant,
    ) {
        match event {
            LeaseEvent::Granted => {
                if let Some(m) = b.members.get_mut(&peer) {
                    if matches!(m.state, MemberState::Requested) {
                        m.state = MemberState::Granted;
                    }
                }
                self.bcast_activate(b, held, out, now);
            }
            LeaseEvent::Denied(_) | LeaseEvent::Ended(_) | LeaseEvent::Expired => {
                self.bcast_remove(b, peer, false, out);
            }
        }
    }

    /// Anggota yang sudah `Granted` masuk lewat `Broadcast::select`; `Suppress`
    /// setelah `Granted` pertama dan bila tidak ada yang tertahan.
    fn bcast_activate(
        &mut self,
        b: &mut BroadcastSession,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
        now: Instant,
    ) {
        let waiting: Vec<DeviceId> = b
            .members
            .iter()
            .filter(|(_, m)| matches!(m.state, MemberState::Granted))
            .map(|(p, _)| *p)
            .collect();
        if waiting.is_empty() {
            return;
        }
        // Anggota tanpa izin Broadcast atau tanpa parameter tidak pernah masuk:
        // akhiri lease-nya tanpa mengubah capture.
        let (waiting, unfit): (Vec<DeviceId>, Vec<DeviceId>) = waiting
            .into_iter()
            .partition(|p| self.peers.get(p).is_some_and(|q| q.broadcast_approved));
        for peer in unfit {
            if let Some(m) = b.members.remove(&peer) {
                out.push(RouterOut::EndLease { peer, req: m.req });
            }
        }
        if waiting.is_empty() {
            return;
        }
        if b.entered_at.is_none() {
            if self.blocked_visible(held) {
                return;
            }
            out.push(RouterOut::SetCapture(CaptureMode::Suppress));
            self.capture = CaptureMode::Suppress;
            b.entered_at = Some(now);
        }
        for peer in waiting {
            let Some(params) = self.peers.get(&peer).copied() else {
                if let Some(m) = b.members.remove(&peer) {
                    out.push(RouterOut::EndLease { peer, req: m.req });
                }
                continue;
            };
            let session = Session {
                connection: params.connection,
                lease: self.new_grant(),
            };
            let req = b.members.get(&peer).map_or(0, |m| m.req);
            match b.group.select(peer, session, params.broadcast_approved) {
                Some(queue) => {
                    if let Some(m) = b.members.get_mut(&peer) {
                        m.state = MemberState::Joined(session);
                        m.chord_swap = params.swap_ctrl_cmd;
                    }
                    out.push(RouterOut::BroadcastJoined {
                        peer,
                        req,
                        session,
                        queue,
                    });
                }
                None => {
                    b.members.remove(&peer);
                    out.push(RouterOut::EndLease { peer, req });
                }
            }
        }
        let members = b.joined();
        if !members.is_empty() {
            self.set_focus(FocusView::Broadcast { members }, out);
        }
    }

    pub(super) fn bcast_poll(
        &mut self,
        mut b: BroadcastSession,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> BroadcastSession {
        let expired: Vec<DeviceId> = b
            .members
            .iter()
            .filter(|(_, m)| !matches!(m.state, MemberState::Joined(_)) && now >= m.deadline)
            .map(|(p, _)| *p)
            .collect();
        for p in expired {
            self.bcast_remove(&mut b, p, true, out);
        }
        self.bcast_activate(&mut b, held, out, now);
        b
    }

    pub(super) fn bcast_dispatch(
        &mut self,
        b: &mut BroadcastSession,
        input: Input,
        out: &mut Vec<RouterOut>,
    ) {
        let input = match input {
            Input::Motion { dx, dy } => {
                let Rect {
                    x,
                    y,
                    width: w,
                    height: h,
                } = b.mon;
                b.cursor = (
                    (b.cursor.0 + i64::from(dx)).clamp(x, x + (w - 1).max(0)),
                    (b.cursor.1 + i64::from(dy)).clamp(y, y + (h - 1).max(0)),
                );
                let conv = |c: i64, origin: i64, span: i64| {
                    normalize(
                        to_i32(c - origin).unwrap_or(0),
                        span.clamp(0, i64::from(u32::MAX)) as u32,
                    )
                };
                Input::MoveTo {
                    monitor: ALL_MONITORS,
                    x: conv(b.cursor.0, x, w),
                    y: conv(b.cursor.1, y, h),
                }
            }
            Input::MoveTo { .. } => return,
            other => other,
        };
        let detached = match input {
            Input::Down(c) => {
                if swap_control(c) != c && !b.held.iter().any(|k| swap_control(*k) != *k) {
                    for (peer, m) in &mut b.members {
                        m.chord_swap = self.peers.get(peer).is_some_and(|p| p.swap_ctrl_cmd);
                    }
                }
                let first = b.held.insert(c);
                if !b.group.mode().includes(input) {
                    return;
                }
                b.group.dispatch_selected(|peer| {
                    let member = b.members.get_mut(peer)?;
                    if first {
                        let mapped = if member.chord_swap {
                            swap_control(c)
                        } else {
                            c
                        };
                        member.sent.insert(c, mapped);
                    }
                    member.sent.get(&c).copied().map(Input::Down)
                })
            }
            Input::Up(c) => {
                b.held.remove(&c);
                b.group.dispatch_selected(|peer| {
                    b.members.get_mut(peer)?.sent.remove(&c).map(Input::Up)
                })
            }
            other => b.group.dispatch(other),
        };
        let mut evicted = false;
        for peer in detached {
            if let Some(m) = b.members.remove(&peer) {
                evicted = true;
                out.push(RouterOut::EndLease { peer, req: m.req });
            }
        }
        let members = b.joined();
        if b.entered_at.is_some() && (!members.is_empty() || evicted) {
            self.set_focus(FocusView::Broadcast { members }, out);
        }
    }

    /// Setelah perubahan anggota: kembali lokal bila tak ada anggota tersisa
    /// (yang masuk maupun yang masih menunggu `Granted`).
    pub(super) fn bcast_settle(&mut self, b: BroadcastSession, out: &mut Vec<RouterOut>) -> State {
        if b.members.is_empty() {
            self.leave_bcast(b, Leave::Release, out);
            return State::Local;
        }
        State::Broadcast(b)
    }

    pub(super) fn leave_bcast(
        &mut self,
        mut b: BroadcastSession,
        how: Leave,
        out: &mut Vec<RouterOut>,
    ) {
        if !matches!(how, Leave::LeaseEnded) {
            for c in std::mem::take(&mut b.held) {
                b.group.dispatch_selected(|peer| {
                    b.members.get_mut(peer)?.sent.remove(&c).map(Input::Up)
                });
            }
            b.group.finish();
            for (peer, m) in &b.members {
                out.push(RouterOut::EndLease {
                    peer: *peer,
                    req: m.req,
                });
            }
        } else {
            b.group.stop();
        }
        self.restore_local(how, out);
    }
}
