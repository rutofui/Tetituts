//! One serialized receiver per process lifetime. The caller authenticates and
//! authorizes the connection, assigns each connection a fresh local handle,
//! and supplies trusted, nondecreasing local monotonic times. Never accept the
//! connection handle or clock from the wire. Across restart, discard old
//! connections, frames and timers.
//!
//! Poll expiry at the deadline even without traffic. Apply returned effects
//! immediately on the same serialized path before handling the next action.
//! Down means an initial press; a repeated down or unowned up has no effect.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub connection: u64,
    pub lease: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Control {
    /// Physical key, HID usage page 0x07.
    Key(u16),
    /// 1 left, 2 right, 3 middle, 4 and 5 side buttons. Wheel motion uses `Scroll`.
    Button(u16),
}

/// on the wire each variant's payload kind byte is `proto::InputKind` (0-6),
/// a different number space from the frame tag `proto::FrameTag` (1-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Down(Control),
    Up(Control),
    /// Relative motion in the controller's logical pixels.
    Motion {
        dx: i32,
        dy: i32,
    },
    /// Wheel movement in 1/120 notch units. Positive horizontal is left and
    /// positive vertical is up.
    Scroll {
        dx: i32,
        dy: i32,
    },
    /// Absolute position on a target monitor, `x` and `y` normalized to
    /// `0..=65535` across that monitor (see `layout::denormalize`).
    /// `monitor` indexes the target's most recently sent `MonitorInfo` list.
    /// The value `0xFFFF` exists on the wire only for Broadcast; the target
    /// engine always replaces it before `InputSink::dispatch`.
    /// Like `Motion`, it does not affect held controls.
    MoveTo {
        monitor: u16,
        x: u16,
        y: u16,
    },
}

struct Active {
    session: Session,
    deadline: Instant,
    challenge: Option<([u8; 16], Instant)>,
    dispatch_blocked: bool,
    sequence: Option<u64>,
    held: BTreeSet<Control>,
}

pub struct Receiver {
    lifetime: Duration,
    last_lease: u64,
    active: Option<Active>,
}

impl Receiver {
    pub fn new(lifetime: Duration) -> Option<Self> {
        (!lifetime.is_zero()).then_some(Self {
            lifetime,
            last_lease: 0,
            active: None,
        })
    }

    /// Explicit local grant. Replacing a lease requires invalidating it and
    /// applying its releases first. Exhaustion fails closed.
    pub fn grant(&mut self, connection: u64, now: Instant) -> Option<Session> {
        if self.active.is_some() {
            return None;
        }
        let deadline = now.checked_add(self.lifetime)?;
        let lease = self.last_lease.checked_add(1)?;
        let session = Session { connection, lease };
        self.last_lease = lease;
        self.active = Some(Active {
            session,
            deadline,
            challenge: None,
            dispatch_blocked: false,
            sequence: None,
            held: BTreeSet::new(),
        });
        Some(session)
    }

    fn live(&mut self, session: Session, now: Instant) -> Option<&mut Active> {
        self.active.as_mut().filter(|active| {
            !active.dispatch_blocked && active.session == session && now < active.deadline
        })
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.active.as_ref().map(|active| active.deadline)
    }

    /// The transport supplies a fresh unpredictable nonce from its CSPRNG
    /// for every challenge, then sends it only if this call succeeds.
    pub fn challenge(&mut self, session: Session, nonce: [u8; 16], now: Instant) -> bool {
        let Some(deadline) = now.checked_add(self.lifetime) else {
            return false;
        };
        let Some(active) = self.live(session, now) else {
            return false;
        };
        active.challenge = Some((nonce, deadline));
        true
    }

    pub fn renew(&mut self, session: Session, response: [u8; 16], now: Instant) -> bool {
        let Some(active) = self.live(session, now) else {
            return false;
        };
        let Some((nonce, deadline)) = active.challenge else {
            return false;
        };
        if nonce != response || now >= deadline {
            return false;
        }
        active.challenge = None;
        active.deadline = deadline;
        true
    }

    /// Compare before dispatch. Sequence numbers may skip, but cannot wrap.
    /// Returns Ok(true) only after synchronous application succeeds. A failed
    /// or uncertain application blocks the lease immediately. On error, cancel
    /// the session and retain the returned controls until all synthetic ups
    /// succeed. Finish cleanup before granting control again.
    pub fn input<E>(
        &mut self,
        session: Session,
        seq: u64,
        event: Input,
        now: Instant,
        dispatch: impl FnOnce(Input) -> Result<(), E>,
    ) -> Result<bool, E> {
        let Some(active) = self.live(session, now) else {
            return Ok(false);
        };
        if active.sequence.is_some_and(|previous| seq <= previous) {
            return Ok(false);
        }
        active.sequence = Some(seq);
        match event {
            Input::Down(control) if !active.held.insert(control) => return Ok(false),
            Input::Up(control) if !active.held.contains(&control) => return Ok(false),
            _ => {}
        }
        active.dispatch_blocked = true;
        dispatch(event)?;
        if let Input::Up(control) = event {
            active.held.remove(&control);
        }
        active.dispatch_blocked = false;
        Ok(true)
    }

    /// Local takeover, revocation or cancellation. For asynchronous
    /// connection-specific notifications, use cancel with the original session.
    #[must_use]
    pub fn invalidate(&mut self) -> BTreeSet<Control> {
        self.active
            .take()
            .map(|active| active.held)
            .unwrap_or_default()
    }

    #[must_use]
    pub fn cancel(&mut self, session: Session) -> BTreeSet<Control> {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.session == session)
        {
            self.invalidate()
        } else {
            BTreeSet::new()
        }
    }

    #[must_use]
    pub fn expire(&mut self, now: Instant) -> BTreeSet<Control> {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.invalidate()
        } else {
            BTreeSet::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TTL: Duration = Duration::from_millis(500);
    const KEY: Control = Control::Key(1);
    const BUTTON: Control = Control::Button(1);

    fn deliver(
        r: &mut Receiver,
        session: Session,
        seq: u64,
        event: Input,
        now: Instant,
    ) -> Option<Input> {
        let mut delivered = None;
        let accepted = r
            .input(session, seq, event, now, |input| {
                delivered = Some(input);
                Ok::<(), ()>(())
            })
            .unwrap();
        assert_eq!(accepted, delivered.is_some());
        delivered
    }

    #[test]
    fn uncertain_press_or_release_blocks_dispatch_and_retains_cleanup() {
        for event in [Input::Down(KEY), Input::Up(KEY)] {
            let t = Instant::now();
            let mut r = Receiver::new(TTL).unwrap();
            let s = r.grant(1, t).unwrap();
            if event == Input::Up(KEY) {
                assert!(deliver(&mut r, s, 0, Input::Down(KEY), t).is_some());
            }
            assert_eq!(
                r.input(s, 1, event, t, |_| Err("uncertain")),
                Err("uncertain")
            );
            assert!(deliver(&mut r, s, 2, Input::Down(BUTTON), t).is_none());
            assert!(!r.challenge(s, [1; 16], t));
            assert!(r.grant(2, t).is_none());
            assert_eq!(r.cancel(s), BTreeSet::from([KEY]));
            assert!(r.grant(2, t).is_some());
        }
    }

    #[test]
    fn expiry_is_exclusive_and_releases_only_owned_controls_once() {
        let t = Instant::now();
        let mut r = Receiver::new(TTL).unwrap();
        let s = r.grant(1, t).unwrap();
        for (seq, event, applied) in [
            (0, Input::Down(KEY), true),
            (0, Input::Up(KEY), false),
            (1, Input::Down(KEY), false),
            (4, Input::Down(BUTTON), true),
            (3, Input::Up(BUTTON), false),
            (5, Input::Up(KEY), true),
            (6, Input::Up(KEY), false),
        ] {
            assert_eq!(deliver(&mut r, s, seq, event, t), applied.then_some(event));
        }
        assert!(r.expire(t + TTL - Duration::from_nanos(1)).is_empty());
        assert_eq!(deliver(&mut r, s, 7, Input::Up(BUTTON), t + TTL), None);
        assert_eq!(r.expire(t + TTL), BTreeSet::from([BUTTON]));
        assert!(r.expire(t + TTL).is_empty());
    }

    #[test]
    fn only_latest_challenge_renews_once_from_issue_time() {
        let t = Instant::now();
        let mut r = Receiver::new(TTL).unwrap();
        let s = r.grant(1, t).unwrap();
        let issued = t + TTL / 2;
        assert!(r.challenge(s, [1; 16], t));
        assert!(r.challenge(s, [2; 16], issued));
        let reply = t + TTL - Duration::from_nanos(1);
        assert!(!r.renew(s, [1; 16], reply));
        assert!(r.renew(s, [2; 16], reply));
        assert!(!r.renew(s, [2; 16], reply));
        assert_eq!(r.deadline(), Some(issued + TTL));
        assert!(r.challenge(s, [3; 16], reply));
        assert!(!r.renew(s, [3; 16], issued + TTL));
    }

    #[test]
    fn takeover_and_replacement_reject_stale_frames_and_disconnects() {
        let t = Instant::now();
        let mut r = Receiver::new(TTL).unwrap();
        let old = r.grant(5, t).unwrap();
        assert!(r.challenge(old, [1; 16], t));
        assert!(deliver(&mut r, old, 0, Input::Down(KEY), t).is_some());
        assert_eq!(r.invalidate(), BTreeSet::from([KEY]));
        assert!(deliver(&mut r, old, 1, Input::Down(KEY), t).is_none());
        let new = r.grant(5, t).unwrap();
        assert_ne!(old, new);
        for stale in [
            old,
            Session {
                connection: 7,
                ..new
            },
        ] {
            assert!(deliver(&mut r, stale, 1, Input::Down(KEY), t).is_none());
            assert!(!r.renew(stale, [1; 16], t));
            assert!(r.cancel(stale).is_empty());
        }
        assert!(deliver(&mut r, new, u64::MAX, Input::Down(BUTTON), t).is_some());
        assert!(deliver(&mut r, new, 0, Input::Up(BUTTON), t).is_none());
        assert_eq!(r.cancel(new), BTreeSet::from([BUTTON]));
    }

    #[test]
    fn move_to_is_delivered_like_motion_without_touching_held_controls() {
        let t = Instant::now();
        let mut r = Receiver::new(TTL).unwrap();
        let s = r.grant(1, t).unwrap();
        let target = Input::MoveTo {
            monitor: 1,
            x: 65535,
            y: 0,
        };
        assert_eq!(
            deliver(&mut r, s, 0, Input::Down(KEY), t),
            Some(Input::Down(KEY))
        );
        assert_eq!(deliver(&mut r, s, 1, target, t), Some(target));
        assert_eq!(deliver(&mut r, s, 1, target, t), None);
        assert_eq!(r.input(s, 2, target, t, |_| Err("fail")), Err("fail"));
        assert_eq!(r.cancel(s), BTreeSet::from([KEY]));
    }

    #[test]
    fn lease_ids_do_not_roll_over() {
        let t = Instant::now();
        let mut r = Receiver::new(TTL).unwrap();
        r.last_lease = u64::MAX - 1;
        assert_eq!(r.grant(1, t).unwrap().lease, u64::MAX);
        assert!(r.invalidate().is_empty());
        assert!(r.grant(1, t).is_none());
    }
}
