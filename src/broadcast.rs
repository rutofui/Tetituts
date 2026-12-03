//! Bounded fanout for explicitly selected, individually approved control sessions.
//! Admission takes trusted local metadata after authentication and a live grant.
//! Assign connection handles in increasing order at the controller; the remote
//! lease number may restart on a fresh connection. Report loss or revocation
//! with the original session, and use the worker's cancellation signal to stop
//! sending and end the lease through the control-session layer.

use crate::lease::{Control, Input, Session};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Keyboard,
    Pointer,
    Both,
}

impl Mode {
    /// Whether this mode forwards `input` (keyboard, pointer, or both). The
    /// router uses it to track which controls were actually queued.
    pub fn includes(self, input: Input) -> bool {
        let kind = match input {
            Input::Down(Control::Key(_)) | Input::Up(Control::Key(_)) => Self::Keyboard,
            Input::Down(Control::Button(_))
            | Input::Up(Control::Button(_))
            | Input::Motion { .. }
            | Input::Scroll { .. }
            | Input::MoveTo { .. } => Self::Pointer,
        };
        self == Self::Both || self == kind
    }
}

type Peer = [u8; 32];

/// Maximum number of distinct targets admitted by one broadcast group.
pub const MAX_TARGETS: usize = 32;
/// Maximum number of events buffered for one target.
pub const MAX_QUEUE_CAPACITY: usize = 256;

pub struct Broadcast {
    mode: Mode,
    capacity: NonZeroUsize,
    latest: BTreeMap<Peer, (u64, u64)>,
    members: BTreeMap<Peer, Member>,
}

struct Member {
    session: Session,
    input: SyncSender<Input>,
    cancelled: Arc<AtomicBool>,
    /// Set by [`Broadcast::finish`]: dropping the member closes its queue
    /// without cancelling it, so the worker drains what is buffered.
    graceful: bool,
}

impl Drop for Member {
    fn drop(&mut self) {
        if !self.graceful {
            self.cancelled.store(true, Ordering::Release);
        }
    }
}

/// Worker-side queue for one session. A cancelled queue yields no buffered
/// events. A worker must also check cancellation before dispatching input it
/// already dequeued, and interrupt pending I/O when ending the session.
pub struct TargetInput {
    input: Receiver<Input>,
    cancelled: Arc<AtomicBool>,
}

impl std::fmt::Debug for TargetInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TargetInput")
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl TargetInput {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Observe session cancellation independently of the input queue.
    pub fn cancellation(&self) -> impl Fn() -> bool + Clone + Send + Sync + 'static {
        let cancelled = Arc::clone(&self.cancelled);
        move || cancelled.load(Ordering::Acquire)
    }

    pub fn try_recv(&self) -> Result<Input, TryRecvError> {
        if self.is_cancelled() {
            return Err(TryRecvError::Disconnected);
        }
        let input = self.input.try_recv();
        if self.is_cancelled() {
            return Err(TryRecvError::Disconnected);
        }
        input
    }
}

impl Drop for TargetInput {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Broadcast {
    pub fn new(mode: Mode, capacity: NonZeroUsize) -> Option<Self> {
        (capacity.get() <= MAX_QUEUE_CAPACITY).then_some(Self {
            mode,
            capacity,
            latest: BTreeMap::new(),
            members: BTreeMap::new(),
        })
    }

    /// Select a target with its current grant and separate Broadcast approval.
    /// Replacing or reselecting a member requires a fresh session. The group
    /// remembers the last grant for each admitted peer, up to `MAX_TARGETS`.
    pub fn select(
        &mut self,
        peer: Peer,
        session: Session,
        broadcast_approved: bool,
    ) -> Option<TargetInput> {
        let generation = (session.connection, session.lease);
        if !broadcast_approved
            || session.lease == 0
            || match self.latest.get(&peer) {
                Some(last) => *last >= generation,
                None => self.latest.len() >= MAX_TARGETS,
            }
        {
            return None;
        }

        let (sender, input) = mpsc::sync_channel(self.capacity.get());
        let cancelled = Arc::new(AtomicBool::new(false));
        self.latest.insert(peer, generation);
        self.members.insert(
            peer,
            Member {
                session,
                input: sender,
                cancelled: Arc::clone(&cancelled),
                graceful: false,
            },
        );
        Some(TargetInput { input, cancelled })
    }

    /// Queue an event for the selected targets and return any detached peers.
    /// Overflow ends only the affected session, including its queued input.
    pub fn dispatch(&mut self, input: Input) -> Vec<Peer> {
        self.dispatch_mapped(|_| input)
    }

    /// Queue a per-peer mapped event (e.g. swapped Ctrl/Cmd) for active targets.
    pub fn dispatch_mapped(&mut self, mut map: impl FnMut(&Peer) -> Input) -> Vec<Peer> {
        self.dispatch_selected(|peer| Some(map(peer)))
    }

    pub(crate) fn dispatch_selected(
        &mut self,
        mut map: impl FnMut(&Peer) -> Option<Input>,
    ) -> Vec<Peer> {
        let mut detached = Vec::new();
        let mode = self.mode;
        self.members.retain(|peer, member| {
            let mapped = map(peer);
            let active = !member.cancelled.load(Ordering::Acquire)
                && mapped.is_none_or(|i| !mode.includes(i) || member.input.try_send(i).is_ok());
            if !active {
                detached.push(*peer);
            }
            active
        });
        detached
    }

    pub fn detach(&mut self, peer: Peer, session: Session) -> bool {
        if self
            .members
            .get(&peer)
            .is_some_and(|member| member.session == session)
        {
            self.members.remove(&peer);
            return true;
        }
        false
    }

    pub fn stop(&mut self) {
        self.members.clear();
    }

    /// Current input mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Change which inputs later `dispatch` calls forward. Members and their
    /// queues are untouched.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Whether `peer` is currently an admitted member.
    pub fn contains(&self, peer: &Peer) -> bool {
        self.members.contains_key(peer)
    }

    /// Orderly end of the group: no member accepts more input, but queues are
    /// not cancelled. Each worker drains the events already buffered (for
    /// example the final key releases) and then sees `Disconnected`.
    /// Use [`Broadcast::stop`] instead when buffered input must be discarded.
    pub fn finish(&mut self) {
        for member in self.members.values_mut() {
            member.graceful = true;
        }
        self.members.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: Peer = [1; 32];
    const SECOND: Peer = [2; 32];
    const KEY: Input = Input::Down(Control::Key(4));
    const MOVE: Input = Input::Motion { dx: 4, dy: -3 };

    fn session(connection: u64) -> Session {
        Session {
            connection,
            lease: 1,
        }
    }

    #[test]
    fn selected_targets_get_only_the_chosen_input() {
        let events = [
            KEY,
            Input::Up(Control::Key(4)),
            MOVE,
            Input::Scroll { dx: 0, dy: 1 },
            Input::MoveTo {
                monitor: 0xFFFF,
                x: 10,
                y: 20,
            },
            Input::Down(Control::Button(1)),
            Input::Up(Control::Button(1)),
        ];
        for (mode, expected) in [
            (Mode::Keyboard, &events[..2]),
            (Mode::Pointer, &events[2..]),
            (Mode::Both, &events[..]),
        ] {
            let mut broadcast =
                Broadcast::new(mode, NonZeroUsize::new(events.len()).unwrap()).unwrap();
            let first = broadcast.select(FIRST, session(1), true).unwrap();
            assert!(broadcast.select(SECOND, session(2), false).is_none());
            for event in events {
                assert!(broadcast.dispatch(event).is_empty());
            }
            assert_eq!(
                std::iter::from_fn(|| first.try_recv().ok()).collect::<Vec<_>>(),
                expected,
            );
            let second = broadcast.select(SECOND, session(2), true).unwrap();
            assert_eq!(second.try_recv(), Err(TryRecvError::Empty));
        }
    }

    #[test]
    fn slow_and_disconnected_targets_detach_without_delaying_a_healthy_target() {
        let mut broadcast = Broadcast::new(Mode::Both, NonZeroUsize::MIN).unwrap();
        let slow = broadcast.select(FIRST, session(1), true).unwrap();
        let healthy = broadcast.select(SECOND, session(2), true).unwrap();
        assert!(broadcast.dispatch(KEY).is_empty());
        assert_eq!(healthy.try_recv(), Ok(KEY));
        assert_eq!(broadcast.dispatch(MOVE), [FIRST]);
        assert_eq!(healthy.try_recv(), Ok(MOVE));
        assert!(slow.is_cancelled());
        assert_eq!(slow.try_recv(), Err(TryRecvError::Disconnected));

        drop(healthy);
        assert_eq!(broadcast.dispatch(KEY), [SECOND]);
        assert!(broadcast.dispatch(KEY).is_empty());
    }

    #[test]
    fn takeover_and_local_stop_discard_queued_input_and_require_fresh_selection() {
        let mut broadcast = Broadcast::new(Mode::Both, NonZeroUsize::MIN).unwrap();
        let old = broadcast.select(FIRST, session(1), true).unwrap();
        assert!(broadcast.dispatch(KEY).is_empty());
        assert!(broadcast.detach(FIRST, session(1)));
        assert_eq!(old.try_recv(), Err(TryRecvError::Disconnected));
        assert!(broadcast.select(FIRST, session(1), true).is_none());
        assert!(broadcast.dispatch(MOVE).is_empty());

        let fresh = broadcast.select(FIRST, session(2), true).unwrap();
        let second = broadcast.select(SECOND, session(3), true).unwrap();
        let watching = fresh.cancellation();
        assert!(!watching());
        assert!(!broadcast.detach(FIRST, session(1)));
        assert_eq!(fresh.try_recv(), Err(TryRecvError::Empty));
        assert!(broadcast.dispatch(KEY).is_empty());
        broadcast.stop();
        assert!(watching());
        assert_eq!(fresh.try_recv(), Err(TryRecvError::Disconnected));
        assert_eq!(second.try_recv(), Err(TryRecvError::Disconnected));
        assert!(broadcast.select(FIRST, session(1), true).is_none());
        assert!(broadcast.select(FIRST, session(2), true).is_none());
    }

    #[test]
    fn approval_and_capacity_bound_retained_generations() {
        let mut broadcast = Broadcast::new(Mode::Both, NonZeroUsize::MIN).unwrap();
        assert!(broadcast.select([255; 32], session(1), false).is_none());
        for index in 0..MAX_TARGETS {
            let peer = [index as u8; 32];
            let receiver = broadcast.select(peer, session(1), true).unwrap();
            assert!(broadcast.detach(peer, session(1)));
            assert!(receiver.is_cancelled());
        }
        assert!(broadcast.select([255; 32], session(1), true).is_none());
        assert!(broadcast.select([0; 32], session(1), true).is_none());
        assert!(broadcast.select([0; 32], session(2), true).is_some());
    }

    #[test]
    fn queue_capacity_has_a_small_upper_bound() {
        assert!(NonZeroUsize::new(0).is_none());
        let capacity = NonZeroUsize::new(MAX_QUEUE_CAPACITY).unwrap();
        let mut broadcast = Broadcast::new(Mode::Keyboard, capacity).unwrap();
        let receiver = broadcast.select(FIRST, session(1), true).unwrap();
        for _ in 0..capacity.get() {
            assert!(broadcast.dispatch(KEY).is_empty());
        }
        assert_eq!(broadcast.dispatch(KEY), [FIRST]);
        assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
        let too_large = NonZeroUsize::new(MAX_QUEUE_CAPACITY + 1).unwrap();
        assert!(Broadcast::new(Mode::Keyboard, too_large).is_none());
    }

    #[test]
    fn repeated_reselection_on_one_connection_needs_rising_leases_only() {
        let mut broadcast = Broadcast::new(Mode::Both, NonZeroUsize::MIN).unwrap();
        let mut lease = 0;
        for round in 0..8 {
            lease += 1;
            let queue = broadcast
                .select(
                    FIRST,
                    Session {
                        connection: 7,
                        lease,
                    },
                    true,
                )
                .unwrap_or_else(|| panic!("round {round} must be admitted"));
            assert!(broadcast.contains(&FIRST));
            assert!(broadcast.detach(
                FIRST,
                Session {
                    connection: 7,
                    lease
                }
            ));
            assert_eq!(queue.try_recv(), Err(TryRecvError::Disconnected));
            // Reusing the same or an older grant is refused.
            assert!(broadcast
                .select(
                    FIRST,
                    Session {
                        connection: 7,
                        lease
                    },
                    true
                )
                .is_none());
            assert!(broadcast
                .select(
                    FIRST,
                    Session {
                        connection: 7,
                        lease: lease - 1
                    },
                    true
                )
                .is_none());
        }
    }

    #[test]
    fn finish_lets_the_worker_drain_while_stop_discards() {
        let mut broadcast = Broadcast::new(Mode::Both, NonZeroUsize::new(4).unwrap()).unwrap();
        let queue = broadcast.select(FIRST, session(1), true).unwrap();
        assert!(broadcast.dispatch(KEY).is_empty());
        broadcast.set_mode(Mode::Pointer);
        assert_eq!(broadcast.mode(), Mode::Pointer);
        assert!(broadcast.dispatch(MOVE).is_empty());
        broadcast.finish();
        assert!(!queue.is_cancelled());
        assert_eq!(queue.try_recv(), Ok(KEY));
        assert_eq!(queue.try_recv(), Ok(MOVE));
        assert_eq!(queue.try_recv(), Err(TryRecvError::Disconnected));
        assert!(!broadcast.contains(&FIRST));
    }

    #[test]
    fn debug_for_target_input_does_not_need_the_queue_contents() {
        let mut broadcast = Broadcast::new(Mode::Both, NonZeroUsize::MIN).unwrap();
        let queue = broadcast.select(FIRST, session(1), true).unwrap();
        assert!(format!("{queue:?}").contains("TargetInput"));
    }
}
