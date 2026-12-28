use super::controller::bridge;
use super::*;
use crate::ports::ChordAction;
use crate::proto::{Message, LEASE_FAST_DEFAULT};
use crate::router::EdgeHold;
use crate::shared::{Belief, Shared};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::Receiver;

fn ok_ctx() -> GrantCtx {
    GrantCtx {
        session_ready: true,
        allow_control: true,
        allow_broadcast: false,
        purpose: LeasePurpose::Focus,
        sink_usable: true,
        local_monitor_count: 2,
        locked: false,
        takeover_pause: false,
        controlling_others: false,
        shared: false,
    }
}

#[test]
fn network_queue_bounds_each_peer_and_yields_to_local_commands() {
    let (tx, rx) = mpsc::channel();
    let q = RemoteQueue::new(tx.clone(), || 0usize);
    for n in 0..256 {
        assert!(q.push([1; 32], n));
    }
    assert!(!q.push([1; 32], 256));
    assert!(q.push([2; 32], 257));
    tx.send(42).unwrap();
    assert_eq!(rx.recv().unwrap(), 0);
    assert_eq!(q.pop(), 0);
    assert_eq!(rx.recv().unwrap(), 42);
    assert_eq!(rx.recv().unwrap(), 0);
    assert_eq!(q.pop(), 1);
}

#[test]
fn grant_policy_order_and_reasons() {
    assert_eq!(grant_policy(&ok_ctx()), Ok(()));
    let mut c = ok_ctx();
    c.allow_control = false;
    assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
    c = ok_ctx();
    c.locked = true;
    assert_eq!(grant_policy(&c), Err(DenyReason::Locked));
    c = ok_ctx();
    c.takeover_pause = true;
    assert_eq!(grant_policy(&c), Err(DenyReason::TakenOver));
    c = ok_ctx();
    c.controlling_others = true;
    assert_eq!(grant_policy(&c), Err(DenyReason::Busy));
    c = ok_ctx();
    c.sink_usable = false;
    assert_eq!(grant_policy(&c), Err(DenyReason::Unsupported));
    // `Follow` hanya untuk peer bersama.
    c = ok_ctx();
    c.purpose = LeasePurpose::Follow;
    assert_eq!(grant_policy(&c), Err(DenyReason::Unsupported));
    // Peer bersama: hanya kebijakan statis. "Sedang mengendalikan" dan jeda
    // ambil alih bukan urusan aktor; terkunci dan izin tetap menolak.
    c.shared = true;
    c.controlling_others = true;
    c.takeover_pause = true;
    assert_eq!(grant_policy(&c), Err(DenyReason::TakenOver));
    c.takeover_pause = false;
    assert_eq!(grant_policy(&c), Ok(()));
    c.purpose = LeasePurpose::Focus;
    assert_eq!(grant_policy(&c), Ok(()));
    c.locked = true;
    assert_eq!(grant_policy(&c), Err(DenyReason::Locked));
    c.allow_control = false;
    assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
    // Tanpa izin lebih dulu daripada terkunci (alasan pertama yang gagal).
    c = ok_ctx();
    c.allow_control = false;
    c.locked = true;
    assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
}

#[test]
fn broadcast_needs_both_permissions_and_a_valid_monitor() {
    let mut c = ok_ctx();
    c.purpose = LeasePurpose::Broadcast { monitor: 1 };
    assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
    c.allow_broadcast = true;
    assert_eq!(grant_policy(&c), Ok(()));
    c.purpose = LeasePurpose::Broadcast { monitor: 2 };
    assert_eq!(grant_policy(&c), Err(DenyReason::Unsupported));
}

#[test]
fn broadcast_wire_monitor_is_replaced_before_dispatch() {
    let wire = Input::MoveTo {
        monitor: BROADCAST_WIRE_MONITOR,
        x: 10,
        y: 20,
    };
    assert_eq!(
        resolve_broadcast_input(wire, Some(1), 2).unwrap(),
        Input::MoveTo {
            monitor: 1,
            x: 10,
            y: 20
        }
    );
    // Monitor terpilih hilang (daftar menyusut) -> galat -> lease berakhir.
    assert!(resolve_broadcast_input(wire, Some(1), 1).is_err());
    // 0xFFFF di lease Focus tidak sah.
    assert!(resolve_broadcast_input(wire, None, 4).is_err());
    // Indeks biasa lolos bila ada; selain MoveTo tidak disentuh.
    let plain = Input::MoveTo {
        monitor: 0,
        x: 1,
        y: 2,
    };
    assert_eq!(resolve_broadcast_input(plain, None, 1).unwrap(), plain);
    assert!(resolve_broadcast_input(plain, None, 0).is_err());
    let motion = Input::Motion { dx: 3, dy: 4 };
    assert_eq!(resolve_broadcast_input(motion, None, 0).unwrap(), motion);
}

#[test]
fn suppress_errors_map_to_force_reasons() {
    assert_eq!(
        force_reason_for_suppress_error(io::ErrorKind::PermissionDenied),
        ForceReason::SecureInput
    );
    assert_eq!(
        force_reason_for_suppress_error(io::ErrorKind::WouldBlock),
        ForceReason::SecureInput
    );
    assert_eq!(
        force_reason_for_suppress_error(io::ErrorKind::Other),
        ForceReason::TapTimeout
    );
}

#[test]
fn controlling_flag_covers_pending_requests() {
    assert!(!controlling_flag(&FocusView::Local, false));
    assert!(controlling_flag(&FocusView::Local, true));
    assert!(controlling_flag(&FocusView::Peer([1; 32]), false));
}

// ------------------------------------------------------------ rig serempak
//
// `Ctl` dan `Tgt` dijalankan serempak dengan jam manual (tanpa thread
// pengendali/tujuan); frame lease lewat `Mux` nyata di atas duplex dalam
// memori. Waktu hanya maju lewat `Rig::advance`.

use crate::control_session::Frame;
use crate::engine::Ev;
use crate::layout::{Availability, Monitor, MonitorId, Rect};
use crate::layout_doc::hexid;
use crate::lease::Control as Btn;
use crate::link::{Inbound, Mux, MuxConfig};
use crate::ports::SourceCaps;
use crate::testkit::net::nb_connection_pair;
use crate::testkit::ws12::{clip, wait_stalled, RawPeer};
use crate::testkit::{
    DuplexOpts, ManualClock, RecordingSink, ScriptedSource, SinkHandle, SourceHandle,
};

const HOST: DeviceId = [1; 32];
const B: DeviceId = [2; 32];
const C: DeviceId = [3; 32];
const KEY: Input = Input::Down(Btn::Key(4));
const KEY_UP: Input = Input::Up(Btn::Key(4));

/// `RecordingSink` bersemantik sink NYATA (macOS/Windows): `cleanup_pending`
/// = masih ada kontrol tertahan, `finish_cleanup` melepas semuanya. Dengan
/// bendera manual `RecordingSink` saja, sapuan saat lease aktif tak terlihat.
struct HeldSink {
    inner: RecordingSink,
    held: BTreeSet<Btn>,
}

impl HeldSink {
    fn new(inner: RecordingSink) -> HeldSink {
        HeldSink {
            inner,
            held: BTreeSet::new(),
        }
    }
}

impl InputSink for HeldSink {
    fn caps(&self) -> SinkCaps {
        self.inner.caps()
    }
    fn remote_input_status(&self) -> Option<RemoteInputStatus> {
        self.inner.remote_input_status()
    }
    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.inner.set_monitors(monitors)
    }
    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        self.inner.dispatch(input)?;
        match input {
            Input::Down(c) => drop(self.held.insert(c)),
            Input::Up(c) => drop(self.held.remove(&c)),
            _ => {}
        }
        Ok(())
    }
    fn unsupported_count(&self) -> u64 {
        self.inner.unsupported_count()
    }
    fn cleanup_pending(&self) -> bool {
        !self.held.is_empty() || self.inner.cleanup_pending()
    }
    fn finish_cleanup(&mut self) -> io::Result<()> {
        for c in std::mem::take(&mut self.held) {
            self.inner.dispatch(Input::Up(c))?;
        }
        self.inner.finish_cleanup()
    }
    fn pointer(&self) -> Option<(i32, i32)> {
        self.inner.pointer()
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

/// HOST | B | C berjejer.
fn layout_cmd() -> CtlCmd {
    let geometry = Geometry::new(vec![
        mon(HOST, "a0", 0, 0, 1920, 1080),
        mon(B, "b0", 1920, 0, 1920, 1080),
        mon(C, "c0", 3840, 0, 1280, 720),
    ])
    .unwrap();
    let mut peers = BTreeMap::new();
    peers.insert(B, vec![info("b0", 0, 0, 1920, 1080, true)]);
    peers.insert(C, vec![info("c0", 0, 0, 1280, 720, true)]);
    CtlCmd::LayoutApplied {
        geometry,
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: peers,
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// A scheduling gap in the capture bridge is not an acknowledgement. Drain
// the real channel at the current simulated time before advancing the clock.
fn await_capture(ctl: &mut Ctl, rx: &Receiver<CtlIn>, expected: Captured, now: Instant) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let msg = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e| panic!("waiting for {expected:?}: {e}"));
        let received = matches!(&msg, CtlIn::Captured { item, .. } if *item == expected);
        assert!(ctl.on_in(msg, now));
        if received {
            return;
        }
    }
}

struct Node {
    id: DeviceId,
    gen: u64,
    cmux: MuxHandle,
    crx: Receiver<Inbound>,
    tgt: Tgt,
    trx: Receiver<Inbound>,
    tev: Receiver<Ev>,
    sink: SinkHandle,
    /// Tujuan berhenti membalas dua arah (koneksi tetap terbuka).
    mute: bool,
    /// Tujuan menahan `LeaseRequest` (jawaban terlambat).
    hold: bool,
    held: Vec<LeasePurpose>,
    events: Vec<TargetEvent>,
    _tmux: MuxHandle,
}

struct Rig {
    ctl: Ctl,
    rx: Receiver<CtlIn>,
    cev: Receiver<Ev>,
    clock: ManualClock,
    src: SourceHandle,
    nodes: Vec<Node>,
    events: Vec<CtlEvent>,
    timings: Timings,
    controlling: Arc<AtomicBool>,
    /// Kanal thread tujuan milik `Ctl` rig ini: tidak pernah dikuras (rig
    /// ini tidak punya `Tgt` sendiri), jadi `EndShared` di sini habis waktu.
    _tgt_rx: Receiver<TgtIn>,
}

impl Rig {
    fn new(ids: &[DeviceId]) -> Rig {
        Self::with_caps(
            ids,
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
        )
    }

    fn with_caps(ids: &[DeviceId], caps: SourceCaps) -> Rig {
        Self::with_log(ids, caps, Default::default())
    }

    fn with_log(
        ids: &[DeviceId],
        caps: SourceCaps,
        log: crate::engine::diagnostics::Diagnostics,
    ) -> Rig {
        let clock = ManualClock::new();
        let (mut ev, cev) = EvTx::channel();
        ev.diagnostics = log;
        let (me, rx) = mpsc::channel();
        let (source, src) = ScriptedSource::pair(caps, Vec::new());
        let controlling = Arc::new(AtomicBool::new(false));
        let (tgt, _tgt_rx) = mpsc::channel();
        let mut ctl = Ctl::new(
            HOST,
            ev,
            me,
            tgt,
            controlling.clone(),
            None,
            Box::new(source),
            Chord::default(),
            None,
        );
        ctl.router.set_edge_hold(EdgeHold::NONE);
        let mut rig = Rig {
            ctl,
            rx,
            cev,
            clock,
            src,
            nodes: Vec::new(),
            events: Vec::new(),
            timings: Arc::default(),
            controlling,
            _tgt_rx,
        };
        rig.cmd(CtlCmd::SetController(true));
        rig.pump();
        assert!(
            rig.events
                .iter()
                .any(|e| matches!(e, CtlEvent::Source(SourceState::Started(_)))),
            "sumber tidak mulai: {:?}",
            rig.events
        );
        rig.cmd(layout_cmd());
        for (i, id) in ids.iter().enumerate() {
            rig.add_node(*id, i as u64 + 1);
        }
        rig.pump();
        rig
    }

    fn add_node(&mut self, id: DeviceId, gen: u64) {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let cfg = MuxConfig::for_route(RouteClass::Fast);
        let (cmux, crx) = Mux::spawn(p.client, cfg.clone()).unwrap();
        let (tmux, trx) = Mux::spawn(p.server, cfg).unwrap();
        let (tev_tx, tev) = EvTx::channel();
        let (sink, handle) = RecordingSink::pair();
        lock(&self.timings).insert(HOST, (gen, LEASE_FAST_DEFAULT));
        let mut tgt = Tgt::new(
            Box::new(HeldSink::new(sink)),
            vec![
                info("t0", 0, 0, 1920, 1080, true),
                info("t1", 1920, 0, 1920, 1080, false),
            ],
            tev_tx,
            None,
            self.timings.clone(),
            mpsc::channel().0,
        );
        tgt.on_in(
            TgtIn::Cmd(TgtCmd::PeerUp {
                peer: HOST,
                gen,
                mux: tmux.clone(),
            }),
            self.clock.now(),
        );
        self.cmd(CtlCmd::PeerUp(PeerUp {
            peer: id,
            gen,
            mux: cmux.clone(),
            class: RouteClass::Fast,
            timing: LEASE_FAST_DEFAULT,
            input_ready: true,
            pointer_absolute: true,
            swap_ctrl_cmd: false,
            broadcast_approved: true,
            monitors: Vec::new(),
            shared: false,
        }));
        self.nodes.push(Node {
            id,
            gen,
            cmux,
            crx,
            tgt,
            trx,
            tev,
            sink: handle,
            mute: false,
            hold: false,
            held: Vec::new(),
            events: Vec::new(),
            _tmux: tmux,
        });
    }

    fn node(&mut self, id: DeviceId) -> &mut Node {
        self.nodes.iter_mut().find(|n| n.id == id).unwrap()
    }

    fn cmd(&mut self, c: CtlCmd) {
        let now = self.clock.now();
        self.ctl.on_in(CtlIn::Cmd(c), now);
    }

    fn capture(&mut self, item: Captured) {
        self.src.emit(item);
        await_capture(&mut self.ctl, &self.rx, item, self.clock.now());
        self.pump();
    }

    fn emit(&mut self, input: Input) {
        self.capture(Captured::Input {
            input,
            at: Instant::now(),
        });
    }

    fn focus(&mut self, peer: DeviceId) {
        self.cmd(CtlCmd::Focus(FocusTarget::Peer(peer), None));
        self.pump();
    }

    fn advance(&mut self, by: Duration) {
        self.clock.advance(by);
        self.pump();
    }

    /// Probe the controller half of lifecycle admission. This rig has no
    /// local target worker, so the forwarded target ACK cannot arrive.
    fn controller_idle(&mut self) -> bool {
        let (ack, _) = mpsc::channel();
        self.cmd(CtlCmd::Fence {
            epoch: 1,
            until: self.clock.now() + ms(500),
            ack,
        });
        let idle = self.ctl.fence == Some(1);
        self.cmd(CtlCmd::Unfence(1));
        idle
    }

    fn collect(&mut self) {
        while let Ok(e) = self.cev.try_recv() {
            if let Ev::Ctl(c) = e {
                self.events.push(c);
            }
        }
        for n in &mut self.nodes {
            while let Ok(e) = n.tev.try_recv() {
                if let Ev::Ctl(CtlEvent::Target(t)) = e {
                    n.events.push(t);
                }
            }
        }
    }

    /// Ping is a FIFO barrier on the same high-priority lane as lease frames.
    /// Do not infer completion of a network round from a quiet wall clock.
    fn pump(&mut self) {
        let mut idle = 0;
        while idle < 2 {
            let now = self.clock.now();
            let mut progress = false;
            self.ctl.tick(now);
            for n in &mut self.nodes {
                n.tgt.tick(now);
            }
            if self.ctl.starting {
                let m = self
                    .rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("source acknowledgement");
                self.ctl.on_in(m, now);
                progress = true;
            }
            while let Ok(m) = self.rx.recv_timeout(ms(3)) {
                self.ctl.on_in(m, now);
                progress = true;
            }
            for n in &mut self.nodes {
                let marker = Message::Ping { n: 0x1234 };
                n._tmux
                    .send_msg(marker.clone())
                    .expect("send control barrier");
                loop {
                    let inb = n
                        .crx
                        .recv_timeout(Duration::from_secs(10))
                        .expect("receive control barrier");
                    if matches!(inb, Inbound::Msg(Message::Ping { n: 0x1234 })) {
                        break;
                    }
                    progress = true;
                    if n.mute {
                        // Tujuan bisu: tidak ada jawaban yang sampai ke pengendali.
                        continue;
                    }
                    let item = match inb {
                        Inbound::Frame(
                            f @ (Frame::Grant { .. } | Frame::Challenge { .. } | Frame::End { .. }),
                        ) => LeaseItem::Frame(f),
                        Inbound::Msg(
                            m @ (Message::LeaseDenied { .. } | Message::LeaseEnded { .. }),
                        ) => LeaseItem::Msg(m),
                        _ => continue,
                    };
                    self.ctl.on_in(
                        CtlIn::Lease {
                            peer: n.id,
                            gen: n.gen,
                            item,
                        },
                        now,
                    );
                }
                n.cmux.send_msg(marker).expect("send target barrier");
                loop {
                    let inb = n
                        .trx
                        .recv_timeout(Duration::from_secs(10))
                        .expect("receive target barrier");
                    if matches!(inb, Inbound::Msg(Message::Ping { n: 0x1234 })) {
                        break;
                    }
                    progress = true;
                    if n.mute {
                        continue;
                    }
                    match inb {
                        Inbound::Frame(
                            f @ (Frame::Response { .. } | Frame::Input { .. } | Frame::End { .. }),
                        ) => {
                            n.tgt.on_in(
                                TgtIn::Lease {
                                    peer: HOST,
                                    gen: n.gen,
                                    item: LeaseItem::Frame(f),
                                },
                                now,
                            );
                        }
                        Inbound::Msg(Message::LeaseRequest { purpose }) => {
                            if n.hold {
                                n.held.push(purpose);
                            } else {
                                n.tgt.on_in(
                                    TgtIn::Cmd(TgtCmd::Grant {
                                        peer: HOST,
                                        gen: n.gen,
                                        purpose,
                                        shared: false,
                                    }),
                                    now,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            self.collect();
            idle = if progress { 0 } else { idle + 1 };
        }
    }

    fn release_held(&mut self, id: DeviceId) {
        let now = self.clock.now();
        let n = self.node(id);
        for purpose in std::mem::take(&mut n.held) {
            n.tgt.on_in(
                TgtIn::Cmd(TgtCmd::Grant {
                    peer: HOST,
                    gen: n.gen,
                    purpose,
                    shared: false,
                }),
                now,
            );
        }
        self.pump();
    }

    fn focus_now(&self) -> FocusView {
        self.ctl.router.focus()
    }

    fn focus_events(&self) -> Vec<FocusView> {
        self.events
            .iter()
            .filter_map(|e| match e {
                CtlEvent::Focus(v) => Some(v.clone()),
                _ => None,
            })
            .collect()
    }

    fn outcomes(&self, outcome: LeaseOutcome) -> usize {
        self.events
            .iter()
            .filter(|e| matches!(e, CtlEvent::LeaseOutcome { outcome: o, .. } if *o == outcome))
            .count()
    }
}

/// Input yang diterima sink tujuan tanpa `MoveTo` penempatan kursor awal router.
fn got(h: &SinkHandle) -> Vec<Input> {
    h.inputs()
        .into_iter()
        .filter(|i| !matches!(i, Input::MoveTo { .. }))
        .collect()
}

fn ended_with(n: &Node, why: EndReason) -> bool {
    n.events
        .iter()
        .any(|e| matches!(e, TargetEvent::LeaseEnded { why: w, .. } if *w == why))
}

#[test]
fn portal_loss_returns_control_before_the_general_permission_poll() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).sink.set_remote_input(RemoteInputStatus::Ready);
    rig.focus(B);
    let button = Btn::Button(1);
    rig.emit(KEY);
    rig.advance(ms(60));
    rig.emit(Input::Down(button));
    // The session can close between reading its capabilities and reading
    // its status. Do not wait for the next two-second OS permission poll.
    rig.node(B).sink.set_remote_input(RemoteInputStatus::Failed);
    rig.advance(ms(50));
    let node = rig.node(B);
    assert!(ended_with(node, EndReason::Error));
    assert!(node.tgt.lease.active_id().is_none());
    let events = got(&node.sink);
    assert_eq!(events.len(), 4);
    assert_eq!(events[0..2], [KEY, Input::Down(button)]);
    assert!(events[2..].contains(&KEY_UP));
    assert!(events[2..].contains(&Input::Up(button)));
    assert!(!rig.controlling.load(Ordering::Acquire));
}

#[test]
fn portal_blocks_grants_with_stale_capabilities_until_authorized() {
    let mut rig = Rig::new(&[B]);
    let now = rig.clock.now();
    let n = rig.node(B);
    for shared in [false, true] {
        for status in [
            RemoteInputStatus::Starting,
            RemoteInputStatus::PermissionDenied,
            RemoteInputStatus::Failed,
            RemoteInputStatus::Paused,
            RemoteInputStatus::Unsupported,
        ] {
            n.sink.set_remote_input(status);
            n.tgt.on_in(
                TgtIn::Cmd(TgtCmd::Grant {
                    peer: HOST,
                    gen: n.gen,
                    purpose: LeasePurpose::Focus,
                    shared,
                }),
                now,
            );
            assert!(n.tgt.lease.active_id().is_none(), "{status:?}");
            assert!(n.tgt.shared.is_empty(), "{status:?}");
        }
    }
}

#[test]
fn portal_pause_retires_a_shared_lease_without_incoming_traffic() {
    let mut rig = Rig::new(&[B]);
    let now = rig.clock.now();
    let n = rig.node(B);
    n.sink.set_remote_input(RemoteInputStatus::Ready);
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::Grant {
            peer: HOST,
            gen: n.gen,
            purpose: LeasePurpose::Focus,
            shared: true,
        }),
        now,
    );
    assert!(n.tgt.shared.contains_key(&HOST));
    n.sink.set_remote_input(RemoteInputStatus::Paused);
    n.sink.set_caps(SinkCaps::default());
    n.tgt.tick(now + ms(110));
    assert!(n.tgt.shared.is_empty());
    rig.collect();
    assert!(ended_with(rig.node(B), EndReason::Error));
}

#[test]
fn portal_advice_only_follows_an_interrupted_mouse_button() {
    for (control, released_before_loss, expected) in [
        (Btn::Button(1), false, true),
        (Btn::Button(3), false, true),
        (Btn::Button(1), true, false),
        (Btn::Key(4), false, false),
    ] {
        let mut rig = Rig::new(&[B]);
        rig.node(B).sink.set_remote_input(RemoteInputStatus::Ready);
        rig.focus(B);
        rig.emit(Input::Down(control));
        if released_before_loss {
            rig.emit(Input::Up(control));
        }
        rig.node(B)
            .sink
            .set_remote_input(RemoteInputStatus::PermissionDenied);
        rig.advance(ms(100));
        rig.advance(ms(200));
        let ends = rig
            .node(B)
            .events
            .iter()
            .filter_map(|e| match e {
                TargetEvent::LeaseEnded {
                    interrupted_button, ..
                } => Some(*interrupted_button),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ends, [expected]);
    }
}

#[test]
fn portal_general_poll_also_detects_session_loss_with_stale_caps() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).sink.set_remote_input(RemoteInputStatus::Ready);
    rig.focus(B);
    rig.emit(Input::Down(Btn::Button(1)));
    let now = rig.clock.now();
    let n = rig.node(B);
    n.sink.set_remote_input(RemoteInputStatus::Failed);
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::PollSink(
            RecordingSink::new().caps(),
            Some(RemoteInputStatus::Ready),
        )),
        now,
    );
    assert!(n.tgt.lease.active_id().is_none());
    assert_eq!(
        got(&n.sink),
        [Input::Down(Btn::Button(1)), Input::Up(Btn::Button(1))]
    );
    rig.collect();
    assert!(matches!(
        rig.node(B).events.last(),
        Some(TargetEvent::LeaseEnded {
            why: EndReason::Error,
            interrupted_button: true,
            ..
        })
    ));
}

#[test]
fn portal_fresh_grant_never_replays_the_drag_or_its_recovery_notice() {
    let mut rig = Rig::new(&[B]);
    let now = rig.clock.now();
    let n = rig.node(B);
    let gen = n.gen;
    let grant = || {
        TgtIn::Cmd(TgtCmd::Grant {
            peer: HOST,
            gen,
            purpose: LeasePurpose::Focus,
            shared: false,
        })
    };
    n.sink.set_remote_input(RemoteInputStatus::Ready);
    n.tgt.on_in(grant(), now);
    let id = n.tgt.lease.active_id().unwrap();
    let button = Btn::Button(1);
    let press = |seq| TgtIn::Lease {
        peer: HOST,
        gen,
        item: LeaseItem::Frame(Frame::Input {
            id,
            seq,
            event: Input::Down(button),
        }),
    };
    n.tgt.on_in(press(0), now);
    n.sink.set_remote_input(RemoteInputStatus::Failed);
    n.tgt.tick(now + ms(100));
    assert!(n.tgt.lease.active_id().is_none());
    n.sink.set_remote_input(RemoteInputStatus::Ready);
    n.tgt.on_in(grant(), now + ms(130));
    let fresh = n.tgt.lease.active_id().unwrap();
    assert_ne!(id, fresh);
    n.tgt.on_in(press(1), now + ms(140));
    n.tgt.tick(now + ms(240));
    assert_eq!(n.tgt.lease.active_id(), Some(fresh));
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::End {
            why: EndReason::Released,
        }),
        now + ms(245),
    );
    assert_eq!(got(&n.sink), [Input::Down(button), Input::Up(button)]);
    rig.collect();
    let ends = rig
        .node(B)
        .events
        .iter()
        .filter_map(|e| match e {
            TargetEvent::LeaseEnded {
                interrupted_button, ..
            } => Some(*interrupted_button),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(ends, [true, false]);
}

#[test]
fn unlock_discards_queued_motion_and_forgotten_local_keys() {
    let mut rig = Rig::new(&[B]);
    let before = rig.clock.now();
    rig.capture(Captured::Input {
        input: KEY,
        at: before,
    });
    rig.cmd(CtlCmd::SetLocked(true));
    // The OS consumed the release while locked.
    rig.advance(ms(500));
    rig.cmd(CtlCmd::SetLocked(false));
    rig.capture(Captured::Input {
        input: Input::Motion { dx: 69, dy: 0 },
        at: before,
    });
    rig.capture(Captured::Pointer {
        x: 2019,
        y: 450,
        at: before,
    });
    assert!(rig.node(B).events.is_empty());
    rig.focus(B);
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
}

#[test]
fn locked_desktop_removes_screen_edges_and_restores_only_the_latest_layout() {
    let mut rig = Rig::with_caps(
        &[B],
        SourceCaps {
            pointer_observe: false,
            barriers: true,
        },
    );
    let (initial, edges) = rig.src.barrier_history().pop().unwrap();
    assert!(!edges.is_empty());
    rig.cmd(CtlCmd::SetLocked(true));
    let (paused, during_lock) = rig.src.barrier_history().pop().unwrap();
    assert_ne!(initial, paused);
    assert!(during_lock.is_empty());
    let since = rig.src.barrier_history().len();
    let mut layout = layout_cmd();
    if let CtlCmd::LayoutApplied { local_monitors, .. } = &mut layout {
        local_monitors[0].x -= 80;
    }
    rig.cmd(layout);
    rig.cmd(CtlCmd::SetLocked(true));
    assert!(rig.src.barrier_history()[since..]
        .iter()
        .all(|(_, list)| list.is_empty()));
    rig.cmd(CtlCmd::SetLocked(false));
    let (resumed, restored) = rig.src.barrier_history().pop().unwrap();
    assert_ne!(initial, resumed);
    assert_ne!(paused, resumed);
    assert_eq!(restored.len(), edges.len());
    for (next, old) in restored.iter().zip(&edges) {
        assert_eq!(next.x1, old.x1 - 80);
        assert_eq!(next.x2, old.x2 - 80);
    }
    assert!(rig.controller_idle());
    assert!(rig.node(B).events.is_empty());
}

#[test]
fn locked_barrier_activation_is_released_without_delayed_handoff() {
    let mut rig = Rig::with_caps(
        &[B],
        SourceCaps {
            pointer_observe: false,
            barriers: true,
        },
    );
    let (rev, edges) = rig.src.barrier_history().pop().unwrap();
    assert!(!edges.is_empty());
    rig.src.set_any_held(true);
    rig.cmd(CtlCmd::SetLocked(true));
    rig.src.arm_activation(rev, 25, 1, 2019, 500);
    assert_eq!(rig.src.fire(rev), 1);
    await_capture(
        &mut rig.ctl,
        &rig.rx,
        Captured::Activated {
            rev,
            activation: 25,
            barrier: 1,
            x: 2019,
            y: 500,
        },
        rig.clock.now(),
    );
    rig.pump();
    assert!(rig.src.releases().contains(&(Some(25), None)));
    assert_eq!(rig.src.current_activation(), None);
    rig.cmd(CtlCmd::SetLocked(false));
    rig.src.set_any_held(false);
    rig.emit(KEY_UP);
    assert!(rig.controller_idle());
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig.node(B).events.is_empty());
}

#[test]
fn stale_broadcast_end_cannot_evict_same_peer_in_new_attempt() {
    let mut rig = Rig::new(&[B]);
    let start = || CtlCmd::BroadcastStart {
        members: vec![(B, 0)],
        mode: Mode::Both,
    };
    rig.cmd(start());
    rig.pump();
    rig.cmd(CtlCmd::BroadcastStop);
    let old @ (id, (req, _)) = rig.ctl.peers[&B].ending.unwrap();
    rig.pump();
    rig.cmd(start());
    rig.pump();
    let gen = rig.ctl.peers[&B].gen;
    assert_ne!(rig.ctl.peers[&B].cur.unwrap().0, req);
    // Simulate a delayed end on the same transport generation.
    rig.ctl.peers.get_mut(&B).unwrap().ending = Some(old);
    rig.events.clear();
    rig.ctl.on_in(
        CtlIn::Lease {
            peer: B,
            gen,
            item: LeaseItem::Msg(Message::LeaseEnded {
                id,
                why: EndReason::Locked,
            }),
        },
        rig.clock.now(),
    );
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![B] });
    assert!(rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::LeaseOutcome {
        peer: B, req: ended, outcome: LeaseOutcome::Ended(EndReason::Locked), quiet: true, ..
    } if *ended == req)));
}

#[test]
fn release_recovery_blocks_routing_and_lifecycle_until_adapter_ack() {
    let mut rig = Rig::new(&[B, C]);
    rig.focus(B);
    rig.src.reject_release(true);
    rig.cmd(CtlCmd::ReturnLocal);
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Suppress));
    assert!(rig.controlling.load(Ordering::Acquire));
    assert!(!rig.controller_idle());
    assert!(rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Source(SourceState::Recovering))));

    rig.focus(C);
    rig.cmd(CtlCmd::BroadcastStart {
        members: vec![(C, 0)],
        mode: Mode::Both,
    });
    rig.emit(KEY);
    rig.emit(KEY_UP);
    assert!(rig.node(C).events.is_empty());
    assert_eq!(rig.focus_now(), FocusView::Local);

    rig.src.reject_release(false);
    rig.advance(RELEASE_RETRY);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert_eq!(rig.src.start_count(), 1);
    assert!(rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Source(SourceState::Recovered))));
    assert!(!rig.controlling.load(Ordering::Acquire));
    assert!(rig.controller_idle());
    rig.focus(C);
    assert_eq!(rig.focus_now(), FocusView::Peer(C));
    assert!(
        got(&rig.node(C).sink).is_empty(),
        "input during recovery must be discarded"
    );
    rig.cmd(CtlCmd::ReturnLocal);
    rig.pump();
    assert!(rig.controller_idle());
}

#[test]
fn persistent_release_failure_restarts_capture_once_and_confirms_observe() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.src.reject_release(true);
    rig.cmd(CtlCmd::ReturnLocal);
    rig.pump();
    for _ in 0..CAPTURE_RELEASE_RETRIES {
        assert!(!rig.controller_idle());
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Suppress));
        rig.advance(RELEASE_RETRY);
    }
    assert_eq!(rig.src.start_count(), 2);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert!(rig.controller_idle());
    rig.advance(ms(2000));
    assert_eq!(rig.src.start_count(), 2);
}

#[test]
fn disable_during_release_recovery_stops_capture_before_admitting_lifecycle() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.src.reject_release(true);
    rig.src.reject_observe(true);
    rig.cmd(CtlCmd::ReturnLocal);
    rig.pump();
    assert!(!rig.controller_idle());
    rig.cmd(CtlCmd::SetController(false));
    rig.pump();
    assert!(rig.src.is_stopped());
    assert!(rig.ctl.source_workers.is_empty());
    assert!(rig.controller_idle());
    rig.advance(ms(1000));
    assert_eq!(rig.src.start_count(), 1);
    assert!(!rig.controlling.load(Ordering::Acquire));
}

#[test]
fn unexpected_stop_during_release_recovery_restarts_before_admitting_lifecycle() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.src.reject_release(true);
    rig.cmd(CtlCmd::ReturnLocal);
    rig.pump();
    assert!(!rig.controller_idle());
    rig.capture(Captured::Stopped(StopReason::Fatal));
    assert_eq!(rig.src.start_count(), 2);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert!(rig.controller_idle());
    rig.advance(ms(1000));
    assert_eq!(rig.src.start_count(), 2);
}

#[test]
fn unconfirmed_replacement_capture_stays_blocked_without_a_restart_loop() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.src.reject_release(true);
    rig.src.reject_observe(true);
    rig.cmd(CtlCmd::ReturnLocal);
    rig.pump();
    for _ in 0..CAPTURE_RELEASE_RETRIES {
        rig.advance(RELEASE_RETRY);
    }
    rig.advance(ms(5000));
    assert_eq!(rig.src.start_count(), 2);
    assert!(rig.src.is_stopped());
    assert!(!rig.controller_idle());
    rig.focus(B);
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Source(SourceState::StartFailed(_)))));
    rig.src.reject_observe(false);
    rig.cmd(CtlCmd::RestartSource);
    rig.pump();
    assert_eq!(rig.src.start_count(), 3);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert!(rig.controller_idle());
}

#[test]
fn a_replaced_display_leaves_the_waiting_list_even_before_a_grant() {
    let mut rig = Rig::new(&[B, C]);
    rig.node(B).hold = true;
    rig.cmd(CtlCmd::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    });
    rig.pump();
    let attempt = rig.ctl.broadcast_attempt.unwrap();
    let mut layout = layout_cmd();
    if let CtlCmd::LayoutApplied { peer_monitors, .. } = &mut layout {
        peer_monitors.get_mut(&B).unwrap()[0].id = "other".into();
    }
    rig.cmd(layout);
    rig.pump();
    rig.release_held(B);
    rig.emit(KEY);
    assert!(got(&rig.node(B).sink).is_empty());
    assert_eq!(got(&rig.node(C).sink), [KEY]);
    assert_eq!(
        rig.events
            .iter()
            .filter_map(|event| match event {
                CtlEvent::BroadcastRemoved { attempt, peer } => Some((*attempt, *peer)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [(attempt, B)]
    );
}

#[test]
fn broadcast_without_a_first_grant_ends_on_stop_or_timeout_and_ignores_late_grant() {
    for stop in [true, false] {
        let mut rig = Rig::new(&[B, C]);
        rig.node(B).hold = true;
        let start = |p| CtlCmd::BroadcastStart {
            members: vec![(p, 0)],
            mode: Mode::Both,
        };
        rig.cmd(start(B));
        rig.pump();
        assert_eq!(rig.node(B).held.len(), 1);
        assert!(!rig.controller_idle());
        let first = rig.ctl.broadcast_attempt.unwrap();
        if stop {
            rig.cmd(CtlCmd::BroadcastStop);
            rig.pump();
        } else {
            rig.advance(LEASE_FAST_DEFAULT.2);
        }
        assert!(rig.focus_events().is_empty());
        assert!(rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::BroadcastEnded(id) if *id == first)));
        assert!(rig.controller_idle());
        rig.cmd(start(C));
        rig.pump();
        let second = rig.ctl.broadcast_attempt.unwrap();
        assert_ne!(first, second);
        rig.release_held(B);
        assert_eq!(rig.ctl.broadcast_attempt, Some(second));
        assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![C] });
        // The synthetic timeout can put the rig clock ahead of the
        // adapter's real ACK time. This key belongs to the second lease.
        rig.capture(Captured::Input {
            input: KEY,
            at: rig.clock.now().max(Instant::now()),
        });
        assert!(got(&rig.node(B).sink).is_empty());
        assert_eq!(got(&rig.node(C).sink), vec![KEY]);
    }
}

#[test]
fn tagged_focus_finishes_on_rejection_grant_or_cancellation_only() {
    let mut rig = Rig::new(&[B]);
    let request = |p, id| CtlCmd::Focus(FocusTarget::Peer(p), Some(id));
    let finished = |r: &Rig| {
        r.events
            .iter()
            .filter_map(|ev| match ev {
                CtlEvent::FocusRequestFinished(id) => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    rig.cmd(request(C, 1)); // offline
    rig.pump();
    assert_eq!(finished(&rig), [1]);
    rig.node(B).hold = true;
    rig.cmd(request(B, 2));
    rig.pump();
    assert_eq!(finished(&rig), [1]);
    rig.cmd(request(B, 3)); // Busy, never inherits request 2's grant
    rig.pump();
    assert_eq!(finished(&rig), [1, 3]);
    rig.cmd(request(C, 4)); // Busy for a different peer also preserves request 2
    rig.pump();
    assert_eq!(finished(&rig), [1, 3, 4]);
    rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
    rig.pump();
    assert_eq!(finished(&rig), [1, 3, 4, 2]);
    rig.release_held(B);
    assert_eq!(rig.focus_now(), FocusView::Local);
    rig.node(B).hold = false;
    rig.cmd(request(B, 5));
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
    assert_eq!(finished(&rig), [1, 3, 4, 2, 5]);
    rig.cmd(CtlCmd::BroadcastStop);
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
}

#[test]
fn focus_moves_a_b_c_without_waiting_for_the_lease_lifetime() {
    let mut rig = Rig::new(&[B, C]);
    rig.focus(B);
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
    assert!(rig.controlling.load(Ordering::Acquire));
    rig.emit(KEY);
    assert_eq!(got(&rig.node(B).sink), vec![KEY]);

    // B -> C: tuts di B dilepas, `LeaseEnded { Released }` B menggantikan
    // penantian masa lease terburuk (jam manual tidak maju sama sekali).
    rig.focus(C);
    assert_eq!(rig.focus_now(), FocusView::Peer(C));
    assert_eq!(rig.clock.elapsed(), Duration::ZERO);
    assert_eq!(got(&rig.node(B).sink), vec![KEY, KEY_UP]);
    assert!(ended_with(rig.node(B), EndReason::Released));

    let key5 = Input::Down(Btn::Key(5));
    rig.emit(key5);
    assert_eq!(got(&rig.node(C).sink), vec![key5]);
    assert_eq!(got(&rig.node(B).sink).len(), 2);

    rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert_eq!(got(&rig.node(C).sink), vec![key5, Input::Up(Btn::Key(5))]);
    assert!(ended_with(rig.node(C), EndReason::Released));
    assert!(!rig.controlling.load(Ordering::Acquire));
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
}

#[test]
fn controller_silence_releases_target_keys_and_returns_local_within_two_seconds() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.emit(KEY);
    assert_eq!(got(&rig.node(B).sink), vec![KEY]);
    // Tujuan berhenti membalas dengan koneksi terbuka.
    rig.node(B).mute = true;
    let mut waited = Duration::ZERO;
    while rig.focus_now() != FocusView::Local && waited < ms(2000) {
        rig.advance(ms(50));
        waited += ms(50);
    }
    assert_eq!(rig.focus_now(), FocusView::Local, "tidak kembali lokal");
    assert!(waited <= ms(1000), "kembali lokal terlalu lama: {waited:?}");
    assert!(rig.outcomes(LeaseOutcome::Expired) >= 1);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert!(!rig.controlling.load(Ordering::Acquire));
    // Sisi tujuan (tidak membalas tetapi tenggat lokalnya jalan): tuts dilepas.
    rig.advance(ms(1000));
    assert_eq!(got(&rig.node(B).sink), vec![KEY, KEY_UP]);
    assert!(ended_with(rig.node(B), EndReason::Expired));
}

#[test]
fn mux_overflow_returns_local_and_reports_link_fault() {
    let mut rig = Rig::new(&[]);
    // Tautan macet (lawan tidak membaca) dan antrean tinggi sempit.
    let p = nb_connection_pair(DuplexOpts {
        capacity: 4096,
        ..DuplexOpts::default()
    })
    .unwrap();
    let mut cfg = MuxConfig::for_route(RouteClass::Fast);
    cfg.high_queue = 4;
    let (cmux, _crx) = Mux::spawn(p.client, cfg).unwrap();
    let _raw = RawPeer::new(p.server);
    cmux.send_msg(clip(1, 100_000)).unwrap();
    assert!(wait_stalled(&p.handle, ms(60), Duration::from_secs(10)));
    rig.cmd(CtlCmd::PeerUp(PeerUp {
        peer: B,
        gen: 1,
        mux: cmux,
        class: RouteClass::Fast,
        timing: LEASE_FAST_DEFAULT,
        input_ready: true,
        pointer_absolute: true,
        swap_ctrl_cmd: false,
        broadcast_approved: true,
        monitors: Vec::new(),
        shared: false,
    }));
    rig.focus(B);
    let now = rig.clock.now();
    rig.ctl.on_in(
        CtlIn::Lease {
            peer: B,
            gen: 1,
            item: LeaseItem::Frame(Frame::Grant { id: [9; 16] }),
        },
        now,
    );
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
    for i in 0..8u16 {
        let key = Btn::Key(10 + i);
        rig.emit(Input::Down(key));
        rig.emit(Input::Up(key));
        if rig.focus_now() == FocusView::Local {
            break;
        }
    }
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig.events.iter().any(|e| matches!(
        e,
        CtlEvent::LinkFault {
            fault: LinkFault::Overflow,
            ..
        }
    )));
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert!(!rig.controlling.load(Ordering::Acquire));
}

#[test]
fn late_grant_after_timeout_produces_no_suppress_and_no_input() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).hold = true;
    rig.focus(B);
    assert_eq!(rig.focus_now(), FocusView::Local);
    // Tenggat grant (500 ms) lewat: permintaan kedaluwarsa-tertunda.
    rig.advance(ms(520));
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig.outcomes(LeaseOutcome::Expired) >= 1);
    // Tujuan akhirnya menjawab: `Grant` terlambat dijawab `End`.
    rig.release_held(B);
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
    rig.emit(KEY);
    assert!(got(&rig.node(B).sink).is_empty());
    assert!(ended_with(rig.node(B), EndReason::Released));
    assert_eq!(rig.outcomes(LeaseOutcome::Granted), 0);
    assert!(!rig.controlling.load(Ordering::Acquire));
}

#[test]
fn target_ignores_old_and_foreign_frames_after_the_lease_ended() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    let old = rig.node(B).tgt.lease.active_id().expect("lease aktif");
    rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
    rig.pump();
    let n = rig.node(B);
    assert!(n.tgt.lease.active_id().is_none());
    let before = n.sink.inputs().len();
    let now = rig.clock.now();
    let n = rig.node(B);
    let stale = Frame::Input {
        id: old,
        seq: 999,
        event: Input::Down(Btn::Key(9)),
    };
    n.tgt.on_in(
        TgtIn::Lease {
            peer: HOST,
            gen: n.gen,
            item: LeaseItem::Frame(stale),
        },
        now,
    );
    assert_eq!(n.sink.inputs().len(), before);
    // Lease baru: frame dari generasi koneksi lain ditolak.
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::Grant {
            peer: HOST,
            gen: n.gen,
            purpose: LeasePurpose::Focus,
            shared: false,
        }),
        now,
    );
    let id = n.tgt.lease.active_id().unwrap();
    n.tgt.on_in(
        TgtIn::Lease {
            peer: HOST,
            gen: n.gen + 1,
            item: LeaseItem::Frame(Frame::Input {
                id,
                seq: 0,
                event: Input::Down(Btn::Key(9)),
            }),
        },
        now,
    );
    assert_eq!(n.sink.inputs().len(), before);
}

#[test]
fn target_replaces_0xffff_with_the_broadcast_monitor_before_dispatch() {
    let mut rig = Rig::new(&[B]);
    let now = rig.clock.now();
    let n = rig.node(B);
    let gen = n.gen;
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::Grant {
            peer: HOST,
            gen,
            purpose: LeasePurpose::Broadcast { monitor: 1 },
            shared: false,
        }),
        now,
    );
    let id = n.tgt.lease.active_id().expect("lease Broadcast aktif");
    let send = |tgt: &mut Tgt, seq: u64, event: Input| {
        tgt.on_in(
            TgtIn::Lease {
                peer: HOST,
                gen,
                item: LeaseItem::Frame(Frame::Input { id, seq, event }),
            },
            now,
        );
    };
    send(
        &mut n.tgt,
        0,
        Input::MoveTo {
            monitor: BROADCAST_WIRE_MONITOR,
            x: 5,
            y: 6,
        },
    );
    send(&mut n.tgt, 1, KEY);
    assert_eq!(
        n.sink.inputs(),
        vec![
            Input::MoveTo {
                monitor: 1,
                x: 5,
                y: 6
            },
            KEY
        ]
    );
    // Geometri berubah dengan id yang sama: lease bertahan, daftar baru dipasang.
    let before = n.sink.inputs().len();
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::MonitorsChanged(vec![
            info("t0", 0, 0, 2560, 1440, true),
            info("t1", 2560, 0, 1280, 720, false),
        ])),
        now,
    );
    assert_eq!(n.tgt.lease.active_id(), Some(id));
    assert_eq!(n.sink.inputs().len(), before, "tuts tidak dilepas");
    assert_eq!(
        n.sink.last_monitors().map(|m| (m.len(), m[0].w, m[1].x)),
        Some((2, 2560, 2560))
    );
    // Daftar id berubah: lease berakhir, tuts dilepas, daftar baru dipasang.
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::MonitorsChanged(vec![info(
            "t0", 0, 0, 1920, 1080, true,
        )])),
        now,
    );
    assert_eq!(n.sink.inputs().last(), Some(&KEY_UP));
    assert_eq!(n.sink.last_monitors().map(|m| m.len()), Some(1));
    rig.collect();
    assert!(ended_with(rig.node(B), EndReason::MonitorsChanged));
}

#[test]
fn target_ends_on_lock_and_when_0xffff_arrives_outside_broadcast() {
    let mut rig = Rig::new(&[B]);
    let now = rig.clock.now();
    let n = rig.node(B);
    let gen = n.gen;
    let grant = |tgt: &mut Tgt| {
        tgt.on_in(
            TgtIn::Cmd(TgtCmd::Grant {
                peer: HOST,
                gen,
                purpose: LeasePurpose::Focus,
                shared: false,
            }),
            now,
        );
        tgt.lease.active_id().expect("lease aktif")
    };
    // Kunci layar.
    let id = grant(&mut n.tgt);
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::End {
            why: EndReason::Locked,
        }),
        now,
    );
    assert!(n.tgt.lease.active_id().is_none());
    // Lease Focus menerima 0xFFFF: galat apply -> lease berakhir `Error`.
    let id2 = grant(&mut n.tgt);
    assert_ne!(id, id2);
    n.tgt.on_in(
        TgtIn::Lease {
            peer: HOST,
            gen,
            item: LeaseItem::Frame(Frame::Input {
                id: id2,
                seq: 0,
                event: Input::MoveTo {
                    monitor: BROADCAST_WIRE_MONITOR,
                    x: 0,
                    y: 0,
                },
            }),
        },
        now,
    );
    assert!(n.tgt.lease.active_id().is_none());
    assert!(n.sink.inputs().is_empty());
    rig.collect();
    let n = rig.node(B);
    assert!(ended_with(n, EndReason::Locked));
    assert!(ended_with(n, EndReason::Error));
    assert!(n
        .events
        .iter()
        .any(|e| matches!(e, TargetEvent::ApplyFailed(_))));
}

#[test]
fn busy_request_cannot_change_which_lease_broadcast_revocation_releases() {
    let broadcast = LeasePurpose::Broadcast { monitor: 0 };
    for (active, rejected) in [
        (broadcast, LeasePurpose::Focus),
        (LeasePurpose::Focus, broadcast),
    ] {
        let mut rig = Rig::new(&[B, C]);
        let now = rig.clock.now();
        let other = rig.node(C)._tmux.clone();
        let n = rig.node(B);
        n.tgt.on_in(
            TgtIn::Cmd(TgtCmd::PeerUp {
                peer: C,
                gen: 2,
                mux: other,
            }),
            now,
        );
        let grant = |peer, gen, purpose| {
            TgtIn::Cmd(TgtCmd::Grant {
                peer,
                gen,
                purpose,
                shared: false,
            })
        };
        n.tgt.on_in(grant(HOST, n.gen, active), now);
        let id = n.tgt.lease.active_id().unwrap();
        n.tgt.on_in(
            TgtIn::Lease {
                peer: HOST,
                gen: n.gen,
                item: LeaseItem::Frame(Frame::Input {
                    id,
                    seq: 0,
                    event: KEY,
                }),
            },
            now,
        );
        n.tgt.on_in(grant(C, 2, rejected), now);
        assert_eq!(n.tgt.lease.active_id(), Some(id));
        n.tgt
            .on_in(TgtIn::Cmd(TgtCmd::EndBroadcast { peer: HOST }), now);
        if active == broadcast {
            assert!(n.tgt.lease.active_id().is_none());
            assert_eq!(n.sink.inputs(), [KEY, KEY_UP]);
            rig.collect();
            assert!(ended_with(rig.node(B), EndReason::Revoked));
        } else {
            assert_eq!(n.tgt.lease.active_id(), Some(id));
            assert_eq!(n.sink.inputs(), [KEY]);
        }
    }
}

#[test]
fn broadcast_failed_member_is_dropped_and_the_rest_continue_until_return_local() {
    let mut rig = Rig::new(&[B, C]);
    // C tidak pernah menjawab permintaan lease.
    rig.node(C).hold = true;
    rig.cmd(CtlCmd::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    });
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![B] });
    rig.emit(KEY);
    assert_eq!(got(&rig.node(B).sink), vec![KEY]);
    assert!(got(&rig.node(C).sink).is_empty());

    // C kedaluwarsa (tenggat grant) tanpa menahan B.
    rig.advance(ms(520));
    assert!(rig.outcomes(LeaseOutcome::Expired) >= 1);
    rig.emit(KEY_UP);
    assert_eq!(got(&rig.node(B).sink), vec![KEY, KEY_UP]);
    assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![B] });

    // Chord ReturnLocal: akhiri Broadcast, kembali lokal, `Up` terakhir terkirim.
    let key5 = Input::Down(Btn::Key(5));
    rig.emit(key5);
    rig.capture(Captured::Chord(ChordAction::ReturnLocal));
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert_eq!(
        got(&rig.node(B).sink),
        vec![KEY, KEY_UP, key5, Input::Up(Btn::Key(5))]
    );
    assert!(ended_with(rig.node(B), EndReason::Released));
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    // Permintaan C yang tak terjawab masih tertunda (H5) hingga ditutup 1,5 s
    // sejak habis waktu: koneksi C diminta dial ulang.
    assert!(rig.controlling.load(Ordering::Acquire));
    for _ in 0..16 {
        rig.advance(ms(100));
    }
    assert!(rig.events.iter().any(|e| matches!(
        e,
        CtlEvent::LinkFault { peer, fault: LinkFault::Redial, .. } if *peer == C
    )));
    assert!(!rig.controlling.load(Ordering::Acquire));
}

#[test]
fn ws4_rejected_suppress_forces_local_and_ends_the_lease() {
    let mut rig = Rig::new(&[B]);
    rig.src.reject_suppress(true);
    rig.focus(B);
    assert!(!rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(_)))));
    assert!(rig.node(B).sink.inputs().is_empty());
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(ended_with(rig.node(B), EndReason::Released));
    rig.emit(KEY);
    assert!(got(&rig.node(B).sink).is_empty());
    assert!(!rig.controlling.load(Ordering::Acquire));
}

#[test]
fn ws4_local_down_during_handoff_and_remote_up_after_release() {
    for control in [Btn::Key(0xe0), Btn::Button(1)] {
        let mut rig = Rig::new(&[B]);
        rig.src.down_before_ack(control);
        rig.focus(B);
        assert!(ended_with(rig.node(B), EndReason::Released));
        rig.emit(Input::Up(control));
        assert!(rig.node(B).sink.inputs().is_empty());
        rig.focus(B);
        rig.emit(Input::Down(control));
        rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
        rig.emit(Input::Up(control));
        assert_eq!(
            got(&rig.node(B).sink),
            [Input::Down(control), Input::Up(control)]
        );
    }
}

#[test]
fn ws4_queued_local_pair_and_first_remote_down_share_one_ack() {
    for broadcast in [false, true] {
        let mut rig = Rig::new(&[B]);
        let key = Btn::Button(1);
        rig.src.inputs_at_switch(key);
        if broadcast {
            rig.cmd(CtlCmd::BroadcastStart {
                members: vec![(B, 0)],
                mode: Mode::Both,
            });
            rig.pump();
        } else {
            rig.focus(B);
        }
        assert_eq!(got(&rig.node(B).sink), [Input::Down(key)]);
        rig.emit(Input::Up(key));
        assert_eq!(got(&rig.node(B).sink), [Input::Down(key), Input::Up(key)]);
    }
}

#[test]
fn ws4_park_failure_after_suppress_aborts_entry_and_releases() {
    let mut rig = Rig::new(&[B]);
    rig.src.reject_park(true);
    for x in [1900, 2018, 2019] {
        rig.src.emit(Captured::Pointer {
            x,
            y: 450,
            at: Instant::now(),
        });
    }
    rig.emit(Input::Motion { dx: 5, dy: 0 });
    assert!(rig.src.modes().contains(&CaptureMode::Suppress));
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    assert!(rig.node(B).sink.inputs().is_empty());
    assert!(ended_with(rig.node(B), EndReason::Released));
    assert!(!rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(_)))));
}

#[test]
fn ws4_broadcast_failed_capture_keeps_all_cleanup() {
    let mut rig = Rig::new(&[B, C]);
    rig.src.reject_suppress(true);
    rig.cmd(CtlCmd::BroadcastStart {
        members: vec![(B, 0), (C, 0)],
        mode: Mode::Both,
    });
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig.ctl.members.is_empty());
    assert!(!rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Focus(FocusView::Broadcast { .. }))));
    for peer in [B, C] {
        assert!(ended_with(rig.node(peer), EndReason::Released));
        assert!(rig.node(peer).sink.inputs().is_empty());
    }
}

#[test]
fn cancelling_pending_focus_allows_immediate_retry_without_accepting_the_old_grant() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).hold = true;
    rig.focus(B);
    assert_eq!(rig.node(B).held, [LeasePurpose::Focus]);
    assert!(!rig.controller_idle());
    rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
    assert!(rig.controller_idle());

    // The first grant is still in flight when the user tries again.
    rig.focus(B);
    assert!(!rig.controller_idle());
    rig.release_held(B);
    assert!(ended_with(rig.node(B), EndReason::Released));
    assert_eq!(rig.node(B).held, [LeasePurpose::Focus]);
    assert!(rig.node(B).sink.inputs().is_empty());
    assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
    assert_eq!(rig.outcomes(LeaseOutcome::Granted), 0);
    rig.release_held(B);
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
    assert_eq!(rig.outcomes(LeaseOutcome::Granted), 1);
}

#[test]
fn abandoned_focus_retry_cannot_start_after_the_router_deadline() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).hold = true;
    rig.focus(B);
    rig.advance(LEASE_FAST_DEFAULT.2);
    rig.focus(B);
    assert!(!rig.controller_idle());
    rig.advance(LEASE_FAST_DEFAULT.2);
    assert!(rig.controller_idle());
    rig.release_held(B);
    assert!(rig.node(B).held.is_empty());
    assert!(rig.node(B).sink.inputs().is_empty());
    assert!(rig.controller_idle());
}

#[test]
fn losing_a_grant_while_waiting_for_key_up_does_not_block_restart() {
    for disconnect in [true, false] {
        let mut rig = Rig::new(&[B]);
        rig.node(B).hold = true;
        rig.focus(B);
        rig.emit(KEY);
        rig.release_held(B);
        assert_eq!(rig.outcomes(LeaseOutcome::Granted), 1);
        assert!(!rig.controller_idle());
        if disconnect {
            rig.cmd(CtlCmd::PeerDown { peer: B, gen: 1 });
        } else {
            let now = rig.clock.now();
            rig.node(B).tgt.on_in(
                TgtIn::Cmd(TgtCmd::End {
                    why: EndReason::Revoked,
                }),
                now,
            );
            rig.pump();
        }
        rig.emit(KEY_UP);
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig.controller_idle());
        assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
        assert!(rig.node(B).sink.inputs().is_empty());
        assert!(!rig.events.iter().any(|e| matches!(
            e,
            CtlEvent::Unavailable {
                reason: UnavailableReason::Held,
                ..
            }
        )));
    }
}

#[test]
fn granted_switch_failed_by_deadline_tells_the_actor_why() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).hold = true;
    rig.focus(B);
    // Tuts ditekan selagi permintaan berjalan, lalu `Granted` tiba: router menunggu
    // tuts dilepas hingga tenggat.
    rig.emit(KEY);
    rig.release_held(B);
    assert_eq!(rig.focus_now(), FocusView::Local);
    rig.advance(ms(520));
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig.events.iter().any(|e| matches!(
        e,
        CtlEvent::Unavailable {
            action: UnavailableAction::Focus(FocusTarget::Peer(p)),
            reason: UnavailableReason::Held,
        } if *p == B
    )));
    assert!(ended_with(rig.node(B), EndReason::Released));
    assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
}

#[test]
fn peer_down_before_the_grant_tells_the_actor_the_device_is_offline() {
    let mut rig = Rig::new(&[B]);
    rig.node(B).hold = true;
    rig.focus(B);
    assert_eq!(rig.outcomes(LeaseOutcome::Granted), 0);
    rig.cmd(CtlCmd::PeerDown { peer: B, gen: 1 });
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(rig.events.iter().any(|e| matches!(
        e,
        CtlEvent::Unavailable {
            action: UnavailableAction::Focus(FocusTarget::Peer(p)),
            reason: UnavailableReason::PeerOffline,
        } if *p == B
    )));
    assert!(rig.controller_idle());
}

#[test]
fn peer_down_returns_local_and_drops_the_connection() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.cmd(CtlCmd::PeerDown { peer: B, gen: 1 });
    rig.pump();
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    // Fokus ke peer yang hilang ditolak.
    rig.focus(B);
    assert!(rig.events.iter().any(|e| matches!(
        e,
        CtlEvent::Unavailable {
            reason: UnavailableReason::PeerOffline,
            ..
        }
    )));
}

/// `SetShared` diteruskan ke sumber saat berubah dan setelah tiap `start`;
/// `Holder` dari peer yang bukan peer bersama diabaikan.
#[test]
fn set_shared_reaches_the_source_and_holder_is_ignored() {
    let mut rig = Rig::new(&[B]);
    assert_eq!(rig.src.hide_cursor_calls(), [false]);
    rig.cmd(CtlCmd::SetShared(true));
    rig.cmd(CtlCmd::SetShared(true));
    assert_eq!(rig.src.hide_cursor_calls(), [false, true]);
    rig.cmd(CtlCmd::SetController(false));
    rig.cmd(CtlCmd::SetController(true));
    rig.pump();
    assert_eq!(rig.src.hide_cursor_calls(), [false, true, true]);
    rig.cmd(CtlCmd::SetShared(false));
    assert_eq!(rig.src.hide_cursor_calls(), [false, true, true, false]);

    rig.focus(B);
    let before = rig.events.len();
    let now = rig.clock.now();
    rig.ctl.on_in(
        CtlIn::Lease {
            peer: B,
            gen: 1,
            item: LeaseItem::Msg(Message::Holder {
                holder: Some(B),
                epoch: 7,
            }),
        },
        now,
    );
    rig.pump();
    assert_eq!(rig.events.len(), before);
    assert_eq!(rig.focus_now(), FocusView::Peer(B));
}

#[test]
fn latency_log_writes_counters_without_input_content() {
    let path = std::env::temp_dir().join(format!("tetituts-lat-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let log = LatencyLog::open(&path).unwrap();
    log.record(Some([0xab; 16]), LatencyEvent::Granted, 7);
    log.record(None, LatencyEvent::FocusLocal, 0);
    // Catatan jalur panas juga terbaca seketika: tanpa flush selang/idle.
    log.record(None, LatencyEvent::InputIn, 1);
    log.record(Some([0xcd; 16]), LatencyEvent::Dispatched, 2);
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].ends_with(&format!("{} granted 7", "ab".repeat(16))));
    assert!(lines[1].ends_with(" - focus_local 0"));
    assert!(lines[2].ends_with(" - input_in 1"));
    assert!(lines[3].ends_with(&format!("{} dispatched 2", "cd".repeat(16))));
    assert!(LatencyLog::now_ns() > 0);
}

#[test]
fn control_spawns_and_shuts_down_with_real_threads() {
    let (ev, rx) = EvTx::channel();
    let (sink, sink_h) = RecordingSink::pair();
    let (source, _src_h) = ScriptedSource::pair(
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        },
        Vec::new(),
    );
    let mut ctl = Control::spawn(ControlInit {
        self_id: HOST,
        sink: Box::new(sink),
        source: Box::new(source),
        local_monitors: vec![info("a0", 0, 0, 1920, 1080, true)],
        chord: Chord::default(),
        watchdog: None,
        latency: None,
        edge_hold: EdgeHold::NONE,
        start_source: true,
        shared_pointer: false,
        shared_only: false,
        ev,
    })
    .unwrap();
    assert!(ctl.sink_caps().keyboard);
    assert!(ctl.source_caps().pointer_observe);
    assert_eq!(sink_h.last_monitors().map(|m| m.len()), Some(1));
    let started = loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ev::Ctl(CtlEvent::Source(s))) => break s,
            Ok(_) => {}
            Err(e) => panic!("sumber tidak mulai: {e:?}"),
        }
    };
    assert!(matches!(started, SourceState::Started(_)));
    assert!(!ctl.handle().is_controlling());
    let t0 = Instant::now();
    ctl.shutdown();
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[test]
fn delayed_portal_caps_arrive_after_start_and_disappear_on_revocation() {
    struct LateSource(Arc<AtomicBool>);
    impl InputSource for LateSource {
        fn caps(&self) -> SourceCaps {
            SourceCaps {
                pointer_observe: false,
                barriers: self.0.load(Ordering::Acquire),
            }
        }
        fn start(&mut self, _: mpsc::SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
            panic!("polling must not request portal access")
        }
    }
    let (ev, rx) = EvTx::channel();
    let (sink, handle) = RecordingSink::pair();
    let available = sink.caps();
    handle.set_caps(SinkCaps::default());
    let source = Arc::new(AtomicBool::new(false));
    let mut control = Control::spawn(ControlInit {
        self_id: HOST,
        sink: Box::new(sink),
        source: Box::new(LateSource(source.clone())),
        local_monitors: vec![info("panel", 0, 0, 1920, 1080, true)],
        chord: Chord::default(),
        watchdog: None,
        latency: None,
        edge_hold: EdgeHold::NONE,
        start_source: false,
        shared_pointer: false,
        shared_only: false,
        ev,
    })
    .unwrap();
    assert_eq!(control.sink_caps(), SinkCaps::default());
    assert_eq!(control.source_caps(), SourceCaps::default());
    source.store(true, Ordering::Release);
    handle.set_caps(available);
    control.poll_caps();
    for _ in 0..2 {
        match rx.recv_timeout(Duration::from_secs(3)).unwrap() {
            Ev::Ctl(CtlEvent::SourceCaps(caps)) => control.set_source_caps(caps),
            Ev::Ctl(CtlEvent::SinkCaps(caps)) => control.set_sink_caps(caps),
            _ => panic!("unexpected event"),
        }
    }
    assert!(control.source_caps().barriers);
    assert_eq!(control.sink_caps(), available);
    handle.set_caps(SinkCaps::default());
    control.poll_caps();
    assert!(matches!(rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        Ev::Ctl(CtlEvent::SinkCaps(caps)) if caps == SinkCaps::default()));
    assert!(control.shutdown());
}

/// Sumber uji: menyimpan pengirim agar tes dapat menjatuhkannya (utas capture mati).
type TxSlot = Arc<Mutex<Option<mpsc::SyncSender<Captured>>>>;
struct DyingSource(TxSlot);
struct NopControl;
impl crate::ports::InputSource for DyingSource {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        }
    }
    fn start(&mut self, events: mpsc::SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        *self.0.lock().unwrap() = Some(events);
        Ok(Box::new(NopControl))
    }
}
impl CaptureControl for NopControl {
    fn set_mode(&self, _: CaptureMode) -> io::Result<()> {
        Ok(())
    }
    fn set_barriers(&self, _: u32, _: &[crate::ports::Barrier]) -> io::Result<()> {
        Ok(())
    }
    fn release(&self, _: Option<u64>, _: Option<(i32, i32)>) -> io::Result<()> {
        Ok(())
    }
    fn warp(&self, _: i32, _: i32) -> io::Result<()> {
        Ok(())
    }
    fn any_held(&self) -> io::Result<bool> {
        Ok(false)
    }
    fn set_chord(&self, _: &Chord) -> io::Result<()> {
        Ok(())
    }
    fn set_watchdog(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
    fn stop(self: Box<Self>) {}
}

#[test]
fn pending_consent_is_cancelled_on_disable_reenable_and_shutdown() {
    struct Consent(mpsc::Sender<bool>);
    impl InputSource for Consent {
        fn caps(&self) -> SourceCaps {
            SourceCaps {
                barriers: true,
                pointer_observe: false,
            }
        }
        fn start(&mut self, _: mpsc::SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn start_cancellable(
            &mut self,
            _: mpsc::SyncSender<Captured>,
            cancel: Arc<AtomicBool>,
        ) -> io::Result<Box<dyn CaptureControl>> {
            self.0.send(false).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !cancel.load(Ordering::Acquire) {
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.0.send(true).unwrap();
            Err(io::ErrorKind::Interrupted.into())
        }
    }
    let (ev, rx) = EvTx::channel();
    let (tx, updates) = mpsc::channel();
    let (sink, _h) = RecordingSink::pair();
    let mut ctl = Control::spawn(ControlInit {
        self_id: HOST,
        sink: Box::new(sink),
        source: Box::new(Consent(tx)),
        local_monitors: vec![info("a0", 0, 0, 1920, 1080, true)],
        chord: Chord::default(),
        watchdog: None,
        latency: None,
        edge_hold: EdgeHold::NONE,
        start_source: true,
        shared_pointer: false,
        shared_only: false,
        ev,
    })
    .unwrap();
    let cancelled = || updates.recv_timeout(Duration::from_secs(2)).unwrap();
    let toggle = |v| assert!(ctl.handle().controller(CtlCmd::SetController(v)));
    assert!(!cancelled());
    toggle(false);
    toggle(true);
    assert!(cancelled());
    assert!(!cancelled());
    toggle(false);
    assert!(cancelled());
    loop {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            Ev::Ctl(CtlEvent::Source(SourceState::Off)) => break,
            Ev::Ctl(CtlEvent::Source(_)) => {
                panic!("cancelled consent became a live or failed capture")
            }
            _ => {}
        }
    }
    toggle(true);
    assert!(!cancelled());
    assert!(ctl.shutdown());
    assert!(cancelled());
}

fn spawn_dying() -> (Control, mpsc::Receiver<Ev>, TxSlot) {
    let (ev, rx) = EvTx::channel();
    let slot: TxSlot = Arc::default();
    let (sink, _h) = RecordingSink::pair();
    let ctl = Control::spawn(ControlInit {
        self_id: HOST,
        sink: Box::new(sink),
        source: Box::new(DyingSource(slot.clone())),
        local_monitors: vec![info("a0", 0, 0, 1920, 1080, true)],
        chord: Chord::default(),
        watchdog: None,
        latency: None,
        edge_hold: EdgeHold::NONE,
        start_source: true,
        shared_pointer: false,
        shared_only: false,
        ev,
    })
    .unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ev::Ctl(CtlEvent::Source(SourceState::Started(_)))) => break,
            Ok(_) => {}
            Err(e) => panic!("sumber tidak mulai: {e:?}"),
        }
    }
    (ctl, rx, slot)
}

/// kanal capture putus tanpa `Stopped` dan tanpa permintaan stop (utas capture
/// panik) diperlakukan sebagai `Stopped(Fatal)`.
#[test]
fn capture_channel_dropped_without_stop_is_fatal() {
    let (mut ctl, rx, slot) = spawn_dying();
    drop(slot.lock().unwrap().take());
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ev::Ctl(CtlEvent::Source(SourceState::Stopped(why)))) => {
                assert_eq!(why, StopReason::Fatal);
                break;
            }
            Ok(_) => {}
            Err(e) => panic!("Stopped(Fatal) tidak datang: {e:?}"),
        }
    }
    ctl.shutdown();
}

#[test]
fn dropping_the_controller_stops_capture_and_retires_its_bridge() {
    let mut rig = Rig::new(&[]);
    let worker = rig.ctl.source_workers.pop().unwrap();
    let source = rig.src.clone();
    let controlling = rig.controlling.clone();
    controlling.store(true, Ordering::Release);
    assert!(!source.is_stopped());
    drop(rig);
    assert!(source.is_stopped());
    assert!(!controlling.load(Ordering::Acquire));
    let deadline = Instant::now() + Duration::from_secs(2);
    while !worker.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worker.is_finished(), "bridge retained a stopped source");
    worker.join().unwrap();
}

/// kanal putus setelah stop yang diminta tidak mengirim apa pun; tanpa stop = Fatal.
/// (Lewat aktor, `capture == None` menyembunyikan kiriman palsu; di sini langsung.)
#[test]
fn bridge_disconnect_is_fatal_only_without_stop() {
    for (stopped, want_fatal) in [(true, false), (false, true)] {
        let (tx, rx) = mpsc::sync_channel::<Captured>(1);
        let (me, got) = mpsc::channel();
        let pending = AtomicUsize::new(0);
        drop(tx);
        bridge(&rx, &AtomicBool::new(stopped), &me, 1, &pending);
        let fatal = matches!(
            got.try_recv(),
            Ok(CtlIn::Captured {
                gen: 1,
                item: Captured::Stopped(StopReason::Fatal),
            })
        );
        assert_eq!(fatal, want_fatal, "stop={stopped}");
        assert!(got.try_recv().is_err());
    }
}

/// stop yang diminta (matikan pengendali) tidak memicu jalur fatal.
#[test]
fn requested_source_stop_is_not_fatal() {
    let (mut ctl, rx, slot) = spawn_dying();
    assert!(ctl.handle().controller(CtlCmd::SetController(false)));
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ev::Ctl(CtlEvent::Source(SourceState::Off))) => break,
            Ok(Ev::Ctl(CtlEvent::Source(SourceState::Stopped(_)))) => {
                panic!("stop yang diminta dilaporkan sebagai Stopped")
            }
            Ok(_) => {}
            Err(e) => panic!("Off tidak datang: {e:?}"),
        }
    }
    drop(slot.lock().unwrap().take()); // sumber menjatuhkan pengirim setelah stop
    let quiet = Instant::now() + Duration::from_millis(400);
    while let Some(left) = quiet.checked_duration_since(Instant::now()) {
        if let Ok(Ev::Ctl(CtlEvent::Source(SourceState::Stopped(_)))) = rx.recv_timeout(left) {
            panic!("Stopped palsu setelah stop yang diminta");
        }
    }
    ctl.shutdown();
}

// ------------------------------------------------------------ rig pointer bersama
//
// Tiap perangkat utuh: `Ctl` + `Tgt` + sumber + sink di bawah jam manual.
// `Tgt` diputar utas pompa sendiri karena `Ctl` menunggu ack `EndShared`
// secara sinkron (di produksi keduanya juga utas terpisah). Pompa rig
// berperan sebagai pump sesi dan aktor: `LeaseRequest` dari peer bersama
// langsung menjadi `CtlCmd::SharedGrant`.

/// Sink penjaga invarian: tidak ada dispatch (pointer maupun pelepasan tuts
/// lease yang diakhiri) pada host yang sumbernya sedang menahan input
/// (`Suppress`).
struct GuardSink {
    inner: HeldSink,
    drag: Arc<crate::ports::SharedDragSource>,
    src: SourceHandle,
    bad: Arc<AtomicUsize>,
}

impl InputSink for GuardSink {
    fn shared_drag(&self) -> Option<&crate::ports::SharedDragSource> {
        Some(&self.drag)
    }
    fn caps(&self) -> SinkCaps {
        self.inner.caps()
    }
    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.inner.set_monitors(monitors)
    }
    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        if self.src.last_mode() == Some(CaptureMode::Suppress) {
            self.bad.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.dispatch(input)
    }
    fn unsupported_count(&self) -> u64 {
        self.inner.unsupported_count()
    }
    fn cleanup_pending(&self) -> bool {
        self.inner.cleanup_pending()
    }
    fn finish_cleanup(&mut self) -> io::Result<()> {
        self.inner.finish_cleanup()
    }
    fn pointer(&self) -> Option<(i32, i32)> {
        self.inner.pointer()
    }
}

struct Station {
    drag: Arc<crate::ports::SharedDragSource>,
    id: DeviceId,
    ctl: Ctl,
    rx: Receiver<CtlIn>,
    tgt: Arc<Mutex<Tgt>>,
    tgt_tx: Sender<TgtIn>,
    target_drained: Receiver<()>,
    ev: Receiver<Ev>,
    events: Vec<CtlEvent>,
    src: SourceHandle,
    sink: SinkHandle,
    bad: Arc<AtomicUsize>,
    timings: Timings,
    links: Vec<(DeviceId, MuxHandle, Receiver<Inbound>)>,
    /// Tidak memproses apa pun dari jaringan (pesan tetap antre).
    deaf: bool,
}

/// Perangkat berjejer kiri ke kanan: HOST | B | C, semua saling bersama.
struct Mesh {
    clock: ManualClock,
    st: Vec<Station>,
    /// (penerima, pengirim, pesan) lease dan keyakinan yang lewat pompa.
    wire: Vec<(DeviceId, DeviceId, Message)>,
    /// (penerima, pengirim) tiap `Frame::Grant`.
    grants: Vec<(DeviceId, DeviceId)>,
}

const FOLLOW: LeasePurpose = LeasePurpose::Follow;

impl Mesh {
    fn new(n: usize) -> Mesh {
        let ids = &[HOST, B, C][..n];
        let clock = ManualClock::new();
        let screen = vec![info("m0", 0, 0, 1920, 1080, true)];
        let geometry = || {
            let row = ids.iter().enumerate();
            Geometry::new(
                row.map(|(i, id)| mon(*id, "m0", 1920 * i as i64, 0, 1920, 1080))
                    .collect(),
            )
            .unwrap()
        };
        let mut st = Vec::new();
        for &id in ids {
            let (ev_tx, ev) = EvTx::channel();
            let (ctl_tx, rx) = mpsc::channel();
            let (tgt_tx, tgt_rx) = mpsc::channel();
            let (source, src) = ScriptedSource::pair(
                SourceCaps {
                    pointer_observe: true,
                    barriers: false,
                },
                Vec::new(),
            );
            let (mut inner, sink) = RecordingSink::pair();
            inner.set_monitors(&screen);
            let bad = Arc::new(AtomicUsize::new(0));
            let drag = Arc::new(crate::ports::SharedDragSource::new());
            let guard = GuardSink {
                drag: drag.clone(),
                inner: HeldSink::new(inner),
                src: src.clone(),
                bad: bad.clone(),
            };
            let timings: Timings = Arc::default();
            let mut ctl = Ctl::new(
                id,
                ev_tx.clone(),
                ctl_tx.clone(),
                tgt_tx.clone(),
                Arc::default(),
                None,
                Box::new(source),
                Chord::default(),
                None,
            );
            ctl.router.set_edge_hold(EdgeHold::NONE);
            let tgt = Arc::new(Mutex::new(Tgt::new(
                Box::new(guard),
                screen.clone(),
                ev_tx,
                None,
                timings.clone(),
                ctl_tx,
            )));
            let (t, c) = (tgt.clone(), clock.clone());
            let (drained, target_drained) = mpsc::channel();
            std::thread::spawn(move || {
                while let Ok(m) = tgt_rx.recv() {
                    // The mesh feeds lease frames directly. Its otherwise
                    // unused network wakeup is a FIFO marker for this worker.
                    if matches!(m, TgtIn::Network) {
                        if drained.send(()).is_err() {
                            break;
                        }
                        continue;
                    }
                    let now = c.now();
                    if !lock(&t).on_in(m, now) {
                        break;
                    }
                }
            });
            st.push(Station {
                drag,
                id,
                ctl,
                rx,
                tgt,
                tgt_tx,
                target_drained,
                ev,
                events: Vec::new(),
                src,
                sink,
                bad,
                timings,
                links: Vec::new(),
                deaf: false,
            });
        }
        let mut mesh = Mesh {
            clock,
            st,
            wire: Vec::new(),
            grants: Vec::new(),
        };
        for &id in ids {
            mesh.cmd(id, CtlCmd::SetShared(true));
            mesh.cmd(id, CtlCmd::SharedOnly(true));
            mesh.cmd(id, CtlCmd::SetController(true));
            mesh.cmd(
                id,
                CtlCmd::LayoutApplied {
                    geometry: geometry(),
                    local_monitors: screen.clone(),
                    peer_monitors: ids
                        .iter()
                        .filter(|p| **p != id)
                        .map(|p| (*p, screen.clone()))
                        .collect(),
                },
            );
        }
        mesh.pump();
        for i in 0..n {
            for j in i + 1..n {
                let p = nb_connection_pair(DuplexOpts::default()).unwrap();
                let cfg = MuxConfig::for_route(RouteClass::Fast);
                let (mi, ri) = Mux::spawn(p.client, cfg.clone()).unwrap();
                let (mj, rj) = Mux::spawn(p.server, cfg).unwrap();
                mesh.link(i, ids[j], mi, ri);
                mesh.link(j, ids[i], mj, rj);
            }
        }
        mesh.pump();
        mesh
    }

    /// HOST mengklaim lewat gerakan fisik (C1) dan semua yang lain mengikutinya.
    fn settled(n: usize) -> Mesh {
        let mut m = Mesh::new(n);
        m.motion(HOST, 10, 0);
        for i in 1..n {
            assert_eq!(m.focus(m.st[i].id), FocusView::Peer(HOST));
        }
        assert_eq!(m.focus(HOST), FocusView::Local);
        m
    }

    fn link(&mut self, i: usize, peer: DeviceId, mux: MuxHandle, rx: Receiver<Inbound>) {
        let now = self.clock.now();
        let s = &mut self.st[i];
        lock(&s.timings).insert(peer, (1, LEASE_FAST_DEFAULT));
        let up = TgtCmd::PeerUp {
            peer,
            gen: 1,
            mux: mux.clone(),
        };
        s.tgt_tx.send(TgtIn::Cmd(up)).unwrap();
        let up = PeerUp {
            peer,
            gen: 1,
            mux: mux.clone(),
            class: RouteClass::Fast,
            timing: LEASE_FAST_DEFAULT,
            input_ready: true,
            pointer_absolute: true,
            swap_ctrl_cmd: false,
            broadcast_approved: false,
            monitors: Vec::new(),
            shared: true,
        };
        s.ctl.on_in(CtlIn::Cmd(CtlCmd::PeerUp(up)), now);
        s.links.push((peer, mux, rx));
    }

    fn at(&mut self, id: DeviceId) -> &mut Station {
        self.st.iter_mut().find(|s| s.id == id).unwrap()
    }

    fn cmd(&mut self, id: DeviceId, c: CtlCmd) {
        let now = self.clock.now();
        self.at(id).ctl.on_in(CtlIn::Cmd(c), now);
    }

    /// Perintah ke thread tujuan `id`, lalu pompa sampai senyap.
    fn tgt_cmd(&mut self, id: DeviceId, c: TgtCmd) {
        self.at(id).tgt_tx.send(TgtIn::Cmd(c)).unwrap();
        self.pump();
    }

    fn emit(&mut self, id: DeviceId, c: Captured) {
        let now = self.clock.now();
        let s = self.at(id);
        s.src.emit(c);
        await_capture(&mut s.ctl, &s.rx, c, now);
        self.pump();
    }

    fn input(&mut self, id: DeviceId, input: Input) {
        self.emit(
            id,
            Captured::Input {
                input,
                at: Instant::now(),
            },
        );
    }

    /// Gerakan fisik di `id`.
    fn motion(&mut self, id: DeviceId, dx: i32, dy: i32) {
        self.input(id, Input::Motion { dx, dy });
    }

    /// Majukan jam selangkah-selangkah agar heartbeat lease tetap terlayani.
    fn advance(&mut self, by: Duration) {
        let mut left = by;
        while !left.is_zero() {
            let step = left.min(ms(100));
            self.clock.advance(step);
            self.pump();
            left -= step;
        }
    }

    fn pump(&mut self) {
        let Mesh {
            clock,
            st,
            wire,
            grants,
        } = self;
        let mut idle = 0;
        while idle < 3 {
            let now = clock.now();
            let mut progress = false;
            for s in st.iter_mut() {
                s.ctl.tick(now);
                lock(&s.tgt).tick(now);
                while s.ctl.starting {
                    let m =
                        s.rx.recv_timeout(Duration::from_secs(10))
                            .expect("source acknowledgement");
                    s.ctl.on_in(m, now);
                    progress = true;
                }
                while let Ok(m) = s.rx.try_recv() {
                    s.ctl.on_in(m, now);
                    progress = true;
                }
            }
            // As in Rig, wait for the actual lease lane. Keep a deliberately
            // deaf receiver's inbox untouched, including during a long freeze.
            const MARKER: u32 = 0x1234;
            for source in st.iter() {
                for (peer, mux, _) in &source.links {
                    if st.iter().any(|s| s.id == *peer && !s.deaf) {
                        mux.send_msg(Message::Ping { n: MARKER })
                            .expect("send mesh barrier");
                    }
                }
            }
            for s in st.iter_mut() {
                for l in 0..s.links.len() {
                    let peer = s.links[l].0;
                    while !s.deaf {
                        let inb = s.links[l]
                            .2
                            .recv_timeout(Duration::from_secs(10))
                            .expect("receive mesh barrier");
                        if matches!(inb, Inbound::Msg(Message::Ping { n: MARKER })) {
                            break;
                        }
                        progress = true;
                        let lease = |item| CtlIn::Lease { peer, gen: 1, item };
                        match inb {
                            Inbound::Frame(f) => {
                                let to_ctl = match f {
                                    Frame::Grant { .. } => {
                                        grants.push((s.id, peer));
                                        true
                                    }
                                    Frame::Challenge { .. } | Frame::End { .. } => true,
                                    Frame::Response { .. } | Frame::Input { .. } => false,
                                };
                                if to_ctl {
                                    s.ctl.on_in(lease(LeaseItem::Frame(f)), now);
                                }
                                if !matches!(f, Frame::Grant { .. } | Frame::Challenge { .. }) {
                                    let item = LeaseItem::Frame(f);
                                    let _ = s.tgt_tx.send(TgtIn::Lease { peer, gen: 1, item });
                                }
                            }
                            Inbound::Msg(m) => {
                                let known = matches!(
                                    m,
                                    Message::LeaseRequest { .. }
                                        | Message::LeaseDenied { .. }
                                        | Message::LeaseEnded { .. }
                                        | Message::Holder { .. }
                                );
                                if !known {
                                    continue;
                                }
                                wire.push((s.id, peer, m.clone()));
                                let m = match m {
                                    Message::LeaseRequest { purpose } => {
                                        CtlIn::Cmd(CtlCmd::SharedGrant {
                                            peer,
                                            gen: 1,
                                            purpose,
                                        })
                                    }
                                    m => lease(LeaseItem::Msg(m)),
                                };
                                s.ctl.on_in(m, now);
                            }
                            Inbound::Closed(_) => {}
                        }
                    }
                }
                s.tgt_tx.send(TgtIn::Network).expect("send target barrier");
                s.target_drained
                    .recv_timeout(Duration::from_secs(10))
                    .expect("receive target barrier");
                while let Ok(e) = s.ev.try_recv() {
                    if let Ev::Ctl(c) = e {
                        s.events.push(c);
                    }
                }
            }
            idle = if progress { 0 } else { idle + 1 };
        }
    }

    fn focus(&mut self, id: DeviceId) -> FocusView {
        self.at(id).ctl.router.focus()
    }

    fn mode(&mut self, id: DeviceId) -> Option<CaptureMode> {
        self.at(id).src.last_mode()
    }

    /// Riwayat `CtlEvent::Holder` di `id`.
    fn holders(&mut self, id: DeviceId) -> Vec<Option<DeviceId>> {
        self.at(id)
            .events
            .iter()
            .filter_map(|e| match e {
                CtlEvent::Holder(h) => Some(*h),
                _ => None,
            })
            .collect()
    }

    /// Event thread tujuan di `id`.
    fn target_events(&mut self, id: DeviceId) -> Vec<TargetEvent> {
        self.at(id)
            .events
            .iter()
            .filter_map(|e| match e {
                CtlEvent::Target(t) => Some(*t),
                _ => None,
            })
            .collect()
    }

    /// Pesan `want` yang diterima `to` dari `from`.
    fn seen(&self, to: DeviceId, from: DeviceId, want: impl Fn(&Message) -> bool) -> usize {
        self.wire
            .iter()
            .filter(|(t, f, m)| *t == to && *f == from && want(m))
            .count()
    }

    /// Invarian setelah tiap skenario: tidak ada dispatch pointer pada host
    /// yang sedang `Suppress`, tidak ada hasil lease yang layak Notice, dan
    /// tiap `LeaseRequest` dijawab tepat satu kali (`Grant` atau `LeaseDenied`).
    fn clean(&self) {
        for s in &self.st {
            assert_eq!(s.bad.load(Ordering::SeqCst), 0, "dispatch saat Suppress");
            assert!(
                s.events.iter().all(|e| !matches!(
                    e,
                    CtlEvent::LeaseOutcome { quiet: false, outcome, .. }
                        if *outcome != LeaseOutcome::Granted
                ) && !matches!(e, CtlEvent::Unavailable { .. })),
                "hasil pointer bersama memunculkan Notice: {:?}",
                s.events
            );
            for t in &self.st {
                let asked = self.seen(t.id, s.id, |m| matches!(m, Message::LeaseRequest { .. }));
                let denied = self.seen(s.id, t.id, |m| matches!(m, Message::LeaseDenied { .. }));
                let granted = self.grants.iter().filter(|g| **g == (s.id, t.id)).count();
                assert_eq!(
                    asked,
                    denied + granted,
                    "permintaan tak terjawab tepat sekali"
                );
            }
        }
    }
}

fn holder_msg(holder: DeviceId, epoch: u64) -> impl Fn(&Message) -> bool {
    move |m| {
        *m == Message::Holder {
            holder: Some(holder),
            epoch,
        }
    }
}

#[test]
fn follower_follows_after_a_holder_message() {
    let mut m = Mesh::new(2);
    // Belum ada pemegang: tidak ada yang mengikuti, kursor keduanya terlihat.
    assert_eq!(m.focus(B), FocusView::Local);
    assert!(m.holders(HOST).is_empty());
    // C1: gerakan fisik di HOST mengklaim; `Holder` membuat B mengikuti.
    m.motion(HOST, 10, 0);
    assert_eq!(m.focus(HOST), FocusView::Local);
    assert_eq!(m.focus(B), FocusView::Peer(HOST));
    assert_eq!(m.mode(B), Some(CaptureMode::Suppress));
    assert_eq!(m.at(B).src.hide_cursor_calls(), [true]);
    assert_eq!(m.seen(B, HOST, holder_msg(HOST, 1)), 1);
    assert_eq!(m.holders(HOST), [Some(HOST)]);
    assert_eq!(m.holders(B), [Some(HOST)]);
    assert_eq!(m.at(HOST).ctl.belief.holder(), Some(HOST));
    assert_eq!(m.at(B).ctl.belief.following(), Some(HOST));
    assert_eq!(
        m.target_events(HOST),
        [TargetEvent::LeaseStarted {
            peer: B,
            gen: 1,
            purpose: FOLLOW,
            shared: true
        }]
    );
    // Tanpa penempatan masuk dan tanpa parkir: kursor milik pemegang.
    assert!(m.at(HOST).sink.inputs().is_empty());
    assert!(m.at(B).src.parks().is_empty());
    // Input fisik B diteruskan mentah ke pemegang.
    m.motion(B, 7, -3);
    m.input(B, KEY);
    m.input(B, KEY_UP);
    assert_eq!(
        m.at(HOST).sink.inputs(),
        [Input::Motion { dx: 7, dy: -3 }, KEY, KEY_UP]
    );
    // Gerakan pemegang sendiri tetap lokal dan tidak mengklaim ulang.
    m.motion(HOST, 50, 0);
    assert_eq!(m.holders(HOST), [Some(HOST)]);
    m.clean();
}

#[test]
fn shared_file_drag_returns_to_the_controller_past_the_clamped_left_edge() {
    // HOST = MacBook, B = Windows. First move the Mac's pointer onto Windows.
    let mut m = Mesh::settled(2);
    m.motion(B, 3000, 0);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    assert_eq!(m.focus(B), FocusView::Local);
    assert!(m.at(B).drag.bind().is_none());
    m.motion(HOST, 500, 0);
    m.input(HOST, Input::Down(Btn::Button(1)));
    m.motion(HOST, -800, 0);
    assert_eq!(m.at(B).sink.pointer().unwrap().0, 0);
    // Explorer enters the strip here. Earlier movement must not be replayed.
    let drag = m.at(B).drag.bind().unwrap();
    assert_eq!(drag.sample(false), Some((0, 0)));
    m.motion(HOST, -190, 31);
    m.motion(HOST, -360, -1);
    assert_eq!(m.at(B).sink.pointer().unwrap().0, 0);
    assert_eq!(drag.sample(false), Some((-550, 30)));
    assert_eq!(drag.sample(true), None, "still held");
    m.motion(HOST, -12, 7);
    m.input(HOST, Input::Up(Btn::Button(1)));
    assert_eq!(drag.sample(true), Some((-12, 7)));
    assert!(m.at(B).drag.bind().is_none());
    assert_eq!(m.focus(B), FocusView::Local);
    m.clean();
}

#[test]
fn shared_file_drag_ignores_other_controllers_and_cancels_on_lease_loss() {
    let mut m = Mesh::settled(3);
    m.input(B, Input::Down(Btn::Button(1)));
    let drag = m.at(HOST).drag.bind().unwrap();
    m.motion(C, 25, 28);
    m.motion(B, 42, 19);
    assert_eq!(drag.sample(false), Some((42, 19)));
    m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: B, gen: 1 });
    assert_eq!(drag.sample(true), None);
    assert_eq!(drag.sample(false), None);
    assert!(m.at(HOST).drag.bind().is_none());
}

#[test]
fn injected_motion_at_the_edge_hands_the_pointer_off_and_announces_w2() {
    let mut m = Mesh::settled(2);
    // Tombol ditahan pengikut (drag): umpan `Injected` dibuang, tidak menyeberang.
    m.input(B, Input::Down(Btn::Button(1)));
    m.motion(B, 3000, 0);
    assert_eq!(m.at(HOST).sink.pointer(), Some((1919, 540)));
    assert_eq!(m.focus(HOST), FocusView::Local);
    m.input(B, Input::Up(Btn::Button(1)));
    // Dilepas: dorongan berikutnya di tepi kanan HOST menyerahkan pointer ke B.
    m.motion(B, 40, 0);
    assert_eq!(m.focus(B), FocusView::Local);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    assert_eq!(m.mode(B), Some(CaptureMode::Observe));
    assert_eq!(m.mode(HOST), Some(CaptureMode::Suppress));
    assert_eq!(m.at(HOST).src.parks(), [(1919, 540)]);
    // W2: pemegang lama mengumumkan pemegang baru dengan epoch + 1.
    assert_eq!(m.seen(B, HOST, holder_msg(B, 2)), 1);
    assert_eq!(m.holders(HOST), [Some(HOST), Some(B)]);
    assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
    assert_eq!(m.at(HOST).ctl.belief.following(), Some(B));
    // B mengalah dulu (lokal, capture dilepas), baru lease `Focus` dimulai,
    // dan `MoveTo` masuk menaruh pointer di tepi kiri B.
    let ev = &m.at(B).events;
    let local = ev
        .iter()
        .rposition(|e| matches!(e, CtlEvent::Focus(FocusView::Local)))
        .unwrap();
    let started = ev
        .iter()
        .position(|e| {
            matches!(
                e,
                CtlEvent::Target(TargetEvent::LeaseStarted {
                    peer: HOST,
                    purpose: LeasePurpose::Focus,
                    shared: true,
                    ..
                })
            )
        })
        .unwrap();
    assert!(local < started, "grant mendahului pelepasan capture");
    assert!(matches!(
        m.at(B).sink.inputs()[..],
        [Input::MoveTo {
            monitor: 0,
            x: 0,
            ..
        }]
    ));
    assert_eq!(m.at(B).sink.pointer().map(|p| p.0), Some(0));
    // Sejak itu gerakan HOST mentah ke B; `MoveTo` masuk tidak memantul balik.
    m.motion(HOST, 5, 5);
    assert_eq!(
        m.at(B).sink.inputs().last(),
        Some(&Input::Motion { dx: 5, dy: 5 })
    );
    assert_eq!(m.focus(B), FocusView::Local);
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    m.clean();
}

#[test]
fn yield_with_a_failed_release_denies_busy() {
    let mut m = Mesh::settled(2);
    m.at(B).src.reject_release(true);
    m.motion(B, 3000, 0);
    // B tidak dapat melepas capture: tolak `Busy` + keyakinan, tanpa grant.
    assert_eq!(
        m.seen(HOST, B, |m| *m
            == Message::LeaseDenied {
                why: DenyReason::Busy
            }),
        1
    );
    assert_eq!(m.seen(HOST, B, holder_msg(HOST, 1)), 1);
    assert_eq!(m.focus(HOST), FocusView::Local);
    assert!(m.at(B).sink.inputs().is_empty());
    assert!(m.target_events(B).is_empty());
    assert_eq!(m.holders(HOST), [Some(HOST)]);
    assert_eq!(m.at(B).bad.load(Ordering::SeqCst), 0);
}

#[test]
fn follow_request_is_denied_busy_with_belief_when_not_local() {
    let mut m = Mesh::settled(3);
    // B sedang mengikuti HOST, bukan pemegang: permintaan `Follow` dari C
    // ditolak `Busy` dan B mengirim keyakinannya.
    m.cmd(
        B,
        CtlCmd::SharedGrant {
            peer: C,
            gen: 1,
            purpose: FOLLOW,
        },
    );
    m.pump();
    assert_eq!(
        m.seen(C, B, |m| *m
            == Message::LeaseDenied {
                why: DenyReason::Busy
            }),
        1
    );
    // Satu saat PeerUp (belum ada pemegang) tidak dihitung: yang ini (1, HOST).
    assert_eq!(m.seen(C, B, holder_msg(HOST, 1)), 1);
    assert!(m.target_events(B).is_empty());
    assert_eq!(m.focus(B), FocusView::Peer(HOST));
    // Sesi yang sudah mati tidak dijawab; peer non-bersama: `Follow` tak didukung.
    m.cmd(
        B,
        CtlCmd::SharedGrant {
            peer: C,
            gen: 9,
            purpose: FOLLOW,
        },
    );
    m.cmd(B, CtlCmd::SetShared(false));
    m.cmd(
        B,
        CtlCmd::SharedGrant {
            peer: C,
            gen: 1,
            purpose: FOLLOW,
        },
    );
    m.pump();
    assert_eq!(
        m.seen(C, B, |m| matches!(m, Message::LeaseDenied { .. })),
        2
    );
    assert_eq!(
        m.seen(C, B, |m| *m
            == Message::LeaseDenied {
                why: DenyReason::Unsupported
            }),
        1
    );
}

#[test]
fn chord_claims_and_end_shared_is_acked_before_suppress() {
    let mut m = Mesh::settled(3);
    assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 2);
    // C menahan tuts lalu membisu: lease-nya di HOST masih hidup saat HOST
    // berhenti jadi pemegang.
    m.input(C, KEY);
    m.at(C).deaf = true;
    // C2: chord darurat di B selagi mengikuti = klaim.
    m.emit(B, Captured::Chord(ChordAction::ReturnLocal));
    assert_eq!(m.focus(B), FocusView::Local);
    assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
    assert_eq!(m.seen(HOST, B, holder_msg(B, 2)), 1);
    // HOST mengadopsi dan mengikuti B: lease C diakhiri (`Released`) dan diakui
    // thread tujuan SEBELUM capture HOST menahan input.
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    assert_eq!(m.mode(HOST), Some(CaptureMode::Suppress));
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    // Tuts C dilepas selagi HOST belum `Suppress` (`clean` memeriksa urutannya).
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
    let ev = &m.at(HOST).events;
    let ended = ev
        .iter()
        .position(|e| {
            matches!(
                e,
                CtlEvent::Target(TargetEvent::LeaseEnded {
                    peer: C,
                    why: EndReason::Released,
                    shared: true,
                    ..
                })
            )
        })
        .expect("lease C diakhiri");
    let followed = ev
        .iter()
        .position(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(B))))
        .unwrap();
    assert!(ended < followed);
    // C sadar kembali: lease lama berakhir sementara, `Holder` mengarahkannya ke B.
    m.at(C).deaf = false;
    m.pump();
    assert_eq!(m.focus(C), FocusView::Peer(B));
    assert_eq!(lock(&m.at(B).tgt).shared.len(), 2);
    m.clean();
}

#[test]
fn end_shared_timeout_is_a_capture_failure() {
    // Rig lama: kanal thread tujuan milik `Ctl` tidak pernah dikuras.
    let mut rig = Rig::new(&[B]);
    rig.cmd(CtlCmd::SetShared(true));
    rig.focus(B);
    assert_eq!(rig.focus_now(), FocusView::Local);
    assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
    assert!(!rig
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(_)))));
    assert!(ended_with(rig.node(B), EndReason::Released));
    assert!(rig.node(B).sink.inputs().is_empty());
}

#[test]
fn stale_injected_is_dropped_unless_idle_local() {
    let mut m = Mesh::settled(2);
    let now = m.clock.now();
    let feed = |pos, held| CtlIn::Injected {
        pos,
        dx: 50,
        dy: 0,
        held,
    };
    let asks = |m: &Mesh, to, from| m.seen(to, from, |m| matches!(m, Message::LeaseRequest { .. }));
    // B bukan `Local` (mengikuti HOST): umpan basi dibuang.
    m.at(B).ctl.on_in(feed(Some((1919, 540)), false), now);
    m.pump();
    assert_eq!(asks(&m, HOST, B), 1, "hanya permintaan Follow awal");
    // HOST `Local`, tetapi ada kontrol tertahan atau posisi tak diketahui.
    m.at(HOST).ctl.on_in(feed(Some((1919, 540)), true), now);
    m.at(HOST).ctl.on_in(feed(None, false), now);
    m.pump();
    assert_eq!(asks(&m, B, HOST), 0);
    // Umpan sah di tepi kanan: serah-terima.
    m.at(HOST).ctl.on_in(feed(Some((1919, 540)), false), now);
    m.pump();
    assert_eq!(asks(&m, B, HOST), 1);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    m.clean();
}

#[test]
fn lock_returns_local_without_claim_and_user_return_claims() {
    let mut m = Mesh::settled(2);
    // Kunci/tidur: kembali lokal BUKAN klaim, dan tidak follow ulang.
    m.cmd(B, CtlCmd::SetLocked(true));
    m.cmd(B, CtlCmd::ReturnLocal);
    m.pump();
    m.advance(ms(3000));
    assert_eq!(m.focus(B), FocusView::Local);
    assert_eq!(m.mode(B), Some(CaptureMode::Observe));
    assert_eq!(m.holders(B), [Some(HOST)]);
    assert_eq!(
        m.seen(HOST, B, |m| matches!(m, Message::LeaseRequest { .. })),
        1
    );
    // Gerakan fisik selagi terkunci juga bukan klaim.
    m.motion(B, 50, 0);
    assert_eq!(m.holders(B), [Some(HOST)]);
    // Terbuka: langsung mengikuti pemegang lagi.
    m.cmd(B, CtlCmd::SetLocked(false));
    m.pump();
    assert_eq!(m.focus(B), FocusView::Peer(HOST));
    // C3: pengguna menarik pointer ke B = klaim; HOST lalu mengikuti B.
    m.cmd(B, CtlCmd::Focus(FocusTarget::Local, None));
    m.pump();
    assert_eq!(m.focus(B), FocusView::Local);
    assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    m.clean();
}

#[test]
fn follow_retries_quietly_after_a_transient_suppress_failure() {
    let mut m = Mesh::new(2);
    // `set_mode(Suppress)` ditolak (Secure Input, tuts tertahan): sementara.
    m.at(B).src.reject_suppress(true);
    m.motion(HOST, 10, 0);
    assert_eq!(m.focus(B), FocusView::Local);
    assert_eq!(m.at(B).ctl.belief.holder(), Some(HOST));
    assert!(m.at(B).ctl.belief.usable(HOST), "bukan hilang keras");
    // Penyebabnya hilang: coba-ulang berikutnya (1 s) berhasil, tanpa Notice.
    m.at(B).src.reject_suppress(false);
    m.advance(ms(1100));
    assert_eq!(m.focus(B), FocusView::Peer(HOST));
    m.clean();
}

#[test]
fn takeover_ends_all_shared_slots_and_releases_keys() {
    let mut m = Mesh::settled(3);
    m.input(B, KEY);
    m.tgt_cmd(
        HOST,
        TgtCmd::End {
            why: EndReason::Takeover,
        },
    );
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(m.at(HOST).sink.inputs().last(), Some(&KEY_UP));
}

#[test]
fn shared_slots_are_concurrent_and_end_with_the_right_reasons() {
    let mut m = Mesh::settled(3);
    let key5 = Btn::Key(5);
    m.input(B, KEY);
    m.input(C, Input::Down(key5));
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, Input::Down(key5)]);
    assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 2);
    // Izin B dicabut: hanya slot B berakhir, tutsnya dilepas; C tetap jalan.
    m.tgt_cmd(
        HOST,
        TgtCmd::EndPeer {
            peer: B,
            why: EndReason::Revoked,
        },
    );
    assert_eq!(m.at(HOST).sink.inputs().last(), Some(&KEY_UP));
    assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1);
    m.motion(C, 3, 4);
    assert_eq!(
        m.at(HOST).sink.inputs().last(),
        Some(&Input::Motion { dx: 3, dy: 4 })
    );
    // `Revoked` = hilang keras: B kembali lokal dan tidak mencoba lagi.
    m.advance(ms(2500));
    assert_eq!(m.focus(B), FocusView::Local);
    assert!(!m.at(B).ctl.belief.usable(HOST));
    assert_eq!(
        m.seen(HOST, B, |m| matches!(m, Message::LeaseRequest { .. })),
        1
    );
    // Kunci layar pemegang: sisa lease bersama berakhir `Locked`.
    m.tgt_cmd(
        HOST,
        TgtCmd::End {
            why: EndReason::Locked,
        },
    );
    assert_eq!(m.at(HOST).sink.inputs().last(), Some(&Input::Up(key5)));
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(m.focus(C), FocusView::Local);
    let ends: Vec<(DeviceId, EndReason)> = m
        .target_events(HOST)
        .into_iter()
        .filter_map(|e| match e {
            TargetEvent::LeaseEnded {
                peer,
                why,
                shared: true,
                ..
            } => Some((peer, why)),
            _ => None,
        })
        .collect();
    assert_eq!(ends, [(B, EndReason::Revoked), (C, EndReason::Locked)]);
    // Mouse B mengklaim (pemegang hilang keras); C, yang juga kehilangan
    // pemegang, mengikuti B.
    let at = m.clock.now() + ms(200);
    m.emit(
        B,
        Captured::Input {
            input: Input::Motion { dx: 20, dy: 0 },
            at,
        },
    );
    assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
    assert_eq!(m.focus(C), FocusView::Peer(B));
    m.clean();
}

#[test]
fn holder_reannounces_when_a_follower_lease_expires_and_the_follower_returns() {
    let mut m = Mesh::settled(2);
    // Tautan senyap melewati masa lease: kedua sisi kedaluwarsa, B lokal dan
    // (bagi B) pemegangnya hilang keras.
    m.at(B).deaf = true;
    m.advance(ms(2000));
    assert_eq!(m.focus(B), FocusView::Local);
    assert!(!m.at(B).ctl.belief.usable(HOST));
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    // Pemegang mengumumkan lagi keyakinannya (epoch tetap) ...
    assert_eq!(m.at(HOST).ctl.belief.belief().epoch, 1);
    assert_eq!(m.holders(HOST), [Some(HOST)]);
    // ... sehingga B mengikuti lagi begitu tautan pulih, tanpa klaim baru.
    m.at(B).deaf = false;
    m.pump();
    assert_eq!(m.seen(B, HOST, holder_msg(HOST, 1)), 2);
    assert_eq!(m.focus(B), FocusView::Peer(HOST));
    assert_eq!(m.holders(B), [Some(HOST)]);
    m.clean();
}

#[test]
fn peer_down_ends_the_shared_slot_and_releases_its_keys() {
    let mut m = Mesh::settled(2);
    m.input(B, KEY);
    m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: B, gen: 1 });
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(
        m.target_events(HOST).last(),
        Some(&TargetEvent::LeaseEnded {
            peer: B,
            gen: 1,
            why: EndReason::Error,
            shared: true,
            interrupted_button: false,
        })
    );
    // Frame susulan dari sesi itu tidak lagi di-dispatch.
    m.motion(B, 9, 9);
    assert_eq!(m.at(HOST).sink.inputs().len(), 2);
}

#[test]
fn shared_holds_end_only_when_the_last_follower_releases() {
    let mut m = Mesh::settled(3);
    let down = Input::Down(Btn::Button(1));
    let up = Input::Up(Btn::Button(1));
    for peer in [B, C] {
        m.input(peer, KEY);
        m.input(peer, KEY); // Duplikat satu lease tidak menambah pemilik.
        m.input(peer, down);
    }
    m.input(B, KEY_UP);
    m.input(C, up);
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, down]);
    m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: C, gen: 1 });
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, down, KEY_UP]);
    m.input(B, up);
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, down, KEY_UP, up]);
    m.clean();
}

#[test]
fn failed_last_release_does_not_lift_a_new_followers_button_on_retry() {
    let mut m = Mesh::settled(3);
    let down = Input::Down(Btn::Button(1));
    let up = Input::Up(Btn::Button(1));
    m.input(B, down);
    m.at(HOST).sink.fail_next_dispatch();
    m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: B, gen: 1 });
    assert!(matches!(
        m.target_events(HOST).last(),
        Some(TargetEvent::ReleaseFailed(_))
    ));
    m.input(C, down);
    m.advance(RELEASE_RETRY);
    assert_eq!(m.at(HOST).sink.inputs(), [down]);
    assert!(!lock(&m.at(HOST).tgt).shared.contains_key(&B));
    m.input(C, up);
    assert_eq!(m.at(HOST).sink.inputs(), [down, up]);
    m.clean();
}

#[test]
fn idle_target_discards_device_state_even_after_a_clean_release() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    let calls = rig.node(B).sink.finish_cleanup_calls();
    rig.emit(Input::Scroll { dx: 0, dy: 60 });
    rig.advance(RELEASE_RETRY);
    assert_eq!(rig.node(B).sink.finish_cleanup_calls(), calls);
    rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
    rig.pump();
    assert_eq!(rig.node(B).sink.finish_cleanup_calls(), calls + 1);
    rig.advance(RELEASE_RETRY);
    assert_eq!(rig.node(B).sink.finish_cleanup_calls(), calls + 1);
}

#[test]
fn failed_idle_reset_retries_before_accepting_more_input() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.emit(Input::Scroll { dx: 60, dy: 0 });
    let calls = rig.node(B).sink.finish_cleanup_calls();
    rig.node(B).sink.set_cleanup_fails(true);
    rig.cmd(CtlCmd::Focus(FocusTarget::Local, None));
    rig.pump();
    assert_eq!(rig.node(B).sink.finish_cleanup_calls(), calls + 1);
    let now = rig.clock.now();
    let node = rig.node(B);
    node.tgt.on_in(
        TgtIn::Cmd(TgtCmd::Grant {
            peer: HOST,
            gen: node.gen,
            purpose: LeasePurpose::Focus,
            shared: false,
        }),
        now,
    );
    assert!(node.tgt.lease.active_id().is_none());
    assert_eq!(node.sink.finish_cleanup_calls(), calls + 2);
    node.sink.set_cleanup_fails(false);
    rig.advance(RELEASE_RETRY);
    assert_eq!(rig.node(B).sink.finish_cleanup_calls(), calls + 3);
    rig.focus(B);
    assert!(rig.node(B).tgt.lease.active_id().is_some());
}

#[test]
fn shared_device_state_resets_only_after_last_follower_disconnects() {
    let mut m = Mesh::settled(3);
    let calls = m.at(HOST).sink.finish_cleanup_calls();
    m.input(B, KEY);
    m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: C, gen: 1 });
    assert_eq!(m.at(HOST).sink.finish_cleanup_calls(), calls);
    assert_eq!(m.at(HOST).sink.inputs(), [KEY]);
    m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: B, gen: 1 });
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
    assert_eq!(m.at(HOST).sink.finish_cleanup_calls(), calls + 1);
    m.clean();
}

#[test]
fn held_controls_are_not_swept_while_a_lease_is_active() {
    // Lease klasik: tuts tertahan melewati `RELEASE_RETRY` (sink nyata
    // melaporkan `cleanup_pending` selama ada kontrol tertahan).
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.emit(KEY);
    for _ in 0..4 {
        rig.advance(ms(100));
    }
    assert_eq!(got(&rig.node(B).sink), [KEY]);
    rig.emit(KEY_UP);
    assert_eq!(got(&rig.node(B).sink), [KEY, KEY_UP]);

    // Lease bersama: tuts B bertahan, juga ketika pengikut lain (C) meminta
    // slot lagi; tuts B yang hidup bukan "keadaan basi" yang menolak C.
    let mut m = Mesh::settled(3);
    m.input(B, KEY);
    m.tgt_cmd(
        HOST,
        TgtCmd::EndSlot {
            peer: C,
            why: EndReason::Released,
        },
    );
    assert_eq!(m.focus(C), FocusView::Local);
    m.advance(ms(2100));
    assert_eq!(m.focus(C), FocusView::Peer(HOST));
    assert_eq!(m.at(HOST).sink.inputs(), [KEY]);
    m.input(B, KEY_UP);
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
    m.clean();
}

#[test]
fn entry_move_to_does_not_bounce_off_a_receiver_that_was_already_local() {
    let mut m = Mesh::new(2);
    // B gagal follow (sementara): tetap `Local`, tepinya aktif, posisi
    // terakhirnya (kursor fisik sendiri) di tengah layar.
    m.at(B).src.reject_suppress(true);
    m.motion(HOST, 10, 0);
    m.at(B).src.reject_suppress(false);
    let pointer = |x| Captured::Pointer {
        x,
        y: 540,
        at: Instant::now(),
    };
    m.emit(B, pointer(700));
    assert_eq!(m.focus(B), FocusView::Local);
    // Mouse HOST sendiri mendorong pointer melewati tepi kanannya, ke B.
    m.emit(HOST, pointer(1889));
    m.motion(HOST, 30, 0);
    m.emit(HOST, pointer(1919));
    // `MoveTo` masuk hanya menaruh pointer di tepi kiri B: tidak memantul.
    assert_eq!(m.at(B).sink.pointer().map(|p| p.0), Some(0));
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    assert_eq!(m.focus(B), FocusView::Local);
    assert_eq!(
        m.seen(HOST, B, |m| *m
            == Message::LeaseRequest {
                purpose: LeasePurpose::Focus
            }),
        0
    );
    assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
    m.clean();
}

#[test]
fn grant_queued_before_a_lock_or_revoke_does_not_outlive_it() {
    // Kunci: aktor mengirim `End { Locked }` ke thread tujuan; `SharedGrant`
    // yang antre lebih dulu di thread pengendali baru diproses SETELAHNYA.
    // `LeaseRequest` B sudah di jalan (HOST belum membacanya) ketika `end`
    // lewat di thread tujuan HOST; baru sesudahnya permintaan itu dikabulkan.
    let late_grant = |end: TgtCmd| {
        let mut m = Mesh::new(2);
        m.at(HOST).deaf = true;
        m.motion(HOST, 10, 0);
        m.tgt_cmd(HOST, end);
        m.at(HOST).deaf = false;
        m.pump();
        assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1, "slot susulan");
        assert_eq!(m.focus(B), FocusView::Peer(HOST));
        m
    };
    let why = EndReason::Locked;
    let mut m = late_grant(TgtCmd::End { why });
    m.cmd(HOST, CtlCmd::SetLocked(true));
    m.pump();
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(m.focus(B), FocusView::Local);
    m.clean();

    // Izin dicabut: `EndPeer { Revoked }` mendahului, `PeerParams` menyusul.
    let why = EndReason::Revoked;
    let mut m = late_grant(TgtCmd::EndPeer { peer: B, why });
    m.cmd(
        HOST,
        CtlCmd::PeerParams {
            peer: B,
            gen: 1,
            input_ready: true,
            pointer_absolute: true,
            swap_ctrl_cmd: false,
            broadcast_approved: false,
            monitors: Vec::new(),
            shared: false,
        },
    );
    m.pump();
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(m.focus(B), FocusView::Local);
    m.clean();
}

#[test]
fn grant_queued_before_disabling_shared_does_not_outlive_it() {
    // Pengendali sudah menerima permintaan B, tetapi thread tujuan belum
    // memproses grant-nya ketika setelan dimatikan. Penghentian harus
    // menyusul grant itu di kanal yang sama.
    let mut m = Mesh::new(2);
    m.at(B).deaf = true;
    let tgt = m.at(HOST).tgt.clone();
    let paused = lock(&tgt);
    m.cmd(
        HOST,
        CtlCmd::SharedGrant {
            peer: B,
            gen: 1,
            purpose: FOLLOW,
        },
    );
    m.cmd(HOST, CtlCmd::SetShared(false));
    // Tunggu konfirmasi dari tujuan di belakang kedua perintah tadi.
    let (ack, reply) = mpsc::channel();
    let until = m.clock.now() + ms(500);
    m.cmd(
        HOST,
        CtlCmd::Fence {
            epoch: 1,
            until,
            ack,
        },
    );
    drop(paused);
    assert_eq!(reply.recv_timeout(ms(1000)), Ok((1, true)));
    m.cmd(HOST, CtlCmd::Unfence(1));
    m.pump();
    assert!(lock(&tgt).shared.is_empty());
    assert!(matches!(
        m.target_events(HOST).as_slice(),
        [
            TargetEvent::LeaseStarted {
                peer: B,
                shared: true,
                ..
            },
            TargetEvent::LeaseEnded {
                peer: B,
                why: EndReason::Released,
                shared: true,
                ..
            }
        ]
    ));
}

#[test]
fn lifecycle_fence_orders_worker_grants_and_ignores_stale_cancel() {
    let mut mesh = Mesh::new(2);
    let until = mesh.clock.now() + ms(500);
    let request = |mesh: &mut Mesh, epoch, until| {
        let (ack, reply) = mpsc::channel();
        mesh.cmd(HOST, CtlCmd::Fence { epoch, until, ack });
        reply
    };
    let expired = mesh.clock.now();
    assert_eq!(
        request(&mut mesh, 1, expired).recv_timeout(ms(1000)),
        Ok((1, false))
    );
    assert_eq!(
        request(&mut mesh, 2, until).recv_timeout(ms(1000)),
        Ok((2, true))
    );
    mesh.cmd(HOST, CtlCmd::Unfence(1));
    mesh.cmd(HOST, CtlCmd::Focus(FocusTarget::Peer(B), None));
    mesh.tgt_cmd(
        HOST,
        TgtCmd::Grant {
            peer: B,
            gen: 1,
            purpose: LeasePurpose::Focus,
            shared: false,
        },
    );
    assert!(mesh.at(HOST).ctl.router.is_local());
    assert!(lock(&mesh.at(HOST).tgt).lease.active_conn().is_none());
    mesh.cmd(HOST, CtlCmd::Unfence(2));
    mesh.cmd(
        HOST,
        CtlCmd::SharedGrant {
            peer: B,
            gen: 1,
            purpose: LeasePurpose::Follow,
        },
    );
    // The target must see the grant already sent by the controller before its fence.
    assert_eq!(
        request(&mut mesh, 3, until).recv_timeout(ms(1000)),
        Ok((3, false))
    );
    mesh.cmd(HOST, CtlCmd::Unfence(3));
}

#[test]
fn lifecycle_late_target_ack_stays_with_its_epoch() {
    let mut m = Mesh::new(2);
    let target = m.at(HOST).tgt.clone();
    let pause = lock(&target);
    let until = m.clock.now() + ms(500);
    let (ack, stale) = mpsc::channel();
    m.cmd(
        HOST,
        CtlCmd::Fence {
            epoch: 1,
            until,
            ack,
        },
    );
    assert_eq!(stale.try_recv(), Err(mpsc::TryRecvError::Empty));
    m.cmd(HOST, CtlCmd::Unfence(1));
    let (ack, current) = mpsc::channel();
    m.cmd(
        HOST,
        CtlCmd::Fence {
            epoch: 2,
            until,
            ack,
        },
    );
    drop(pause);
    assert_eq!(stale.recv_timeout(ms(1000)), Ok((1, true)));
    assert_eq!(current.recv_timeout(ms(1000)), Ok((2, true)));
    m.cmd(HOST, CtlCmd::Unfence(1));
    assert_eq!(lock(&target).fence, Some(2));
    m.cmd(HOST, CtlCmd::Unfence(2));
}

#[test]
fn lifecycle_rejects_shared_holder_with_follower_and_remote_follower() {
    let mut m = Mesh::settled(2);
    for host in [HOST, B] {
        let until = m.clock.now() + ms(500);
        let (ack, reply) = mpsc::channel();
        m.cmd(
            host,
            CtlCmd::Fence {
                epoch: 1,
                until,
                ack,
            },
        );
        assert_eq!(reply.recv_timeout(ms(1000)), Ok((1, false)));
        m.cmd(host, CtlCmd::Unfence(1));
    }
}

#[test]
fn expired_shared_focus_loses_local_rights_before_key_release_succeeds() {
    let mut m = Mesh::settled(2);
    m.motion(B, 3000, 0);
    if m.focus(HOST) != FocusView::Peer(B) {
        m.motion(B, 40, 0);
    }
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    m.input(HOST, KEY);
    assert_eq!(m.at(B).sink.inputs().last(), Some(&KEY));
    m.at(B).sink.fail_all_dispatch();
    m.at(HOST).deaf = true;
    m.advance(ms(1100));
    assert!(m.at(B).sink.dispatch_errors() > 0);
    let events = m.target_events(B);
    assert!(events.contains(&TargetEvent::SharedFocusEnded { peer: HOST, gen: 1 }));
    assert!(!events.iter().any(|ev| matches!(
        ev,
        TargetEvent::LeaseEnded {
            peer: HOST,
            shared: true,
            ..
        }
    )));
    assert!(lock(&m.at(B).tgt).shared.contains_key(&HOST));
    m.at(B).sink.clear_failure();
    m.advance(RELEASE_RETRY);
    assert_eq!(m.at(B).sink.inputs().last(), Some(&KEY_UP));
    assert!(m.target_events(B).contains(&TargetEvent::LeaseEnded {
        peer: HOST,
        gen: 1,
        why: EndReason::Expired,
        shared: true,
        interrupted_button: false,
    }));
}

#[test]
fn disabling_shared_retries_key_release_without_ending_classic_control() {
    let mut m = Mesh::settled(2);
    m.input(B, KEY);
    // Lease klasik masuk tidak menghalangi pelepasan pengikut. Abaikan
    // jawabannya di B karena lease klasik ini dibuat langsung di tujuan.
    m.at(B).deaf = true;
    m.tgt_cmd(
        HOST,
        TgtCmd::Grant {
            peer: B,
            gen: 1,
            purpose: LeasePurpose::Focus,
            shared: false,
        },
    );
    let classic = lock(&m.at(HOST).tgt).lease.active_id().unwrap();
    m.at(HOST).sink.fail_next_dispatch();
    m.cmd(HOST, CtlCmd::SetShared(false));
    m.pump();
    assert_eq!(m.at(HOST).sink.inputs(), [KEY]);
    assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1);
    assert!(matches!(
        m.target_events(HOST).last(),
        Some(TargetEvent::ReleaseFailed(_))
    ));
    assert!(!m
        .target_events(HOST)
        .iter()
        .any(|event| matches!(event, TargetEvent::LeaseEnded { shared: true, .. })));
    m.advance(RELEASE_RETRY);
    assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(lock(&m.at(HOST).tgt).lease.active_id(), Some(classic));
    assert_eq!(
        m.target_events(HOST).last(),
        Some(&TargetEvent::LeaseEnded {
            peer: B,
            gen: 1,
            why: EndReason::Released,
            shared: true,
            interrupted_button: false,
        })
    );
}

#[test]
fn shared_pointer_handoff_waits_for_a_failed_classic_key_release() {
    let mut rig = Rig::new(&[B]);
    rig.focus(B);
    rig.emit(KEY);
    let now = rig.clock.now();
    let n = rig.node(B);
    n.sink.fail_next_dispatch();
    n.tgt.on_in(
        TgtIn::Cmd(TgtCmd::End {
            why: EndReason::Takeover,
        }),
        now,
    );
    let handoff = |tgt: &mut Tgt, at| {
        let (ack, done) = mpsc::channel();
        tgt.on_in(TgtIn::Cmd(TgtCmd::EndShared { ack }), at);
        done.try_recv().unwrap()
    };
    assert_eq!(got(&n.sink), [KEY]);
    assert!(!handoff(&mut n.tgt, now));
    n.tgt.tick(now + RELEASE_RETRY);
    assert_eq!(got(&n.sink), [KEY, KEY_UP]);
    assert!(handoff(&mut n.tgt, now + RELEASE_RETRY));
}

#[test]
fn a_classically_controlled_host_refuses_to_stop_being_holder() {
    let mut m = Mesh::settled(2);
    // B membisu: `Grant` klasik tak diminta di bawah ini tidak ia jawab.
    m.at(B).deaf = true;
    let end_shared = |m: &mut Mesh| {
        let (ack, done) = mpsc::channel();
        m.tgt_cmd(HOST, TgtCmd::EndShared { ack });
        done.recv_timeout(ms(1000))
    };
    // Lease klasik masuk yang aktif di HOST (pengendali non-bersama).
    m.tgt_cmd(
        HOST,
        TgtCmd::Grant {
            peer: B,
            gen: 1,
            purpose: LeasePurpose::Focus,
            shared: false,
        },
    );
    assert!(lock(&m.at(HOST).tgt).lease.active_conn().is_some());
    // Menahan input HOST sekarang = suntikan klasik jatuh di layar yang
    // kursornya tersembunyi: ditolak, dan para pengikut tidak diusik.
    assert_eq!(end_shared(&mut m), Ok(false));
    assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1);
    // Lease klasik berakhir: berhenti menjadi pemegang berjalan lagi.
    let why = EndReason::Takeover;
    m.tgt_cmd(HOST, TgtCmd::End { why });
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    assert_eq!(end_shared(&mut m), Ok(true));
    assert!(lock(&m.at(HOST).tgt).shared.is_empty());
}

#[test]
fn broadcast_outcomes_to_a_shared_peer_stay_classic() {
    let (ev, rx) = EvTx::channel();
    let now = Instant::now();
    let mut belief = Shared::new(HOST);
    belief.set_enabled(true, now);
    belief.peer_up(B, now);
    let holder = Belief {
        epoch: 1,
        holder: Some(B),
    };
    belief.on_holder_msg(B, holder, now);
    let quiet = |belief: &mut Shared, purpose| {
        let expired = LeaseOutcome::Expired;
        Ctl::report(&ev, belief, true, false, B, 1, (7, purpose), expired, now);
        match rx.try_recv() {
            Ok(Ev::Ctl(CtlEvent::LeaseOutcome { quiet, .. })) => quiet,
            _ => panic!("LeaseOutcome tidak dipancarkan"),
        }
    };
    // Lease Broadcast ke peer bersama bukan lease pointer bersama: Notice
    // dan pengeluaran anggota tetap jalan, keyakinan tidak disentuh.
    let broadcast = LeasePurpose::Broadcast { monitor: 0 };
    assert!(!quiet(&mut belief, broadcast));
    assert!(belief.usable(B));
    // Pembanding: lease `Follow` ke peer yang sama diam dan hilang keras.
    assert!(quiet(&mut belief, FOLLOW));
    assert!(!belief.usable(B));
}

fn shared_return_after_lost_up(own_mouse: bool) {
    let mut mesh = Mesh::new(2);
    for id in [HOST, B] {
        mesh.cmd(id, CtlCmd::SharedOnly(false));
    }
    let pointer = |x| Captured::Pointer {
        x,
        y: 540,
        at: Instant::now(),
    };
    mesh.motion(B, -10, 0);
    mesh.emit(B, pointer(60));
    mesh.motion(B, -60, 0);
    mesh.emit(B, pointer(0));
    assert_eq!(mesh.focus(B), FocusView::Peer(HOST));

    // The local tap saw the press but lost its release. Only the OS probe
    // knows the button is up. Neither peer should receive a synthetic Up.
    mesh.input(HOST, Input::Down(Btn::Button(1)));
    mesh.at(HOST).src.set_any_held(false);
    if own_mouse {
        mesh.emit(HOST, pointer(1800));
        mesh.motion(HOST, 119, 0);
        mesh.emit(HOST, pointer(1919));
    } else {
        mesh.motion(B, -80, 0);
        mesh.motion(B, 100, 0);
    }
    assert_eq!(
        mesh.seen(B, HOST, |msg| matches!(
            msg,
            Message::LeaseRequest {
                purpose: LeasePurpose::Focus
            }
        )),
        1
    );
    assert_eq!(mesh.focus(HOST), FocusView::Peer(B));
    assert!(matches!(
        mesh.at(B).sink.inputs()[..],
        [Input::MoveTo { x: 0, .. }]
    ));
    mesh.clean();
}

#[test]
fn field_lost_up_own() {
    shared_return_after_lost_up(true);
}

#[test]
fn field_lost_up_follower() {
    shared_return_after_lost_up(false);
}

impl Rig {
    fn point(&mut self, x: i32, y: i32) {
        self.capture(Captured::Pointer {
            x,
            y,
            at: self.clock.now(),
        });
    }

    fn push_edge(&mut self) {
        self.point(1950, 450);
        self.capture(Captured::Input {
            input: Input::Motion { dx: 69, dy: 0 },
            at: self.clock.now(),
        });
        self.point(2019, 450);
    }

    fn edge_failures(&self) -> Vec<EdgeFailure> {
        self.events
            .iter()
            .filter_map(|e| match e {
                CtlEvent::EdgeFailed(reason) => Some(*reason),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn edge_notice_dwell_cooldown_and_success_reset() {
    let mut r = Rig::new(&[B]);
    r.src.set_any_held(true);
    r.push_edge();
    r.advance(ms(499));
    assert!(r.edge_failures().is_empty());
    r.advance(ms(1));
    assert_eq!(r.edge_failures(), [EdgeFailure::Held]);
    r.push_edge();
    r.advance(ms(500));
    assert_eq!(r.edge_failures().len(), 1);
    r.src.set_any_held(false);
    r.push_edge();
    assert_eq!(r.focus_now(), FocusView::Peer(B));
    r.cmd(CtlCmd::ReturnLocal);
    r.src.set_any_held(true);
    r.push_edge();
    r.advance(ms(500));
    assert_eq!(r.edge_failures(), [EdgeFailure::Held; 2]);
}

#[test]
fn edge_notice_escalates_repeated_held_and_resets_on_success() {
    let mut r = Rig::new(&[B]);
    r.src.set_any_held(true);
    let notices = |rig: &Rig| {
        rig.events
            .iter()
            .filter_map(|e| match e {
                CtlEvent::EdgeFailed(EdgeFailure::Held) => Some("first"),
                CtlEvent::RepeatedHeld => Some("repeated"),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for _ in 0..2 {
        r.push_edge();
        r.advance(ms(500));
    }
    assert_eq!(notices(&r), ["first"]);
    r.advance(ms(3500));
    r.push_edge();
    r.advance(ms(500));
    assert_eq!(notices(&r), ["first", "repeated"]);
    r.src.set_any_held(false);
    r.push_edge();
    assert_eq!(r.focus_now(), FocusView::Peer(B));
    r.cmd(CtlCmd::ReturnLocal);
    r.src.set_any_held(true);
    r.push_edge();
    r.advance(ms(500));
    assert_eq!(notices(&r), ["first", "repeated", "first"]);
}

#[test]
fn edge_notice_forgets_held_failures_after_a_quiet_interval() {
    let mut r = Rig::new(&[B]);
    r.src.set_any_held(true);
    for _ in 0..2 {
        r.push_edge();
        r.advance(ms(500));
    }
    r.advance(ms(30_000));
    r.push_edge();
    r.advance(ms(500));
    assert_eq!(r.edge_failures(), [EdgeFailure::Held; 2]);
}

#[test]
fn edge_notice_only_while_pushing_a_connected_segment() {
    let mut r = Rig::new(&[]);
    let mut offline = mon(B, "b0", 1920, 300, 1280, 600);
    offline.availability = Availability::Offline;
    r.cmd(CtlCmd::LayoutApplied {
        geometry: Geometry::new(vec![mon(HOST, "a0", 0, 0, 1920, 1080), offline]).unwrap(),
        local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
        peer_monitors: BTreeMap::new(),
    });
    r.point(1800, 300);
    r.point(2019, 300);
    r.advance(ms(600));
    r.push_edge();
    r.point(1900, 450);
    r.advance(ms(600));
    assert!(r.edge_failures().is_empty());
    r.push_edge();
    r.advance(ms(500));
    assert_eq!(r.edge_failures(), [EdgeFailure::Offline]);
}

#[test]
fn edge_notice_covers_mode_display_and_missing_absolute_entry() {
    for why in [
        EdgeFailure::Mode,
        EdgeFailure::Display,
        EdgeFailure::Relative,
    ] {
        let mut r = Rig::new(&[B]);
        match why {
            EdgeFailure::Mode => r.cmd(CtlCmd::SharedOnly(true)),
            EdgeFailure::Display => {
                let mut cmd = layout_cmd();
                if let CtlCmd::LayoutApplied { peer_monitors, .. } = &mut cmd {
                    peer_monitors.clear();
                }
                r.cmd(cmd);
            }
            _ => r.cmd(CtlCmd::PeerParams {
                peer: B,
                gen: 1,
                input_ready: true,
                pointer_absolute: false,
                swap_ctrl_cmd: false,
                broadcast_approved: true,
                monitors: Vec::new(),
                shared: false,
            }),
        }
        r.push_edge();
        r.advance(ms(500));
        assert_eq!(r.edge_failures(), [why]);
    }
}

#[test]
fn edge_notice_reports_failed_suppress_and_park_once() {
    for park in [false, true] {
        let mut r = Rig::new(&[B]);
        r.src.reject_park(park);
        r.src.reject_suppress(!park);
        r.push_edge();
        assert_eq!(
            r.edge_failures(),
            [if park {
                EdgeFailure::Park
            } else {
                EdgeFailure::Suppress
            }]
        );
        assert_eq!(r.focus_now(), FocusView::Local);
        assert!(r.node(B).sink.inputs().is_empty());
    }
}

#[test]
fn edge_notice_reports_only_the_current_request_failure() {
    for why in [
        EdgeFailure::Timeout,
        EdgeFailure::Offline,
        EdgeFailure::Layout,
        EdgeFailure::Denied(DenyReason::Busy),
    ] {
        let mut r = Rig::new(&[B]);
        r.node(B).hold = true;
        r.push_edge();
        match why {
            EdgeFailure::Timeout => r.advance(ms(500)),
            EdgeFailure::Offline => r.cmd(CtlCmd::PeerDown { peer: B, gen: 1 }),
            EdgeFailure::Layout => {
                let mut cmd = layout_cmd();
                if let CtlCmd::LayoutApplied { geometry, .. } = &mut cmd {
                    *geometry = Geometry::new(vec![
                        mon(HOST, "a0", 0, 0, 1920, 1080),
                        mon(B, "b0", 1920, 50, 1920, 1080),
                    ])
                    .unwrap();
                }
                r.cmd(cmd);
            }
            _ => {
                r.ctl.on_in(
                    CtlIn::Lease {
                        peer: B,
                        gen: 1,
                        item: LeaseItem::Msg(Message::LeaseDenied {
                            why: DenyReason::Busy,
                        }),
                    },
                    r.clock.now(),
                );
            }
        }
        r.pump();
        assert_eq!(r.focus_now(), FocusView::Local);
        assert_eq!(r.edge_failures(), [why]);
        assert!(!r.events.iter().any(|e| matches!(
            e,
            CtlEvent::Unavailable { .. }
                | CtlEvent::LeaseOutcome {
                    quiet: false,
                    outcome: LeaseOutcome::Denied(_) | LeaseOutcome::Expired,
                    ..
                }
        )));
    }
}

#[test]
fn edge_notice_for_lost_shared_handoff_keeps_automatic_follow_quiet() {
    let mut m = Mesh::settled(2);
    m.motion(B, 3000, 0);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    m.tgt_cmd(
        B,
        TgtCmd::End {
            why: EndReason::Takeover,
        },
    );
    assert!(m
        .at(HOST)
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::EdgeFailed(EdgeFailure::Interrupted))));
    assert!(!m
        .at(B)
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::EdgeFailed(_))));
}

fn direct_reversal(mouse: DeviceId) {
    let mut m = Mesh::new(2);
    for id in [HOST, B] {
        m.cmd(id, CtlCmd::SharedOnly(false));
    }
    for (x, dx) in [(60, -10), (0, -60)] {
        m.motion(B, dx, 0);
        m.emit(
            B,
            Captured::Pointer {
                x,
                y: 540,
                at: Instant::now(),
            },
        );
    }
    assert_eq!(m.focus(B), FocusView::Peer(HOST));
    assert_eq!(m.focus(HOST), FocusView::Local);
    // Stay clamped at the entry pixel. A single small sample could be noise.
    m.motion(mouse, 4, 0);
    if mouse == HOST {
        m.emit(
            HOST,
            Captured::Pointer {
                x: 1919,
                y: 540,
                at: Instant::now(),
            },
        );
    }
    assert_eq!(m.focus(HOST), FocusView::Local);
    m.motion(mouse, 4, 0);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    assert_eq!(m.focus(B), FocusView::Local);
    m.clean();
}

#[test]
fn direct_reversal_on_holder() {
    direct_reversal(HOST);
}

#[test]
fn direct_reversal_on_follower() {
    direct_reversal(B);
}

#[test]
fn edge_history_and_log_use_the_same_anonymous_held_sample() {
    use crate::engine::api::{PhysicalHeld, Settings};
    use crate::engine::diagnostics::{Diagnostics, Event};
    use crate::ports::HeldSummary;
    let (log, rx, _) = Diagnostics::channel();
    log.configure(&Settings::default());
    let mut r = Rig::with_log(
        &[B],
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        },
        log,
    );
    let summary = HeldSummary {
        non_modifiers: 2,
        stale: 1,
        modifiers: 0,
        button: false,
    };
    r.src.set_any_held(true);
    r.src.set_held_summary(Some(summary));
    r.emit(Input::Down(Btn::Key(87)));
    r.push_edge();
    for _ in 0..16 {
        r.point(2019, 450);
    }
    r.src.set_held_summary(None);
    r.advance(ms(500));
    let records = r.ctl.edge_attempts(r.clock.now());
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].held_summary, Some(summary));
    assert!(!format!("{records:?}").contains("87"));
    let held: Vec<_> = rx
        .try_iter()
        .filter_map(|(_, event)| match event {
            Event::HeldBlocked {
                tracked,
                physical,
                summary,
            } => Some((tracked, physical, summary)),
            _ => None,
        })
        .collect();
    assert_eq!(held, [(1, PhysicalHeld::Held, Some(summary))]);
}

#[test]
fn edge_history_bounds_and_redacts_held_attempts() {
    use crate::engine::api::*;
    let mut r = Rig::new(&[B]);
    r.src.set_any_held(true);
    r.emit(Input::Down(Btn::Key(53)));
    for _ in 0..66 {
        r.push_edge();
        r.advance(ms(500));
    }
    let records = r.ctl.edge_attempts(r.clock.now());
    assert_eq!(records.len(), 64);
    assert_eq!(records[0].offset_ms, 1000);
    assert_eq!(
        serde_json::to_value(records[63]).unwrap(),
        serde_json::json!({
            "offset_ms": 32500, "origin": "physical", "mode": "classic", "holder": "none",
            "state": "local", "armed": true, "segment_matched": true, "outward": true,
            "tracked_held": 1, "physical_held": "held", "generation": 1,
            "outcome": { "type": "failed", "reason": "held" }, "elapsed_ms": 500
        })
    );
    r.src.set_any_held(false);
    r.push_edge();
    let records = r.ctl.edge_attempts(r.clock.now());
    assert_eq!(records.len(), 64);
    let last = records.last().unwrap();
    assert_eq!(last.physical_held, PhysicalHeld::Clear);
    assert_eq!(last.tracked_held, 1);
    assert_eq!(last.outcome, EdgeOutcome::Entered);
}

#[test]
fn edge_history_distinguishes_injected_shared_entry() {
    use crate::engine::api::{EdgeMode, EdgeOrigin, EdgeOutcome, HolderRole};
    let mut m = Mesh::settled(2);
    m.motion(B, 3000, 0);
    let now = m.clock.now();
    let records = m.at(HOST).ctl.edge_attempts(now);
    let entry = records.last().expect("missing shared entry");
    assert_eq!(entry.origin, EdgeOrigin::Injected);
    assert_eq!(entry.mode, Some(EdgeMode::Shared));
    assert_eq!(entry.holder, HolderRole::Local);
    assert_eq!(entry.outcome, EdgeOutcome::Entered);
    m.clean();
}

#[test]
fn edge_history_keeps_the_failure_when_a_shared_session_is_replaced() {
    use crate::engine::api::EdgeOutcome;
    let mut m = Mesh::settled(2);
    m.motion(B, 3000, 0);
    assert_eq!(m.focus(HOST), FocusView::Peer(B));
    let mux = m.at(HOST).links[0].1.clone();
    m.cmd(
        HOST,
        CtlCmd::PeerUp(PeerUp {
            peer: B,
            gen: 2,
            mux,
            class: RouteClass::Fast,
            timing: LEASE_FAST_DEFAULT,
            input_ready: true,
            pointer_absolute: true,
            swap_ctrl_cmd: false,
            broadcast_approved: false,
            monitors: Vec::new(),
            shared: true,
        }),
    );
    m.pump();
    let now = m.clock.now();
    let records = m.at(HOST).ctl.edge_attempts(now);
    let entry = records.last().unwrap();
    assert_eq!(entry.generation, Some(1));
    assert_eq!(
        entry.outcome,
        EdgeOutcome::Failed {
            reason: EdgeFailure::Offline
        }
    );
    assert!(m
        .at(HOST)
        .events
        .iter()
        .any(|e| matches!(e, CtlEvent::EdgeFailed(EdgeFailure::Offline))));
}

#[test]
fn edge_history_records_timeout_when_a_command_wakes_before_the_timer() {
    use crate::engine::api::EdgeOutcome;
    let mut r = Rig::new(&[B]);
    r.node(B).hold = true;
    r.push_edge();
    r.clock.advance(ms(500));
    r.cmd(CtlCmd::BroadcastStop);
    let records = r.ctl.edge_attempts(r.clock.now());
    assert_eq!(
        records.last().unwrap().outcome,
        EdgeOutcome::Failed {
            reason: EdgeFailure::Timeout
        }
    );
    r.pump();
    assert_eq!(r.edge_failures(), [EdgeFailure::Timeout]);
}
