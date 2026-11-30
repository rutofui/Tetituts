//! Exercise two authenticated endpoints without touching the desktop.
//!
//! Production protocol end to end: a mutually authenticated TLS control connection over
//! TCP loopback (`testkit::net::tcp_connection_pair`), turned into a `link::Mux` at each
//! end, carrying the lease frames and messages of `control_session::{ControllerLease,
//! TargetLease}`. Lease time is injected from a `ManualClock`, so expiry is deterministic;
//! the 5 s receive timeout is only a loose synchronisation bound, never a sleep.
#![cfg(feature = "net")]

use std::sync::mpsc::Receiver;
use std::time::Duration;
use tetituts::control_session::{
    ControllerLease, ExpireCause, Frame, LeaseEvent, Out, Outbound, SessionId, TargetLease,
};
use tetituts::lease::{Control, Input};
use tetituts::link::{Inbound, Mux, MuxConfig, MuxHandle};
use tetituts::proto::{EndReason, LeasePurpose, Message, RouteClass, LEASE_FAST_DEFAULT};
use tetituts::testkit::net::tcp_connection_pair;
use tetituts::testkit::ManualClock;

const TIMEOUT: Duration = Duration::from_secs(5);
const LIFETIME: Duration = LEASE_FAST_DEFAULT.0;
const HEARTBEAT: Duration = LEASE_FAST_DEFAULT.1;
const MODIFIER: Control = Control::Key(0xe0);
const CONN: u64 = 1;

/// One end of the control connection.
struct End {
    mux: MuxHandle,
    rx: Receiver<Inbound>,
}

impl End {
    fn new(conn: tetituts::transport::Connection) -> Self {
        let conn = conn.into_nonblocking().unwrap();
        let (mux, rx) = Mux::spawn(conn, MuxConfig::for_route(RouteClass::Fast)).unwrap();
        End { mux, rx }
    }

    fn send(&self, out: &Out) {
        for item in &out.send {
            match item {
                Outbound::Frame(frame) => self.mux.send_frame(*frame).unwrap(),
                Outbound::Msg(msg) => self.mux.send_msg(msg.clone()).unwrap(),
            }
        }
    }

    fn frame(&self) -> Frame {
        match self.rx.recv_timeout(TIMEOUT).unwrap() {
            Inbound::Frame(frame) => frame,
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    fn msg(&self) -> Message {
        match self.rx.recv_timeout(TIMEOUT).unwrap() {
            Inbound::Msg(msg) => msg,
            other => panic!("expected a message, got {other:?}"),
        }
    }
}

/// An established lease: the target approved locally, the controller answered the first
/// challenge, and the target has issued the next one.
struct Pair {
    clock: ManualClock,
    controller: End,
    target: End,
    ctl: ControllerLease,
    tgt: TargetLease,
    id: SessionId,
    delivered: Vec<Input>,
}

impl Pair {
    fn established() -> Self {
        let (client, server) = tcp_connection_pair().unwrap();
        let (controller, target) = (End::new(client), End::new(server));
        let clock = ManualClock::new();
        let mut ctl = ControllerLease::new(LEASE_FAST_DEFAULT).unwrap();
        let mut tgt = TargetLease::new(LEASE_FAST_DEFAULT).unwrap();

        controller.send(&ctl.request(clock.now(), LeasePurpose::Focus));
        assert_eq!(
            target.msg(),
            Message::LeaseRequest {
                purpose: LeasePurpose::Focus
            }
        );
        // The target's local approval is the fixture's decision to call `request`.
        let granted = tgt.request(CONN, clock.now());
        let [LeaseEvent::Granted { id }] = granted.events[..] else {
            panic!("expected Granted, got {:?}", granted.events);
        };
        target.send(&granted);

        let first = ctl.on_frame(controller.frame(), clock.now());
        assert_eq!(first.events, [LeaseEvent::Granted { id }]);
        let _ = ctl.on_frame(controller.frame(), clock.now()); // Challenge
        controller.send(&ctl.tick(clock.now())); // first Response is immediate

        let mut pair = Pair {
            clock,
            controller,
            target,
            ctl,
            tgt,
            id,
            delivered: Vec::new(),
        };
        let renewed = pair.target_receives();
        assert!(renewed.events.is_empty());
        pair.target.send(&renewed); // next Challenge
        let _ = pair.ctl.on_frame(pair.controller.frame(), pair.clock.now());
        assert!(pair.ctl.is_active());
        pair
    }

    /// The target consumes the next inbound frame at the manual clock's time.
    fn target_receives(&mut self) -> Out {
        let frame = self.target.frame();
        let Self {
            tgt,
            clock,
            delivered,
            ..
        } = self;
        tgt.on_frame(frame, clock.now(), |input| {
            delivered.push(input);
            Ok(())
        })
    }

    fn target_ticks(&mut self) -> Out {
        let Self {
            tgt,
            clock,
            delivered,
            ..
        } = self;
        tgt.tick(clock.now(), |input| {
            delivered.push(input);
            Ok(())
        })
    }
}

#[test]
fn input_is_applied_while_the_lease_lives() {
    let mut pair = Pair::established();
    pair.controller
        .mux
        .send_input(pair.id, Input::Down(MODIFIER))
        .unwrap();
    let out = pair.target_receives();
    assert!(out.is_empty());
    assert_eq!(pair.delivered, [Input::Down(MODIFIER)]);
    assert!(pair.tgt.active_id().is_some());
}

#[test]
fn target_expiry_releases_held_keys_and_refuses_later_input() {
    let mut pair = Pair::established();
    pair.controller
        .mux
        .send_input(pair.id, Input::Down(MODIFIER))
        .unwrap();
    let _ = pair.target_receives();
    assert_eq!(pair.delivered, [Input::Down(MODIFIER)]);

    // The controller stops answering: no further Response reaches the target.
    pair.clock.advance(LIFETIME);
    let expired = pair.target_ticks();
    assert_eq!(
        expired.events,
        [LeaseEvent::Ended {
            id: pair.id,
            why: EndReason::Expired
        }]
    );
    assert_eq!(pair.delivered, [Input::Down(MODIFIER), Input::Up(MODIFIER)]);
    pair.target.send(&expired);
    assert_eq!(
        pair.controller.msg(),
        Message::LeaseEnded {
            id: pair.id,
            why: EndReason::Expired
        }
    );

    // A press the controller had already queued arrives after expiry: refused.
    pair.controller
        .mux
        .send_input(pair.id, Input::Down(MODIFIER))
        .unwrap();
    let late = pair.target_receives();
    assert!(late.is_empty());
    assert_eq!(pair.delivered, [Input::Down(MODIFIER), Input::Up(MODIFIER)]);
    assert!(pair.tgt.active_id().is_none());
}

#[test]
fn late_input_alone_expires_the_lease_and_is_not_applied() {
    let mut pair = Pair::established();
    pair.controller
        .mux
        .send_input(pair.id, Input::Down(MODIFIER))
        .unwrap();
    let _ = pair.target_receives();

    // No tick at the target: the late frame itself finds the lease expired.
    pair.clock.advance(LIFETIME);
    pair.controller
        .mux
        .send_input(pair.id, Input::Down(Control::Key(0x04)))
        .unwrap();
    let out = pair.target_receives();
    assert_eq!(
        out.events,
        [LeaseEvent::Ended {
            id: pair.id,
            why: EndReason::Expired
        }]
    );
    assert_eq!(pair.delivered, [Input::Down(MODIFIER), Input::Up(MODIFIER)]);
}

#[test]
fn controller_returns_local_when_the_target_stops_answering() {
    let mut pair = Pair::established();
    // The controller sends its next Response; the target never processes it, so no
    // further Challenge comes back although the connection stays open.
    pair.clock.advance(HEARTBEAT);
    let response = pair.ctl.tick(pair.clock.now());
    assert!(response
        .frames()
        .any(|f| matches!(f, Frame::Response { .. })));
    pair.controller.send(&response);
    assert!(matches!(pair.target.frame(), Frame::Response { .. }));

    pair.clock.advance(LIFETIME);
    let out = pair.ctl.tick(pair.clock.now());
    assert_eq!(out.events, [LeaseEvent::Expired(ExpireCause::Challenge)]);
    assert!(!pair.ctl.is_active());
    pair.controller.send(&out);
    // The connection is still usable: the best-effort End reaches the target.
    assert_eq!(pair.target.frame(), Frame::End { id: pair.id });
}
