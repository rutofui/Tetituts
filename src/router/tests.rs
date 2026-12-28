use super::*;
use crate::layout::{Availability, Monitor};

// ------------------------------------------------------------ fixtures

const A: DeviceId = [1; 32];
const B: DeviceId = [2; 32];
const C: DeviceId = [3; 32];
const GRANT: Duration = Duration::from_millis(500);
const LIFETIME: Duration = Duration::from_millis(750);

fn params(connection: u64) -> PeerParams {
    PeerParams {
        connection,
        input_ready: true,
        pointer_absolute: true,
        grant_timeout: GRANT,
        lease_lifetime: LIFETIME,
        swap_ctrl_cmd: false,
        broadcast_approved: true,
        shared: false,
    }
}

fn mon(dev: DeviceId, id: &str, x: i64, y: i64, w: i64, h: i64) -> Monitor {
    Monitor {
        id: MonitorId {
            device: hexid::encode(&dev),
            monitor: id.to_string(),
        },
        rect: Some(Rect {
            x,
            y,
            width: w,
            height: h,
        }),
        availability: Availability::Online,
    }
}

fn info(id: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
    MonitorInfo {
        id: id.to_string(),
        x,
        y,
        w,
        h,
        scale_milli: 1000,
        primary,
    }
}

/// A (OS x=100,y=50, tata letak 0..1920) | B (1920..3840) | C (3840..5120, tinggi 720).
fn three_in_a_row() -> RouterIn {
    let geometry = Geometry::new(vec![
        mon(A, "a0", 0, 0, 1920, 1080),
        mon(B, "b0", 1920, 0, 1920, 1080),
        mon(C, "c0", 3840, 0, 1280, 720),
    ])
    .unwrap();
    let mut peers = BTreeMap::new();
    peers.insert(B, vec![info("b0", 0, 0, 1920, 1080, true)]);
    peers.insert(C, vec![info("c0", 0, 0, 1280, 720, true)]);
    RouterIn::LayoutApplied {
        geometry,
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: peers,
    }
}

struct Rig {
    r: Router,
    now: Instant,
    held: ManualHeld,
}

impl Rig {
    fn with(caps: SourceCaps, layout: RouterIn) -> Rig {
        let mut rig = Rig {
            r: Router::new(A, caps),
            now: Instant::now(),
            held: ManualHeld::new(),
        };
        rig.r.set_edge_hold(EdgeHold::NONE);
        rig.send(RouterIn::PeerOnline {
            peer: B,
            params: params(1),
        });
        rig.send(RouterIn::PeerOnline {
            peer: C,
            params: params(2),
        });
        rig.send(layout);
        rig
    }

    fn observe() -> Rig {
        Rig::with(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            three_in_a_row(),
        )
    }

    fn barriers() -> Rig {
        Rig::with(
            SourceCaps {
                pointer_observe: false,
                barriers: true,
            },
            three_in_a_row(),
        )
    }

    fn send(&mut self, input: RouterIn) -> Vec<RouterOut> {
        self.r.handle(input, self.now, &self.held)
    }

    /// Every adapter reports the movement before the position it led to.
    fn pointer(&mut self, x: i32, y: i32) -> Vec<RouterOut> {
        let (dx, dy) = self.r.last_pos.map_or((0, 0), |p| (x - p.0, y - p.1));
        let mut out = Vec::new();
        if (dx, dy) != (0, 0) {
            out = self.input(Input::Motion { dx, dy });
        }
        out.extend(self.position(x, y));
        out
    }

    fn position(&mut self, x: i32, y: i32) -> Vec<RouterOut> {
        self.send(RouterIn::Captured(Captured::Pointer { x, y, at: self.now }))
    }

    fn input(&mut self, input: Input) -> Vec<RouterOut> {
        self.send(RouterIn::Captured(Captured::Input {
            input,
            at: self.now,
        }))
    }

    fn lease(&mut self, peer: DeviceId, req: u64, event: LeaseEvent) -> Vec<RouterOut> {
        self.send(RouterIn::Lease { peer, req, event })
    }

    /// Dorong kursor dari tepi kanan A (OS x = 100 + 1919) pada baris tata letak `row`.
    fn push_right(&mut self, row: i32) -> Vec<RouterOut> {
        self.pointer(100 + 1918, 50 + row);
        let mut out = self.pointer(100 + 1919, 50 + row);
        out.extend(self.input(Input::Motion { dx: 5, dy: 0 }));
        out
    }

    /// Dari Local ke Remote(B) di baris `row`; mengembalikan `req`.
    fn enter_b(&mut self, row: i32) -> u64 {
        let out = self.push_right(row);
        let req = requests(&out).first().copied().expect("RequestLease").1;
        self.lease(B, req, LeaseEvent::Granted);
        req
    }
}

type Requested = (DeviceId, u64, LeasePurpose);

fn requests(out: &[RouterOut]) -> Vec<Requested> {
    out.iter()
        .filter_map(|o| match o {
            RouterOut::RequestLease { peer, req, purpose } => Some((*peer, *req, *purpose)),
            _ => None,
        })
        .collect()
}

fn sends(out: &[RouterOut]) -> Vec<(DeviceId, Input)> {
    out.iter()
        .filter_map(|o| match o {
            RouterOut::Send { peer, input } | RouterOut::SendEntry { peer, input } => {
                Some((*peer, *input))
            }
            _ => None,
        })
        .collect()
}

fn ends(out: &[RouterOut]) -> Vec<(DeviceId, u64)> {
    out.iter()
        .filter_map(|o| match o {
            RouterOut::EndLease { peer, req } => Some((*peer, *req)),
            _ => None,
        })
        .collect()
}

fn captures(out: &[RouterOut]) -> Vec<CaptureMode> {
    out.iter()
        .filter_map(|o| match o {
            RouterOut::SetCapture(m) => Some(*m),
            _ => None,
        })
        .collect()
}

type ReleaseRec = (Option<u64>, Option<(i32, i32)>);

fn releases(out: &[RouterOut]) -> Vec<ReleaseRec> {
    out.iter()
        .filter_map(|o| match o {
            RouterOut::Release { activation, at } => Some((*activation, *at)),
            _ => None,
        })
        .collect()
}

fn focus_changes(out: &[RouterOut]) -> Vec<FocusView> {
    out.iter()
        .filter_map(|o| match o {
            RouterOut::FocusChanged(v) => Some(v.clone()),
            _ => None,
        })
        .collect()
}

const KEY_A: Control = Control::Key(4);

// ------------------------------------------------------------ cara (a)

#[test]
fn local_to_switching_to_remote() {
    let mut rig = Rig::observe();
    let out = rig.push_right(500);
    let req = requests(&out);
    assert_eq!(req.len(), 1);
    assert_eq!(req[0].0, B);
    assert_ne!(req[0].1, 0);
    assert_eq!(req[0].2, LeasePurpose::Focus);
    // Selama Switching capture tetap Observe, belum ada Send.
    assert!(captures(&out).is_empty());
    assert!(sends(&out).is_empty());
    assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
    assert_eq!(rig.r.focus(), FocusView::Local);
    assert_eq!(rig.r.next_deadline(), Some(rig.now + GRANT));

    let out = rig.lease(B, req[0].1, LeaseEvent::Granted);
    assert!(matches!(
        out.as_slice(),
        [
            RouterOut::SetCapture(CaptureMode::Suppress),
            RouterOut::WarpLocal { x: 2019, y: 550 },
            RouterOut::FocusChanged(FocusView::Peer(B)),
            RouterOut::SendEntry { .. },
        ]
    ));
    // Titik masuk: x=0 di B, baris 500 dinormalisasi.
    assert_eq!(
        sends(&out),
        [(
            B,
            Input::MoveTo {
                monitor: 0,
                x: 0,
                y: normalize(500, 1080)
            }
        )]
    );
    assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
    assert_eq!(rig.r.next_deadline(), None);
}

#[test]
fn duplicate_grants_do_not_capture_while_a_key_is_held() {
    let mut rig = Rig::observe();
    let req = requests(&rig.push_right(200))[0].1;
    rig.held.set_held(true);
    for _ in 0..2 {
        let out = rig.lease(B, req, LeaseEvent::Granted);
        assert!(captures(&out).is_empty());
        assert!(ends(&out).is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
    }
    rig.held.set_held(false);
    let out = rig.r.tick(rig.now, &rig.held);
    assert_eq!(captures(&out), [CaptureMode::Suppress]);
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
    assert!(rig.lease(B, req, LeaseEvent::Granted).is_empty());
}

#[test]
fn a_probe_that_clears_at_or_after_the_deadline_cannot_start_or_finish_focus() {
    for delay in [GRANT, GRANT + HELD_POLL] {
        for follow in [false, true] {
            for granted in [false, true] {
                let mut rig = shared_rig();
                let start = if follow {
                    RouterIn::Follow { peer: B }
                } else {
                    RouterIn::Focus(FocusTarget::Peer(B))
                };
                rig.held.set_held(!granted);
                let sent = requests(&rig.send(start));
                let expected = if granted {
                    let req = sent[0].1;
                    rig.held.set_held(true);
                    assert!(rig.lease(B, req, LeaseEvent::Granted).is_empty());
                    vec![(B, req)]
                } else {
                    assert!(sent.is_empty());
                    vec![]
                };
                // No input event reached the router before the timer fired.
                rig.held.set_held(false);
                let out = rig.r.tick(rig.now + delay, &rig.held);
                assert_eq!(ends(&out), expected);
                assert!(requests(&out).is_empty() && sends(&out).is_empty());
                assert!(captures(&out).is_empty() && rig.r.is_local());
                assert_eq!(out.len(), expected.len() + usize::from(!follow));
                if !follow {
                    assert!(matches!(
                        out.last(),
                        Some(RouterOut::Unavailable {
                            action: UnavailableAction::Focus(FocusTarget::Peer(B)),
                            reason: UnavailableReason::Held,
                        })
                    ));
                }
            }
        }
    }
}

#[test]
fn broadcast_removes_expired_grants_before_admitting_members_on_a_timer() {
    let mut rig = Rig::observe();
    let mut slower = params(2);
    slower.grant_timeout = GRANT * 2;
    rig.send(RouterIn::PeerOnline {
        peer: C,
        params: slower,
    });
    let req = requests(&rig.send(RouterIn::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    }));
    rig.held.set_held(true);
    for &(peer, id, _) in &req {
        assert!(rig.lease(peer, id, LeaseEvent::Granted).is_empty());
    }
    rig.held.set_held(false);
    let out = rig.r.tick(rig.now + GRANT, &rig.held);
    assert_eq!(ends(&out), [(B, req[0].1)]);
    assert_eq!(
        focus_changes(&out),
        [FocusView::Broadcast { members: vec![C] }]
    );
    assert_eq!(captures(&out), [CaptureMode::Suppress]);
}

#[test]
fn broadcast_keeps_remaining_members_when_the_previous_peer_disconnects() {
    let mut rig = Rig::observe();
    let old = rig.enter_b(200);
    let out = rig.send(RouterIn::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    });
    assert_eq!(ends(&out), [(B, old)]);
    assert!(requests(&out).is_empty());
    assert_eq!(ends(&rig.lease(B, old, LeaseEvent::Granted)), [(B, old)]);

    let out = rig.send(RouterIn::PeerOffline { peer: B });
    let pending = requests(&out);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, C);
    rig.lease(C, pending[0].1, LeaseEvent::Granted);
    assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![C] });
}

#[test]
fn left_edge_parks_and_resumes_the_source_cursor_too() {
    let geometry = Geometry::new(vec![
        mon(B, "b0", 0, 0, 1920, 1080),
        mon(A, "a0", 1920, 0, 1920, 1080),
    ])
    .unwrap();
    let mut rig = Rig::with(
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        },
        RouterIn::LayoutApplied {
            geometry,
            local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
            peer_monitors: BTreeMap::from([(B, vec![info("b0", 0, 0, 1920, 1080, true)])]),
        },
    );
    for _ in 0..2 {
        assert!(rig.pointer(101, 550).is_empty());
        assert!(rig.input(Input::Down(KEY_A)).is_empty());
        assert!(rig.input(Input::Up(KEY_A)).is_empty());
        assert_eq!(rig.r.focus(), FocusView::Local);
        let req = requests(&rig.pointer(100, 550))[0].1;
        let out = rig.lease(B, req, LeaseEvent::Granted);
        assert!(matches!(
            out.as_slice(),
            [
                RouterOut::SetCapture(CaptureMode::Suppress),
                RouterOut::WarpLocal { x: 100, y: 550 },
                RouterOut::FocusChanged(FocusView::Peer(B)),
                RouterOut::SendEntry { .. },
            ]
        ));
        let out = rig.input(Input::Motion { dx: 3, dy: 0 });
        assert_eq!(ends(&out), [(B, req)]);
        assert_eq!(releases(&out), [(None, Some((100, 550)))]);
        assert_eq!(rig.r.focus(), FocusView::Local);
    }
}

#[test]
fn leaving_the_edge_while_the_handoff_is_pending_keeps_input_local() {
    for grant_waits_for_release in [false, true] {
        let mut rig = Rig::observe();
        let req = requests(&rig.push_right(500))[0].1;
        if grant_waits_for_release {
            rig.held.set_held(true);
            assert!(rig.lease(B, req, LeaseEvent::Granted).is_empty());
        }

        let out = rig.pointer(1900, 550);
        assert!(matches!(
            out.as_slice(),
            [RouterOut::EndLease { peer: B, req: ended }] if *ended == req
        ));
        assert_eq!(rig.r.focus(), FocusView::Local);
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        rig.held.set_held(false);
        let retry = requests(&rig.push_right(500))[0].1;
        assert_ne!(retry, req);
        let late = rig.lease(B, req, LeaseEvent::Granted);
        assert_eq!(ends(&late), [(B, req)]);
        assert!(captures(&late).is_empty());
        assert!(sends(&late).is_empty());
        let out = rig.lease(B, retry, LeaseEvent::Granted);
        assert_eq!(focus_changes(&out), [FocusView::Peer(B)]);
    }
}

#[test]
fn return_local_releases_at_the_right_os_position() {
    let mut rig = Rig::observe();
    let req = rig.enter_b(500);
    rig.input(Input::Down(KEY_A));
    // B-kiri = batas ke A: gerak ke kiri dari x=0 melintas balik.
    let out = rig.input(Input::Motion { dx: -3, dy: 0 });
    // Tuts terkirim dilepas dulu, lalu EndLease dan Release.
    assert_eq!(sends(&out), [(B, Input::Up(KEY_A))]);
    assert_eq!(ends(&out), [(B, req)]);
    assert!(captures(&out).is_empty());
    // Titik masuk di A: x paling kanan (1919) + offset OS 100, y = 500 + 50.
    assert_eq!(releases(&out), [(None, Some((100 + 1919, 50 + 500)))]);
    assert_eq!(focus_changes(&out), [FocusView::Local]);
    let kinds: Vec<&str> = out
        .iter()
        .map(|o| match o {
            RouterOut::Send { .. } => "send",
            RouterOut::EndLease { .. } => "end",
            RouterOut::SetCapture(_) => "cap",
            RouterOut::Release { .. } => "rel",
            RouterOut::FocusChanged(_) => "focus",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["send", "end", "rel", "focus"]);
    assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
    // Tepi menekan lagi segera: butuh menjauh dulu (histeresis).
    assert!(requests(&rig.input(Input::Motion { dx: 5, dy: 0 })).is_empty());
}

#[test]
fn diagonal_return_uses_intersection_with_remote_edge() {
    // Tepi kanan B dipotong di y=590 (di luar rute) atau y=600 (di dalam rute).
    for (y, dy, expected) in [(570, 40, None), (620, -40, Some((0, 3)))] {
        let mut rig = Rig::with(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            RouterIn::LayoutApplied {
                geometry: Geometry::new(vec![
                    mon(A, "a0", 0, 597, 1280, 800),
                    mon(B, "b0", -2048, 447, 2048, 1152),
                ])
                .unwrap(),
                local_monitors: vec![info("a0", 0, 0, 1280, 800, true)],
                peer_monitors: BTreeMap::from([(B, vec![info("b0", 0, 0, 2048, 1152, true)])]),
            },
        );
        let req = requests(&rig.send(RouterIn::Focus(FocusTarget::Peer(B))))[0].1;
        rig.lease(B, req, LeaseEvent::Granted);
        rig.input(Input::Motion {
            dx: 974,
            dy: y - 1023,
        });
        let out = rig.input(Input::Motion { dx: 100, dy });
        assert_eq!(
            releases(&out),
            expected.map(|at| (None, Some(at))).as_slice()
        );
    }
}

// ------------------------------------------------------- chord / force

// ------------------------------------------------------------- fokus manual

// ------------------------------------------------------------- cara (b)

fn barrier_rig() -> (Rig, u32, Vec<Barrier>) {
    let mut rig = Rig::barriers();
    let out = rig.send(three_in_a_row());
    let (rev, barriers) = out
        .iter()
        .find_map(|o| match o {
            RouterOut::SetBarriers { rev, barriers } => Some((*rev, barriers.clone())),
            _ => None,
        })
        .expect("SetBarriers");
    (rig, rev, barriers)
}

fn readiness(ready: bool) -> RouterIn {
    RouterIn::PeerOnline {
        peer: B,
        params: PeerParams {
            input_ready: ready,
            pointer_absolute: ready,
            ..params(1)
        },
    }
}

#[test]
fn live_availability_pauses_only_the_destination_edges_until_it_can_receive_input() {
    let mut rig = Rig::observe();
    rig.send(readiness(false));
    assert!(requests(&rig.push_right(320)).is_empty());
    let focus = rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
    assert!(requests(&focus).is_empty());
    assert!(focus
        .iter()
        .any(|o| matches!(o, RouterOut::Unavailable { .. })));
    assert!(rig.r.is_local());
    rig.send(readiness(true));
    assert_eq!(requests(&rig.push_right(320)).len(), 1);
    let (mut rig, rev, barriers) = barrier_rig();
    let paused = rig.send(readiness(false));
    assert!(paused
        .iter()
        .any(|o| matches!(o,RouterOut::SetBarriers{barriers:b,..} if b.is_empty())));
    let resumed = rig.send(readiness(true));
    assert!(resumed
        .iter()
        .any(|o| matches!(o,RouterOut::SetBarriers{rev:r,barriers:b} if *r!=rev && *b==barriers)));
}

#[test]
fn broadcast_rechecks_access_and_display_identity_before_and_after_grants() {
    for granted in [false, true] {
        for replace_display in [false, true] {
            let mut rig = Rig::observe();
            let pending = requests(&rig.send(RouterIn::BroadcastStart {
                members: vec![(B, 0), (C, 0)],
                mode: Mode::Both,
            }));
            let id = pending[0].1;
            if granted {
                rig.lease(B, id, LeaseEvent::Granted);
            }
            rig.lease(C, pending[1].1, LeaseEvent::Granted);
            let mut layout = three_in_a_row();
            if let RouterIn::LayoutApplied { peer_monitors, .. } = &mut layout {
                peer_monitors.get_mut(&C).unwrap()[0].scale_milli = 1500;
                if replace_display {
                    peer_monitors.get_mut(&B).unwrap()[0].id = "other".into();
                }
            }
            let mut out = rig.send(layout);
            if !replace_display {
                assert!(ends(&out).is_empty());
                out = rig.send(RouterIn::PeerOnline {
                    peer: B,
                    params: PeerParams {
                        broadcast_approved: false,
                        ..params(1)
                    },
                });
            }
            assert_eq!(ends(&out), [(B, id)]);
            rig.send(three_in_a_row());
            rig.send(RouterIn::PeerOnline {
                peer: B,
                params: params(1),
            });
            rig.lease(B, id, LeaseEvent::Granted);
            assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![C] });
            assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
        }
    }
}

#[test]
fn changed_display_during_switch_cannot_inherit_a_pending_broadcast() {
    let mut rig = Rig::observe();
    let old = rig.enter_b(200);
    rig.send(RouterIn::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    });
    let mut layout = three_in_a_row();
    if let RouterIn::LayoutApplied { peer_monitors, .. } = &mut layout {
        peer_monitors.get_mut(&B).unwrap().clear();
    }
    rig.send(layout);
    let out = rig.lease(B, old, LeaseEvent::Expired);
    let pending = requests(&out);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, C);
}

#[test]
fn live_availability_loss_only_removes_the_affected_broadcast_member() {
    let mut rig = Rig::observe();
    let pending = requests(&rig.send(RouterIn::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    }));
    for &(peer, req, _) in &pending {
        rig.lease(peer, req, LeaseEvent::Granted);
    }
    assert_eq!(
        rig.r.focus(),
        FocusView::Broadcast {
            members: vec![B, C]
        }
    );
    let lost = rig.send(readiness(false));
    assert_eq!(ends(&lost), [(B, pending[0].1)]);
    assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![C] });
    assert!(requests(&rig.send(readiness(true))).is_empty());
    assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![C] });
}

#[test]
fn live_availability_loss_cancels_pending_and_active_control_on_the_same_connection() {
    for granted in [false, true] {
        let mut rig = Rig::observe();
        let req = requests(&rig.push_right(320))[0].1;
        if granted {
            rig.lease(B, req, LeaseEvent::Granted);
            rig.input(Input::Down(KEY_A));
        }
        let stopped = rig.send(readiness(false));
        assert!(rig.r.is_local());
        assert_eq!(ends(&stopped), [(B, req)]);
        if granted {
            assert!(sends(&stopped).contains(&(B, Input::Up(KEY_A))));
        }
        assert!(ends(&rig.send(readiness(false))).is_empty());
        rig.send(readiness(true));
        rig.lease(B, req, LeaseEvent::Granted);
        assert!(rig.r.is_local());
    }
}

#[test]
fn portal_barriers_follow_outer_pixel_boundaries_on_every_side() {
    for (x, y, expected) in [
        (-800, 0, (-125, 20, -125, 619)),
        (800, 0, (675, 20, 675, 619)),
        (0, -600, (-125, 20, 674, 20)),
        (0, 600, (-125, 620, 674, 620)),
    ] {
        let mut rig = Rig::barriers();
        rig.send(RouterIn::LayoutApplied {
            geometry: Geometry::new(vec![
                mon(A, "a0", 0, 0, 800, 600),
                mon(B, "b0", x, y, 800, 600),
            ])
            .unwrap(),
            local_monitors: vec![info("a0", -125, 20, 800, 600, true)],
            peer_monitors: BTreeMap::from([(B, vec![info("b0", 0, 0, 800, 600, true)])]),
        });
        assert_eq!(rig.r.barriers_cur.len(), 1);
        let b = rig.r.barriers_cur[0];
        assert_eq!((b.x1, b.y1, b.x2, b.y2), expected);
    }
}

#[test]
fn portal_barriers_never_obstruct_a_neighbouring_local_display() {
    let mut rig = Rig::barriers();
    // The desktop has a second monitor, even when not placed in our layout.
    let layout = |extra| RouterIn::LayoutApplied {
        geometry: Geometry::new(vec![
            mon(A, "a0", 0, 0, 800, 600),
            mon(B, "b0", 800, 0, 800, 600),
        ])
        .unwrap(),
        local_monitors: vec![info("a0", -800, 0, 800, 600, true), extra],
        peer_monitors: BTreeMap::from([(B, vec![info("b0", 0, 0, 800, 600, true)])]),
    };
    rig.send(layout(info("a1", 0, 200, 600, 200, false)));
    let spans: Vec<_> = rig
        .r
        .barriers_cur
        .iter()
        .map(|b| (b.id, b.x1, b.y1, b.y2))
        .collect();
    assert_eq!(spans, [(1, 0, 0, 199), (2, 0, 400, 599)]);
    assert_eq!(rig.r.barrier_edges.len(), 2);
    assert_eq!(rig.r.barrier_edges[0], rig.r.barrier_edges[1]);
    rig.send(layout(info("a1", 0, 0, 600, 600, false)));
    assert!(rig.r.barriers_cur.is_empty());
}

#[test]
fn portal_returns_inside_the_desktop_even_if_activated_outside_it() {
    let (mut rig, rev, _) = barrier_rig();
    let out = rig.send(RouterIn::Captured(Captured::Activated {
        rev,
        activation: 7,
        barrier: 1,
        x: 2020,
        y: 200,
    }));
    assert_eq!(requests(&out).len(), 1);
    assert_eq!(rig.r.home, Some((2019, 200)));
}

/// `restore_local` mengosongkan `stale`: tuts yang ditahan saat B->C lalu gagal (Denied)
/// tidak boleh menelan tekan pertama di sesi Remote berikutnya (kedua cara deteksi).
#[test]
fn restore_local_clears_stale_so_first_press_after_denied_is_sent() {
    for barriers in [false, true] {
        let (mut rig, rev, _) = barrier_rig();
        if !barriers {
            rig = Rig::observe();
        }
        let mut act = 10;
        let mut enter = |rig: &mut Rig| -> u64 {
            if !barriers {
                rig.pointer(100 + 500, 50 + 300);
                return rig.enter_b(300);
            }
            act += 1;
            let out = rig.send(RouterIn::Captured(Captured::Activated {
                rev,
                activation: act,
                barrier: 1,
                x: 100 + 1919,
                y: 50 + 300,
            }));
            let req = requests(&out)[0].1;
            rig.lease(B, req, LeaseEvent::Granted);
            req
        };
        let req_b = enter(&mut rig);
        assert_eq!(
            sends(&rig.input(Input::Down(KEY_A))),
            [(B, Input::Down(KEY_A))]
        );
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
        assert_eq!(ends(&out), [(B, req_b)], "barriers={barriers}");
        let out = rig.lease(B, req_b, LeaseEvent::Ended(EndReason::Released));
        let req_c = requests(&out)[0].1;
        rig.lease(C, req_c, LeaseEvent::Denied(DenyReason::Busy));
        assert_eq!(rig.r.focus(), FocusView::Local, "barriers={barriers}");
        rig.input(Input::Up(KEY_A));
        enter(&mut rig);
        assert_eq!(
            sends(&rig.input(Input::Down(KEY_A))),
            [(B, Input::Down(KEY_A))],
            "barriers={barriers}"
        );
    }
}
#[test]
fn delayed_local_motion_does_not_move_the_new_remote_cursor() {
    let mut rig = Rig::observe();
    let req = requests(&rig.push_right(500))[0].1;
    let observed_at = rig.now;
    rig.now += Duration::from_millis(10);
    rig.r.tick(rig.now, &rig.held);
    rig.lease(B, req, LeaseEvent::Granted);

    assert!(sends(&rig.send(RouterIn::Captured(Captured::Input {
        input: Input::Motion { dx: 900, dy: 0 },
        at: observed_at,
    })))
    .is_empty());
    assert_eq!(
        sends(&rig.input(Input::Motion { dx: 1, dy: 0 })),
        [(
            B,
            Input::MoveTo {
                monitor: 0,
                x: normalize(1, 1920),
                y: normalize(500, 1080),
            },
        )],
    );
}

#[test]
fn stale_captured_input_before_entered_at_is_dropped() {
    let mut rig = Rig::observe();
    let before_enter = rig.now;
    rig.now += Duration::from_millis(25);
    rig.enter_b(500);
    // Input yang diambil sebelum enter_b selesai harus dibuang agar tidak nyasar di tujuan.
    let out_stale = rig.send(RouterIn::Captured(Captured::Input {
        input: Input::Motion { dx: 40, dy: 0 },
        at: before_enter,
    }));
    assert!(sends(&out_stale).is_empty(), "{out_stale:?}");
    // Input sesudah masuk ke remote diteruskan normal (diterjemahkan menjadi MoveTo untuk B yang pointer_absolute).
    let out_fresh = rig.input(Input::Motion { dx: 12, dy: 0 });
    assert!(
        sends(&out_fresh).contains(&(
            B,
            Input::MoveTo {
                monitor: 0,
                x: normalize(12, 1920),
                y: normalize(500, 1080),
            }
        )),
        "{out_fresh:?}"
    );
}

#[test]
fn a_layout_change_during_manual_focus_uses_the_current_destination_bounds() {
    let mut rig = Rig::observe();
    let req = requests(&rig.send(RouterIn::Focus(FocusTarget::Peer(B))))[0].1;
    // The old entry point (960, 540) no longer fits the smaller screen.
    rig.send(RouterIn::LayoutApplied {
        geometry: Geometry::new(vec![
            mon(A, "a0", 0, 0, 1920, 1080),
            mon(B, "b0", 1920, 0, 800, 600),
        ])
        .unwrap(),
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: BTreeMap::from([(B, vec![info("b0", 0, 0, 800, 600, true)])]),
    });
    let position = |x| Input::MoveTo {
        monitor: 0,
        x: normalize(x, 800),
        y: normalize(540, 600),
    };
    let entry = rig.lease(B, req, LeaseEvent::Granted);
    assert_eq!(sends(&entry), [(B, position(799))]);
    assert_eq!(
        sends(&rig.input(Input::Motion { dx: -1, dy: 0 })),
        [(B, position(798))]
    );
}

#[test]
fn on_layout_clamp_emits_moveto_for_pointer_absolute() {
    let mut rig = Rig::observe();
    rig.enter_b(950);
    // Susutkan monitor B menjadi 1280x720 sehingga kursor y=950 keluar batas -> harus dijepit & MoveTo dikirim.
    let geometry = Geometry::new(vec![
        mon(A, "a0", 0, 0, 1920, 1080),
        mon(B, "b0", 1920, 0, 1280, 720),
    ])
    .unwrap();
    let mut peers = BTreeMap::new();
    peers.insert(B, vec![info("b0", 0, 0, 1280, 720, true)]);
    let out = rig.send(RouterIn::LayoutApplied {
        geometry,
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: peers,
    });
    assert!(
        sends(&out).iter().any(|(p, i)| {
            *p == B && matches!(i, Input::MoveTo { monitor: 0, y, .. } if *y == normalize(719, 720))
        }),
        "diharapkan MoveTo terjepit saat layout menyusut: {out:?}"
    );
}

#[test]
fn remote_exit_checks_origin_monitor_surface_first() {
    let mut rig = Rig::observe();
    let geometry = Geometry::new(vec![
        mon(A, "a0", 0, 0, 1920, 1080),
        mon(B, "b0", 1920, 0, 1920, 1080),
        mon(B, "b1", 1920, 1080, 1280, 720),
    ])
    .unwrap();
    let mut peers = BTreeMap::new();
    peers.insert(
        B,
        vec![
            info("b0", 0, 0, 1920, 1080, true),
            info("b1", 0, 1080, 1280, 720, false),
        ],
    );
    rig.send(RouterIn::LayoutApplied {
        geometry,
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: peers,
    });
    rig.enter_b(500);
    // Gerak ke kiri melewati tepi 1920 kembali dari B(b0) ke Local(A).
    let out = rig.input(Input::Motion { dx: -50, dy: 0 });
    assert_eq!(rig.r.focus(), FocusView::Local, "{out:?}");
}

// ------------------------------------------------------ pointer bersama

fn shared_params(connection: u64) -> PeerParams {
    PeerParams {
        shared: true,
        ..params(connection)
    }
}

/// `Rig::observe()` dengan B dan C sebagai peer bersama.
fn shared_rig() -> Rig {
    let mut rig = Rig::observe();
    for (peer, connection) in [(B, 1), (C, 2)] {
        rig.send(RouterIn::PeerOnline {
            peer,
            params: shared_params(connection),
        });
    }
    rig.pointer(100 + 600, 50 + 300);
    rig
}

/// Dari Local ke Remote{follow}(peer) lewat `Follow`; mengembalikan `req`.
fn follow(rig: &mut Rig, peer: DeviceId) -> u64 {
    let out = rig.send(RouterIn::Follow { peer });
    let req = requests(&out);
    assert_eq!(req.len(), 1, "{out:?}");
    assert_eq!((req[0].0, req[0].2), (peer, LeasePurpose::Follow));
    rig.lease(peer, req[0].1, LeaseEvent::Granted);
    req[0].1
}

#[test]
fn follow_from_local_waits_for_held_then_enters_without_entry_or_warp() {
    let mut rig = shared_rig();
    rig.held.set_held(true);
    assert!(rig.send(RouterIn::Follow { peer: B }).is_empty());
    assert!(!rig.r.is_local());
    rig.held.set_held(false);
    rig.now += HELD_POLL;
    let out = rig.r.tick(rig.now, &rig.held);
    let req = requests(&out);
    assert_eq!(req.len(), 1, "{out:?}");
    assert_eq!((req[0].0, req[0].2), (B, LeasePurpose::Follow));
    assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);

    let out = rig.lease(B, req[0].1, LeaseEvent::Granted);
    assert!(
        matches!(
            out.as_slice(),
            [
                RouterOut::SetCapture(CaptureMode::Suppress),
                RouterOut::FocusChanged(FocusView::Peer(B)),
            ]
        ),
        "{out:?}"
    );
    assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
    assert!(!rig.r.is_local());
}

#[test]
fn follow_enters_even_when_the_holder_has_no_placed_monitor() {
    let mut rig = shared_rig();
    rig.send(RouterIn::LayoutApplied {
        geometry: Geometry::new(vec![mon(A, "a0", 0, 0, 1920, 1080)]).unwrap(),
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: BTreeMap::new(),
    });
    follow(&mut rig, B);
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
    assert_eq!(
        sends(&rig.input(Input::Motion { dx: 4, dy: -2 })),
        [(B, Input::Motion { dx: 4, dy: -2 })]
    );
}

#[test]
fn follow_failures_return_local_silently() {
    // Tuts tertahan sampai tenggat: tanpa `Unavailable`.
    let mut rig = shared_rig();
    rig.held.set_held(true);
    rig.send(RouterIn::Follow { peer: B });
    rig.now += GRANT;
    assert!(rig.r.tick(rig.now, &rig.held).is_empty());
    assert!(rig.r.is_local());

    // Grant tak pernah datang, lalu ditolak.
    let mut rig = shared_rig();
    let req = requests(&rig.send(RouterIn::Follow { peer: B }))[0].1;
    rig.now += GRANT;
    let out = rig.r.tick(rig.now, &rig.held);
    assert!(
        matches!(out.as_slice(), [RouterOut::EndLease { peer: B, req: ended }] if *ended == req)
    );
    assert!(rig.r.is_local());
    let late = rig.lease(B, req, LeaseEvent::Granted);
    assert_eq!(ends(&late), [(B, req)]);
    assert!(captures(&late).is_empty());
    let req = requests(&rig.send(RouterIn::Follow { peer: B }))[0].1;
    assert!(rig
        .lease(B, req, LeaseEvent::Denied(DenyReason::Busy))
        .is_empty());
    assert!(rig.r.is_local());
    assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
}

#[test]
fn follow_forwards_raw_motion_without_virtual_cursor_or_crossing() {
    let mut rig = shared_rig();
    follow(&mut rig, B);
    // Jauh melewati tepi virtual mana pun (ke C di kanan, ke A di kiri).
    for (dx, dy) in [(9000, -3), (9000, 0), (-30000, 5000), (0, 0)] {
        assert_eq!(
            sends(&rig.input(Input::Motion { dx, dy })),
            [(B, Input::Motion { dx, dy })]
        );
    }
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
    assert_eq!(
        sends(&rig.input(Input::Scroll { dx: 0, dy: 120 })),
        [(B, Input::Scroll { dx: 0, dy: 120 })]
    );
}

#[test]
fn follow_forwards_keys_with_swap_and_chord_releases_them() {
    let mut rig = shared_rig();
    rig.send(RouterIn::PeerOnline {
        peer: B,
        params: PeerParams {
            swap_ctrl_cmd: true,
            ..shared_params(1)
        },
    });
    let req = follow(&mut rig, B);
    assert_eq!(
        sends(&rig.input(Input::Down(Control::Key(0xE0)))),
        [(B, Input::Down(Control::Key(0xE3)))]
    );
    assert_eq!(
        sends(&rig.input(Input::Down(KEY_A))),
        [(B, Input::Down(KEY_A))]
    );
    assert_eq!(sends(&rig.input(Input::Up(KEY_A))), [(B, Input::Up(KEY_A))]);
    let out = rig.send(RouterIn::Captured(Captured::Chord(
        ChordAction::ReturnLocal,
    )));
    assert!(
        matches!(
            out.as_slice(),
            [
                RouterOut::Send {
                    peer: B,
                    input: Input::Up(Control::Key(0xE3)),
                },
                RouterOut::EndLease { peer: B, req: ended },
                RouterOut::Release {
                    activation: None,
                    at: Some((700, 350)),
                },
                RouterOut::FocusChanged(FocusView::Local),
            ] if *ended == req
        ),
        "{out:?}"
    );
    assert!(rig.r.is_local());
}

#[test]
fn follow_from_another_remote_goes_a_to_b_and_ends_in_a_follow_lease() {
    let mut rig = shared_rig();
    let req_b = follow(&mut rig, B);
    rig.input(Input::Down(KEY_A));
    let out = rig.send(RouterIn::Follow { peer: C });
    assert_eq!(sends(&out), [(B, Input::Up(KEY_A))]);
    assert_eq!(ends(&out), [(B, req_b)]);
    assert!(requests(&out).is_empty());
    // Selama jeda A -> B gerakan tidak ke mana-mana.
    assert!(rig.input(Input::Motion { dx: 5, dy: 5 }).is_empty());
    let out = rig.lease(B, req_b, LeaseEvent::Ended(EndReason::Released));
    let req = requests(&out);
    assert_eq!((req[0].0, req[0].2), (C, LeasePurpose::Follow));
    let out = rig.lease(C, req[0].1, LeaseEvent::Granted);
    assert!(
        matches!(
            out.as_slice(),
            [RouterOut::FocusChanged(FocusView::Peer(C))]
        ),
        "{out:?}"
    );
    assert_eq!(
        sends(&rig.input(Input::Motion { dx: 7, dy: 1 })),
        [(C, Input::Motion { dx: 7, dy: 1 })]
    );
}

#[test]
fn follow_is_a_silent_no_op_when_it_cannot_apply() {
    // Sedang Switching (menunggu grant).
    let mut rig = shared_rig();
    let req = requests(&rig.send(RouterIn::Follow { peer: B }))[0].1;
    assert!(rig.send(RouterIn::Follow { peer: C }).is_empty());
    assert!(rig.send(RouterIn::Follow { peer: B }).is_empty());
    // Sudah mengikuti peer itu.
    rig.lease(B, req, LeaseEvent::Granted);
    assert!(rig.send(RouterIn::Follow { peer: B }).is_empty());
    assert_eq!(rig.r.focus(), FocusView::Peer(B));

    // Broadcast.
    let mut rig = shared_rig();
    let out = rig.send(RouterIn::BroadcastStart {
        members: vec![(B, 0)],
        mode: Mode::Both,
    });
    assert_eq!(requests(&out).len(), 1);
    assert!(rig.send(RouterIn::Follow { peer: C }).is_empty());

    // Peer non-bersama, offline, atau diri sendiri.
    let mut rig = Rig::observe();
    assert!(rig.send(RouterIn::Follow { peer: B }).is_empty());
    assert!(rig.send(RouterIn::Follow { peer: [9; 32] }).is_empty());
    assert!(rig.send(RouterIn::Follow { peer: A }).is_empty());
    assert!(rig.r.is_local());
}

#[test]
fn follow_lease_loss_returns_local_with_release_only() {
    for event in [
        LeaseEvent::Ended(EndReason::Released),
        LeaseEvent::Denied(DenyReason::Busy),
        LeaseEvent::Expired,
    ] {
        let mut rig = shared_rig();
        let req = follow(&mut rig, B);
        rig.input(Input::Down(KEY_A));
        let out = rig.lease(B, req, event);
        assert!(
            matches!(
                out.as_slice(),
                [
                    RouterOut::Release {
                        activation: None,
                        at: Some((700, 350)),
                    },
                    RouterOut::FocusChanged(FocusView::Local),
                ]
            ),
            "{event:?}: {out:?}"
        );
        assert!(rig.r.is_local());
    }
    let mut rig = shared_rig();
    follow(&mut rig, B);
    let out = rig.send(RouterIn::PeerOffline { peer: B });
    assert_eq!(releases(&out).len(), 1);
    assert!(ends(&out).is_empty() && rig.r.is_local());
}

#[test]
fn pending_focus_reports_offline_when_its_destination_disconnects() {
    let offline = |out: &[RouterOut]| {
        out.iter().any(|o| {
            matches!(
                o,
                RouterOut::Unavailable {
                    action: UnavailableAction::Focus(FocusTarget::Peer(B)),
                    reason: UnavailableReason::PeerOffline,
                }
            )
        })
    };
    // `held` keeps the switch waiting for key-up; otherwise the lease request is out.
    for held in [false, true] {
        let mut rig = Rig::observe();
        rig.held.set_held(held);
        let sent = requests(&rig.send(RouterIn::Focus(FocusTarget::Peer(B))));
        assert_eq!(sent.len(), usize::from(!held), "held={held}");
        assert!(!rig.r.is_local(), "held={held}");
        let out = rig.send(RouterIn::PeerOffline { peer: B });
        assert!(offline(&out), "held={held}: {out:?}");
        assert!(rig.r.is_local(), "held={held}");
    }
    // The controller retries `Follow` on its own, so that request stays quiet.
    let mut rig = shared_rig();
    assert_eq!(requests(&rig.send(RouterIn::Follow { peer: B })).len(), 1);
    let out = rig.send(RouterIn::PeerOffline { peer: B });
    assert!(
        !out.iter()
            .any(|o| matches!(o, RouterOut::Unavailable { .. })),
        "{out:?}"
    );
    assert!(rig.r.is_local());
}

#[test]
fn layout_change_does_not_disturb_a_follow_remote() {
    let mut rig = shared_rig();
    follow(&mut rig, B);
    // Monitor B hilang dari tata letak: Remote klasik akan kembali lokal.
    let out = rig.send(RouterIn::LayoutApplied {
        geometry: Geometry::new(vec![mon(A, "a0", 0, 0, 1920, 1080)]).unwrap(),
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: BTreeMap::new(),
    });
    assert!(out.is_empty(), "{out:?}");
    assert!(rig.send(three_in_a_row()).is_empty());
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
}

#[test]
fn edge_entry_toward_a_shared_peer_sends_entry_then_raw_motion() {
    let mut rig = shared_rig();
    let out = rig.push_right(500);
    let req = requests(&out);
    assert_eq!((req[0].0, req[0].2), (B, LeasePurpose::Focus));
    let out = rig.lease(B, req[0].1, LeaseEvent::Granted);
    assert!(
        matches!(
            out.as_slice(),
            [
                RouterOut::SetCapture(CaptureMode::Suppress),
                RouterOut::WarpLocal { x: 2019, y: 550 },
                RouterOut::FocusChanged(FocusView::Peer(B)),
                RouterOut::SendEntry {
                    peer: B,
                    input: Input::MoveTo {
                        monitor: 0,
                        x: 0,
                        ..
                    },
                },
            ]
        ),
        "{out:?}"
    );
    // Ke kiri melewati tepi masuk: Remote klasik akan kembali lokal.
    for (dx, dy) in [(-50, 0), (5000, 7)] {
        assert_eq!(
            sends(&rig.input(Input::Motion { dx, dy })),
            [(B, Input::Motion { dx, dy })]
        );
    }
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
    // Tata letak menyusut: tidak ada jepit/MoveTo.
    assert!(rig.send(three_in_a_row()).is_empty());
}

#[test]
fn injected_at_an_edge_with_outward_delta_requests_a_focus_lease() {
    let mut rig = shared_rig();
    // Belum di tepi: tidak melintas.
    let at_edge = |dx| RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx,
        dy: 0,
    };
    let near = RouterIn::Injected {
        x: 100 + 1918,
        y: 50 + 500,
        dx: 40,
        dy: 0,
    };
    assert!(rig.send(near).is_empty());
    let out = rig.send(at_edge(5));
    let req = requests(&out);
    assert_eq!(req.len(), 1, "{out:?}");
    assert_eq!((req[0].0, req[0].2), (B, LeasePurpose::Focus));
    assert!(sends(&out).is_empty());

    // Switching: diabaikan (kursor tidak dianggap meninggalkan tepi).
    let away = RouterIn::Injected {
        x: 100 + 900,
        y: 50 + 500,
        dx: -900,
        dy: 0,
    };
    assert!(rig.send(away).is_empty());
    assert!(!rig.r.is_local());
    let out = rig.lease(B, req[0].1, LeaseEvent::Granted);
    assert_eq!(focus_changes(&out), [FocusView::Peer(B)]);
    // Remote: diabaikan, tidak pernah diteruskan.
    assert!(rig.send(at_edge(5)).is_empty());
    assert_eq!(rig.r.focus(), FocusView::Peer(B));
}

#[test]
fn injected_entry_move_to_is_placement_only_and_never_bounces_back() {
    // Host ini mengikuti B. B menyerahkan pointer ke sini: host mengalah
    // (`Focus(Local)`), dan mouse-nya sendiri masih bergerak (`Pointer` di
    // tengah layar mengaktifkan tepi) sebelum `MoveTo` masuk tiba di tepi kanan.
    let mut rig = shared_rig();
    follow(&mut rig, B);
    rig.send(RouterIn::Focus(FocusTarget::Local));
    assert!(rig.r.is_local());
    rig.pointer(100 + 600, 50 + 300);
    let at_edge = |dx| RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx,
        dy: 0,
    };
    let out = rig.send(at_edge(0));
    assert!(out.is_empty(), "{out:?}");
    assert!(rig.r.is_local());
    // Seperti setelah kembali lokal: tepi baru aktif lagi setelah kursor
    // meninggalkannya.
    assert!(rig.send(at_edge(5)).is_empty());
    let inward = RouterIn::Injected {
        x: 100 + 1900,
        y: 50 + 500,
        dx: -19,
        dy: 0,
    };
    assert!(rig.send(inward).is_empty());
    assert_eq!(requests(&rig.send(at_edge(19))).len(), 1);
}

#[test]
fn injected_crossing_uses_the_wire_delta_not_a_stale_position() {
    // `Local`, tepi aktif, posisi terakhir = kursor fisik lama di tengah
    // layar. Gerakan suntikan SEPANJANG tepi: lompatan dari posisi basi itu
    // bukan dorongan keluar.
    let mut rig = shared_rig();
    let along = RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx: 0,
        dy: 5,
    };
    let out = rig.send(along);
    assert!(out.is_empty(), "{out:?}");
    // `MoveTo` masuk (delta nol) pada host yang sudah `Local`: sama.
    let mut rig = shared_rig();
    let entry = RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx: 0,
        dy: 0,
    };
    let out = rig.send(entry);
    assert!(out.is_empty(), "{out:?}");
    assert!(rig.r.is_local());
}

#[test]
fn injected_never_crosses_into_a_non_shared_peer() {
    // B klasik di kanan, C bersama; `SharedOnly` mati (host ini pengendali).
    let mut rig = Rig::observe();
    rig.send(RouterIn::PeerOnline {
        peer: C,
        params: shared_params(2),
    });
    rig.pointer(100 + 600, 50 + 300);
    let push = RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx: 5,
        dy: 0,
    };
    let out = rig.send(push);
    assert!(out.is_empty(), "{out:?}");
    assert!(rig.r.is_local());
    // Mouse fisik host ini sendiri tetap menyeberang klasik ke B.
    assert_eq!(requests(&rig.push_right(500))[0].0, B);
}

#[test]
fn injected_does_not_count_as_a_locally_held_control() {
    let mut rig = shared_rig();
    rig.held.set_held(true);
    let push = RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx: 5,
        dy: 0,
    };
    // Tuts lokal tertahan tetap menghalangi lintas.
    assert!(rig.send(push).is_empty());
    assert!(rig.r.is_local());
    assert!(rig.r.visible_held.is_empty());
}

#[test]
fn shared_only_blocks_non_shared_peers_and_allows_shared_ones() {
    let mut rig = Rig::observe();
    rig.send(RouterIn::PeerOnline {
        peer: C,
        params: shared_params(2),
    });
    assert!(rig.send(RouterIn::SharedOnly(true)).is_empty());
    assert!(requests(&rig.push_right(500)).is_empty());
    let out = rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
    assert!(
        matches!(
            out.as_slice(),
            [RouterOut::Unavailable {
                action: UnavailableAction::Focus(FocusTarget::Peer(B)),
                reason: UnavailableReason::NoSource,
            }]
        ),
        "{out:?}"
    );
    let out = rig.send(RouterIn::BroadcastStart {
        members: vec![(B, 0)],
        mode: Mode::Both,
    });
    assert!(requests(&out).is_empty(), "{out:?}");
    assert!(rig.r.is_local());
    // Peer bersama tetap dapat dituju: fokus manual ke C, lintas tepi ke B
    // setelah B menjadi bersama.
    let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
    let req = requests(&out)[0];
    assert_eq!((req.0, req.2), (C, LeasePurpose::Focus));
    rig.lease(C, req.1, LeaseEvent::Denied(DenyReason::Busy));
    rig.send(RouterIn::PeerOnline {
        peer: B,
        params: shared_params(1),
    });
    assert_eq!(requests(&rig.push_right(500))[0].0, B);

    // Menyalakan `SharedOnly` saat Remote ke peer non-bersama: kembali lokal.
    let mut rig = Rig::observe();
    let req = rig.enter_b(500);
    let out = rig.send(RouterIn::SharedOnly(true));
    assert_eq!(ends(&out), [(B, req)]);
    assert_eq!(releases(&out).len(), 1);
    assert!(rig.r.is_local());
    // Mematikannya lagi memulihkan perilaku lama.
    rig.send(RouterIn::SharedOnly(false));
    rig.pointer(100 + 500, 50 + 300);
    assert_eq!(requests(&rig.push_right(500))[0].0, B);
}

#[test]
fn lost_up_reconciliation_requires_a_clean_local_probe() {
    let mut rig = Rig::observe();
    let key = Control::Key(4);
    rig.input(Input::Down(key));
    rig.held.set_error(true);
    assert!(requests(&rig.push_right(200)).is_empty());
    assert!(rig.r.visible_held.contains(&key));
    rig.held.set_error(false);
    rig.held.set_held(true);
    assert!(requests(&rig.push_right(200)).is_empty());
    assert!(rig.r.visible_held.contains(&key));

    rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
    let out = rig.r.tick(rig.now + GRANT, &rig.held);
    assert!(out.iter().any(|o| matches!(
        o,
        RouterOut::Unavailable {
            reason: UnavailableReason::Held,
            ..
        }
    )));
    rig.held.set_held(false);
    rig.now += GRANT;
    let out = rig.push_right(200);
    assert_eq!(requests(&out).len(), 1);
    assert!(sends(&out).is_empty());
    assert!(rig.r.visible_held.is_empty());
}

#[test]
fn a_late_local_position_after_a_shared_entry_never_bounces_back() {
    // B hands the shared pointer to this computer while the local trackpad is
    // still moving. The entry MoveTo overtakes one local sample from the middle
    // of the screen, so the next sample at the entry edge looks like a jump.
    let mut rig = shared_rig();
    follow(&mut rig, B);
    rig.send(RouterIn::Focus(FocusTarget::Local));
    let entry = RouterIn::Injected {
        x: 100 + 1919,
        y: 50 + 500,
        dx: 0,
        dy: 0,
    };
    assert!(rig.send(entry).is_empty());
    rig.input(Input::Motion { dx: -3, dy: 0 });
    assert!(rig.position(100 + 600, 50 + 300).is_empty());
    let mut out = rig.input(Input::Motion { dx: 0, dy: 2 });
    out.extend(rig.position(100 + 1919, 50 + 502));
    assert!(out.is_empty(), "{out:?}");
    assert!(rig.r.is_local());
}

// ------------------------------------------------------------ deliberate push

impl Rig {
    /// The library default, with the pointer resting `away` pixels from the right edge.
    fn holding(away: i32) -> Rig {
        let mut rig = shared_rig();
        rig.r.set_edge_hold(EdgeHold::default());
        rig.position(100 + 1919 - away, 50 + 500);
        rig
    }

    /// One mouse report `ms` after the previous one, stopped by the screen edge.
    fn moved(&mut self, ms: u64, dx: i32) -> usize {
        self.now += Duration::from_millis(ms);
        let x = (self.r.last_pos.unwrap().0 + dx).min(100 + 1919);
        let mut out = self.input(Input::Motion { dx, dy: 0 });
        out.extend(self.position(x, 50 + 500));
        requests(&out).len()
    }
}

#[test]
fn reaching_for_something_at_the_edge_stays_on_this_computer() {
    // A fast flick overshoots by far more than the required distance.
    let mut rig = Rig::holding(400);
    for dx in [300, 300, 200, 80, 20, 4] {
        assert_eq!(rig.moved(16, dx), 0);
    }
    // Resting against the edge and nudging it now and then is not a push.
    for _ in 0..20 {
        assert_eq!(rig.moved(400, 10), 0);
    }
    assert!(rig.r.is_local());
}

#[test]
fn a_steady_push_crosses_after_the_hold_and_only_once_it_went_far_enough() {
    let mut rig = Rig::holding(5);
    assert_eq!(rig.moved(0, 10), 0);
    // 144 ms at the edge.
    for _ in 0..9 {
        assert_eq!(rig.moved(16, 10), 0);
    }
    assert_eq!(rig.moved(16, 10), 1);

    // Long enough, but only one pixel at a time.
    let mut rig = Rig::holding(5);
    assert_eq!(rig.moved(0, 10), 0);
    for _ in 0..23 {
        assert_eq!(rig.moved(16, 1), 0);
    }
    assert_eq!(rig.moved(16, 1), 1);
}

#[test]
fn responsive_crossing_waits_for_real_motion_then_requests_once() {
    for (sample_ms, reports) in [(1, 16), (4, 4), (8, 2), (16, 2)] {
        let mut rig = Rig::holding(5);
        rig.r.set_edge_hold(EdgeHold::RESPONSIVE);
        assert_eq!(rig.moved(0, 50), 0);
        for _ in 1..reports {
            assert_eq!(rig.moved(sample_ms, 6), 0);
        }
        assert_eq!(rig.moved(sample_ms, 6), 1);
        assert_eq!(rig.moved(sample_ms, 6), 0);
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        assert_eq!(rig.r.focus(), FocusView::Local);
    }
}

#[test]
fn responsive_edge_keeps_flicks_clicks_and_drift_local() {
    let mut rig = Rig::holding(400);
    rig.r.set_edge_hold(EdgeHold::RESPONSIVE);
    for step in [300, 300, 200, 80, 20, 4] {
        assert_eq!(rig.moved(16, step), 0);
    }
    for _ in 0..3 {
        rig.now += Duration::from_millis(16);
        assert!(rig.position(2019, 550).is_empty());
    }
    for _ in 0..3 {
        assert_eq!(rig.moved(400, 60), 0);
    }
    assert_eq!(rig.moved(16, 60), 0);
    rig.input(Input::Down(Control::Button(1)));
    rig.input(Input::Up(Control::Button(1)));
    assert_eq!(rig.moved(16, 6), 0);
    assert_eq!(rig.moved(16, 6), 0);
    assert!(rig.r.is_local());
}

#[test]
fn responsive_follower_must_keep_pushing_on_its_own() {
    let mut rig = Rig::holding(5);
    rig.r.set_edge_hold(EdgeHold::RESPONSIVE);
    assert_eq!(rig.moved(0, 6), 0);
    assert_eq!(rig.moved(8, 6), 0);
    for expected in [0, 0, 1] {
        rig.now += Duration::from_millis(8);
        let out = rig.send(RouterIn::Injected {
            x: 2019,
            y: 550,
            dx: 6,
            dy: 0,
        });
        assert_eq!(requests(&out).len(), expected);
        assert!(captures(&out).is_empty() && sends(&out).is_empty());
    }
}

#[test]
fn sliding_during_the_grant_uses_the_latest_edge_point_without_replaying_input() {
    let mut rig = Rig::observe();
    let req = requests(&rig.push_right(200))[0].1;
    for y in [260, 290, 310] {
        rig.now += Duration::from_millis(8);
        assert!(rig.pointer(2019, y).is_empty());
    }
    let out = rig.lease(B, req, LeaseEvent::Granted);
    assert!(out
        .iter()
        .any(|o| matches!(o, RouterOut::WarpLocal { x: 2019, y: 310 })));
    assert_eq!(
        sends(&out),
        [(
            B,
            Input::MoveTo {
                monitor: 0,
                x: 0,
                y: normalize(260, 1080)
            }
        )]
    );
}

#[test]
fn a_push_starts_over_after_a_pause_a_reversal_or_leaving_the_edge() {
    for interrupt in [
        (|rig: &mut Rig| assert_eq!(rig.moved(300, 10), 0)) as fn(&mut Rig),
        |rig| {
            // The movement reverses while the reported pixel stays the same.
            rig.input(Input::Motion { dx: -1, dy: 0 });
        },
        |rig| assert_eq!(rig.moved(16, -50), 0),
    ] {
        let mut rig = Rig::holding(5);
        for _ in 0..9 {
            assert_eq!(rig.moved(16, 60), 0);
        }
        interrupt(&mut rig);
        for _ in 0..9 {
            assert_eq!(rig.moved(16, 60), 0);
        }
        assert!((0..3).any(|_| rig.moved(16, 60) == 1));
    }
}

#[test]
fn a_followers_mouse_needs_the_same_deliberate_push() {
    let mut rig = Rig::holding(5);
    let mut push = |ms| {
        rig.now += Duration::from_millis(ms);
        requests(&rig.send(RouterIn::Injected {
            x: 100 + 1919,
            y: 50 + 500,
            dx: 10,
            dy: 0,
        }))
        .len()
    };
    assert_eq!(push(0), 0);
    for _ in 0..9 {
        assert_eq!(push(16), 0);
    }
    assert_eq!(push(16), 1);
}

#[test]
fn a_click_or_a_different_mouse_cannot_complete_a_previous_push() {
    for click in [false, true] {
        let mut rig = Rig::holding(5);
        for _ in 0..10 {
            assert_eq!(rig.moved(16, 10), 0);
        }
        if click {
            rig.input(Input::Down(Control::Button(1)));
            rig.input(Input::Up(Control::Button(1)));
            assert_eq!(rig.moved(16, 10), 0);
        } else {
            rig.now += Duration::from_millis(16);
            let out = rig.send(RouterIn::Injected {
                x: 2019,
                y: 550,
                dx: 10,
                dy: 0,
            });
            assert!(requests(&out).is_empty());
            assert_eq!(rig.moved(16, 10), 0);
        }
        assert!((0..11).any(|_| rig.moved(16, 10) == 1));
    }
}

#[test]
fn reconnect_or_return_local_requires_a_new_edge_push() {
    for reconnect in [true, false] {
        let mut rig = Rig::holding(5);
        for _ in 0..10 {
            assert_eq!(rig.moved(16, 10), 0);
        }
        if reconnect {
            rig.send(RouterIn::PeerOffline { peer: B });
            rig.send(RouterIn::PeerOnline {
                peer: B,
                params: shared_params(3),
            });
        } else {
            rig.send(RouterIn::Focus(FocusTarget::Local));
        }
        assert_eq!(rig.moved(16, 10), 0);
        assert!((0..11).any(|_| rig.moved(16, 10) == 1));
    }
}

#[test]
fn a_follower_cannot_reuse_local_motion_waiting_for_a_position_sample() {
    let mut rig = shared_rig();
    rig.input(Input::Motion { dx: 40, dy: 0 });
    let out = rig.send(RouterIn::Injected {
        x: 2019,
        y: 550,
        dx: -1,
        dy: 0,
    });
    assert!(requests(&out).is_empty());
    assert!(rig.r.is_local());
}
