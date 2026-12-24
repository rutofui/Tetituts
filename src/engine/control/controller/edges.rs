//! One explicit edge handoff at a time. Background Follow attempts never
//! create an attempt, even when they use the same peer or connection.
use super::*;
use crate::engine::api::{EdgeAttempt, EdgeMode, EdgeOrigin, EdgeOutcome, EdgeState, HolderRole};
use crate::engine::diagnostics::{Diagnostics, Event};
use crate::layout::DirectedEdge;
use crate::layout_doc::hexid;
use crate::router::{EdgeStatus, LeaseEvent};

const COOLDOWN: Duration = Duration::from_secs(4);

const HISTORY_LIMIT: usize = 64;
const HELD_WINDOW: Duration = Duration::from_secs(30);

struct RecentFailure {
    edge: DirectedEdge,
    last_notice: Instant,
    last_failure: Instant,
    held: u8,
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

fn block_reason(status: EdgeStatus) -> Option<EdgeFailure> {
    match status {
        EdgeStatus::Held => Some(EdgeFailure::Held),
        EdgeStatus::Offline => Some(EdgeFailure::Offline),
        EdgeStatus::NotReady => Some(EdgeFailure::Denied(DenyReason::Unsupported)),
        EdgeStatus::Mode => Some(EdgeFailure::Mode),
        EdgeStatus::Display => Some(EdgeFailure::Display),
        EdgeStatus::Requested(_) | EdgeStatus::Disarmed => None,
    }
}

struct Attempt {
    started: Instant,
    edge: DirectedEdge,
    status: EdgeStatus,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Edges {
    log: Diagnostics,
    current: Option<Attempt>,
    epoch: Option<Instant>,
    history: VecDeque<EdgeAttempt>,
    // A shared Focus remains a follower lease after the entry MoveTo.
    following: Option<(u64, DirectedEdge)>,
    recent: VecDeque<RecentFailure>,
}

impl Edges {
    pub(super) fn new(log: Diagnostics) -> Self {
        Self {
            log,
            ..Self::default()
        }
    }

    fn record(&mut self, record: EdgeAttempt) {
        if self.history.len() == HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(record);
    }

    // Only one attempt can be live. Its record is always the newest.
    fn finish(&mut self, outcome: EdgeOutcome, now: Instant) -> Option<Attempt> {
        let a = self.current.take()?;
        self.log.record(Event::Edge {
            outcome,
            blocked: None,
        });
        if let Some(last) = self.history.back_mut() {
            last.outcome = outcome;
            last.elapsed_ms = millis(now.saturating_duration_since(a.started));
        }
        Some(a)
    }

    pub(super) fn requested(&self, req: u64) -> bool {
        self.current
            .as_ref()
            .is_some_and(|a| a.status == EdgeStatus::Requested(req))
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.current.as_ref().and_then(|a| match a.status {
            EdgeStatus::Requested(_) => None, // router owns the actual grant timeout
            _ => Some(a.deadline),
        })
    }

    fn notify(&mut self, edge: DirectedEdge, reason: EdgeFailure, now: Instant, ev: &EvTx) {
        self.recent
            .retain(|r| now.saturating_duration_since(r.last_failure) < HELD_WINDOW);
        let is_held = reason == EdgeFailure::Held;
        // Count completed dwell failures even when the notice is cooling down.
        let repeated = if let Some(r) = self.recent.iter_mut().find(|r| r.edge == edge) {
            r.last_failure = now;
            r.held = if is_held { r.held.saturating_add(1) } else { 0 };
            if now.saturating_duration_since(r.last_notice) < COOLDOWN {
                return;
            }
            r.last_notice = now;
            r.held >= 3
        } else {
            self.recent.push_back(RecentFailure {
                edge,
                last_notice: now,
                last_failure: now,
                held: u8::from(is_held),
            });
            false
        };
        ev.ctl(if repeated {
            CtlEvent::RepeatedHeld
        } else {
            CtlEvent::EdgeFailed(reason)
        });
    }

    pub(super) fn tick(&mut self, now: Instant, ev: &EvTx) {
        if self.deadline().is_some_and(|d| now >= d) {
            // This thread also carries live input, so a broken invariant
            // must drop the attempt instead of stopping the controller.
            let Some(reason) = self.current.as_ref().and_then(|a| block_reason(a.status)) else {
                self.cancel(now);
                return;
            };
            self.resolve(Some(reason), false, now, ev);
        }
    }

    fn interrupt_follow(&mut self, reason: EdgeFailure, now: Instant, ev: &EvTx) {
        if let Some((_, edge)) = self.following.take() {
            if let (Some(record), Some(start)) = (self.history.back_mut(), self.epoch) {
                record.outcome = EdgeOutcome::Failed { reason };
                self.log.record(Event::Edge {
                    outcome: record.outcome,
                    blocked: None,
                });
                record.elapsed_ms =
                    millis(now.saturating_duration_since(start)).saturating_sub(record.offset_ms);
            }
            self.notify(edge, reason, now, ev);
        }
    }

    pub(super) fn cause(
        &mut self,
        input: &RouterIn,
        now: Instant,
        ev: &EvTx,
    ) -> Option<EdgeFailure> {
        // Router::handle polls deadlines before consuming any input. A command
        // can therefore observe expiry before the timer wakes the controller.
        if self.pending() && self.current.as_ref().is_some_and(|a| now >= a.deadline) {
            return Some(EdgeFailure::Timeout);
        }
        match *input {
            RouterIn::LayoutApplied { .. } => Some(EdgeFailure::Layout),
            RouterIn::PeerOffline { peer } => {
                if self.following.as_ref().is_some_and(|(_, edge)| {
                    hexid::decode(&edge.destination().device).ok() == Some(peer)
                }) {
                    self.interrupt_follow(EdgeFailure::Offline, now, ev);
                }
                Some(EdgeFailure::Offline)
            }
            RouterIn::Lease { req, event, .. } => {
                if self.following.as_ref().is_some_and(|(id, _)| *id == req)
                    && !matches!(
                        event,
                        LeaseEvent::Granted | LeaseEvent::Ended(EndReason::Released)
                    )
                {
                    self.interrupt_follow(EdgeFailure::Interrupted, now, ev);
                }
                match event {
                    LeaseEvent::Denied(why) => Some(EdgeFailure::Denied(why)),
                    LeaseEvent::Expired => Some(EdgeFailure::Timeout),
                    LeaseEvent::Granted => Some(EdgeFailure::Display),
                    LeaseEvent::Ended(_) => Some(EdgeFailure::Interrupted),
                }
            }
            RouterIn::Captured(Captured::ForceLocal(_) | Captured::Stopped(_))
            | RouterIn::SharedOnly(_) => Some(EdgeFailure::Interrupted),
            _ => None, // voluntary retreat or explicit return
        }
    }
}

impl Ctl {
    pub(in crate::engine::control) fn edge_attempts(&self, now: Instant) -> Vec<EdgeAttempt> {
        let mut records: Vec<_> = self.edges.history.iter().copied().collect();
        if let (Some(a), Some(record)) = (&self.edges.current, records.last_mut()) {
            record.elapsed_ms = millis(now.saturating_duration_since(a.started));
        }
        records
    }

    // Consume the observation in the same batch as its lease request. A
    // stationary pointer must still wake the controller at the dwell deadline.
    pub(super) fn observe_edge(&mut self, injected: bool, now: Instant) {
        if self.edges.deadline().is_some()
            && (!self.router.is_local()
                || self
                    .edges
                    .current
                    .as_ref()
                    .is_some_and(|a| !self.router.still_on(&a.edge)))
        {
            self.edges.cancel(now);
        }
        let push = self.router.edge_push.take();
        if push.is_none() && !self.router.outside_push {
            return;
        }
        if let Some(a) = &self.edges.current {
            if self.edges.pending()
                || push
                    .as_ref()
                    .is_none_or(|(edge, status)| a.edge == *edge && a.status == *status)
            {
                return;
            }
            self.edges.cancel(now);
        }
        let peer = push
            .as_ref()
            .and_then(|(edge, _)| hexid::decode(&edge.destination().device).ok())
            .and_then(|id| self.peers.get(&id));
        let outcome = match push.as_ref().map(|(_, status)| status) {
            None => EdgeOutcome::Unmatched,
            Some(EdgeStatus::Disarmed) => EdgeOutcome::Disarmed,
            Some(EdgeStatus::Requested(_)) => EdgeOutcome::Requested,
            _ => EdgeOutcome::Blocked,
        };
        let (armed, tracked_held, physical_held, held_summary) = self.router.edge_context();
        let offset_ms = millis(now.saturating_duration_since(*self.edges.epoch.get_or_insert(now)));
        let origin = if injected {
            EdgeOrigin::Injected
        } else {
            EdgeOrigin::Physical
        };
        let diagnostic_only = matches!(outcome, EdgeOutcome::Unmatched | EdgeOutcome::Disarmed);
        if diagnostic_only
            && self.edges.history.back().is_some_and(|r| {
                r.outcome == outcome
                    && r.origin == origin
                    && offset_ms.saturating_sub(r.offset_ms) < 500
            })
        {
            return;
        }
        let blocked = push.as_ref().and_then(|(_, status)| block_reason(*status));
        self.edges
            .log
            .record(if blocked == Some(EdgeFailure::Held) {
                Event::HeldBlocked {
                    tracked: tracked_held,
                    physical: physical_held,
                    summary: held_summary,
                }
            } else {
                Event::Edge { outcome, blocked }
            });
        self.edges.record(EdgeAttempt {
            offset_ms,
            origin,
            mode: peer.map(|p| {
                if self.shared && p.shared {
                    EdgeMode::Shared
                } else {
                    EdgeMode::Classic
                }
            }),
            holder: match self.belief.holder() {
                None => HolderRole::None,
                Some(id) if id == self.self_id => HolderRole::Local,
                Some(_) => HolderRole::Remote,
            },
            state: if self.router.is_local() {
                EdgeState::Local
            } else {
                EdgeState::Switching
            },
            armed,
            segment_matched: push.is_some(),
            outward: true,
            tracked_held,
            physical_held,
            held_summary,
            generation: peer.map(|p| p.gen),
            outcome,
            elapsed_ms: 0,
        });
        if diagnostic_only {
            return;
        }
        if let Some((edge, status)) = push {
            let dwell = peer.map_or(Duration::from_millis(500), |p| p.timing.2);
            self.edges.current = Some(Attempt {
                started: now,
                edge,
                status,
                deadline: now + dwell,
            });
        }
    }
}

impl Edges {
    pub(super) fn resolve(
        &mut self,
        result: Option<EdgeFailure>,
        shared: bool,
        now: Instant,
        ev: &EvTx,
    ) {
        let outcome = result.map_or(EdgeOutcome::Entered, |reason| EdgeOutcome::Failed {
            reason,
        });
        let Some(a) = self.finish(outcome, now) else {
            return;
        };
        if let Some(reason) = result {
            self.notify(a.edge, reason, now, ev);
        } else {
            self.recent.retain(|r| r.edge != a.edge);
            for r in &mut self.recent {
                r.held = 0;
            }
            if let (true, EdgeStatus::Requested(req)) = (shared, a.status) {
                self.following = Some((req, a.edge));
            }
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|a| matches!(a.status, EdgeStatus::Requested(_)))
    }

    pub(super) fn cancel(&mut self, now: Instant) {
        self.finish(EdgeOutcome::Cancelled, now);
    }

    pub(super) fn leave(&mut self) {
        self.following = None;
    }
}
