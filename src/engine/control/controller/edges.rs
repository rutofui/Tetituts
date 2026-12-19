//! One explicit edge handoff at a time. Background Follow attempts never
//! create an attempt, even when they use the same peer or connection.
use super::*;
use crate::layout::DirectedEdge;
use crate::layout_doc::hexid;
use crate::router::{EdgeStatus, LeaseEvent};

const COOLDOWN: Duration = Duration::from_secs(4);

struct Attempt {
    edge: DirectedEdge,
    status: EdgeStatus,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Edges {
    current: Option<Attempt>,
    // A shared Focus remains a follower lease after the entry MoveTo.
    following: Option<(u64, DirectedEdge)>,
    recent: VecDeque<(DirectedEdge, Instant)>,
}

impl Edges {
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
            .retain(|(_, at)| now.saturating_duration_since(*at) < COOLDOWN);
        if self.recent.iter().any(|(old, _)| *old == edge) {
            return;
        }
        self.recent.push_back((edge, now));
        ev.ctl(CtlEvent::EdgeFailed(reason));
    }

    pub(super) fn tick(&mut self, now: Instant, ev: &EvTx) {
        if self.deadline().is_some_and(|d| now >= d) {
            let a = self.current.take().unwrap();
            let reason = match a.status {
                EdgeStatus::Held => EdgeFailure::Held,
                EdgeStatus::Offline => EdgeFailure::Offline,
                EdgeStatus::Mode => EdgeFailure::Mode,
                EdgeStatus::Display => EdgeFailure::Display,
                EdgeStatus::Requested(_) => unreachable!(),
            };
            self.notify(a.edge, reason, now, ev);
        }
    }

    pub(super) fn cause(
        &mut self,
        input: &RouterIn,
        now: Instant,
        ev: &EvTx,
    ) -> Option<EdgeFailure> {
        match *input {
            RouterIn::LayoutApplied { .. } => Some(EdgeFailure::Layout),
            RouterIn::PeerOffline { .. } => Some(EdgeFailure::Offline),
            RouterIn::Lease { req, event, .. } => {
                if self.following.as_ref().is_some_and(|(id, _)| *id == req)
                    && !matches!(
                        event,
                        LeaseEvent::Granted | LeaseEvent::Ended(EndReason::Released)
                    )
                {
                    let (_, edge) = self.following.take().unwrap();
                    self.notify(edge, EdgeFailure::Interrupted, now, ev);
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

    // Consume the observation in the same batch as its lease request. A
    // stationary pointer must still wake the controller at the dwell deadline.
    pub(super) fn observe(
        &mut self,
        router: &mut Router,
        peers: &BTreeMap<DeviceId, PeerCtl>,
        now: Instant,
    ) {
        if self.deadline().is_some()
            && (!router.is_local()
                || self
                    .current
                    .as_ref()
                    .is_some_and(|a| !router.still_on(&a.edge)))
        {
            self.current = None;
        }
        let Some((edge, status)) = router.edge_push.take() else {
            return;
        };
        if self
            .current
            .as_ref()
            .is_some_and(|a| a.edge == edge && a.status == status)
        {
            return;
        }
        let dwell = hexid::decode(&edge.destination().device)
            .ok()
            .and_then(|id| peers.get(&id))
            .map_or(Duration::from_millis(500), |p| p.timing.2);
        self.current = Some(Attempt {
            edge,
            status,
            deadline: now + dwell,
        });
    }

    pub(super) fn resolve(
        &mut self,
        result: Option<EdgeFailure>,
        shared: bool,
        now: Instant,
        ev: &EvTx,
    ) {
        let Some(a) = self.current.take() else { return };
        if let Some(reason) = result {
            self.notify(a.edge, reason, now, ev);
        } else {
            self.recent.retain(|(old, _)| *old != a.edge);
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

    pub(super) fn cancel(&mut self) {
        self.current = None;
    }

    pub(super) fn leave(&mut self) {
        self.following = None;
    }
}
