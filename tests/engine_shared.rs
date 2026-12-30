//! Tes integrasi pointer bersama: 2 dan 3 engine nyata yang SIMETRIS di loopback.
//! Harness: `tetituts::testkit::net` (`TestPeer`, `TcpRelay`); tiap pasangan saling
//! memberi izin kendali, tiap peer punya sumber pengamat pointer dan sink bermodel
//! pointer. "Kursor tersembunyi" diwakili `source.last_mode() == Suppress` (+
//! `hide_cursor_calls`), posisi pointer oleh `sink.pointer()`.
//! Jam nyata. Sinkronisasi lewat `poll_until`/`wait_state`; satu-satunya penantian
//! waktu tetap adalah jendela "tidak boleh terjadi" (`never`), pendek dan eksplisit.
#![cfg(feature = "net")]
// Linux belum mengiklankan `Caps::SHARED_POINTER`: di sana hanya tes klasik yang jalan.
#![cfg_attr(target_os = "linux", allow(dead_code, unused_imports))]

use std::path::PathBuf;
use std::time::{Duration, Instant};
use tetituts::engine::api::{
    codes, AppState, EngineCommand as Cmd, EngineEvent, FocusMode, FocusTarget, LayoutDoc,
    Persisted, Reply, Settings,
};
use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
use tetituts::lease::{Control, Input};
use tetituts::ports::{CaptureMode, Captured, ChordAction, SessionEvent};
use tetituts::proto::{Caps, DeviceId, Perms, LEASE_FAST_DEFAULT};
use tetituts::router::EdgeHold;
use tetituts::testkit::net::*;
use tetituts::testkit::SinkHandle;

#[cfg(not(target_os = "linux"))]
#[path = "engine_shared/traffic.rs"]
mod traffic;

const A: usize = 0;
const B: usize = 1;
const C: usize = 2;
const NAMES: [&str; 3] = ["a", "b", "c"];
const W: i32 = 1920;

const LEASE_LIFETIME: Duration = LEASE_FAST_DEFAULT.0;
/// Batas keras kriteria terima: kembali lokal (gagal-terbuka).
const TWO_SECONDS: Duration = Duration::from_secs(2);
/// Jendela pendek untuk menegaskan sesuatu TIDAK terjadi.
const QUIET: Duration = Duration::from_millis(300);
/// Jendela yang melewati coba-ulang follow pertama (1 s).
const PAST_RETRY: Duration = Duration::from_millis(1500);

const CTRL: u16 = 0xE0;
const CMD: u16 = 0xE3;
const KEY_C: u16 = 0x06;

fn key(n: u16) -> Input {
    Input::Down(Control::Key(n))
}

fn key_up(n: u16) -> Input {
    Input::Up(Control::Key(n))
}

fn control() -> Perms {
    Perms {
        control: true,
        ..Perms::default()
    }
}

/// Suntik input fisik di `p` (seolah tertangkap dari mouse/papan ketiknya).
fn type_on(p: &TestPeer, input: Input) {
    p.source.emit(Captured::Input {
        input,
        at: Instant::now(),
    });
}

fn motion(p: &TestPeer, dx: i32, dy: i32) {
    type_on(p, Input::Motion { dx, dy });
}

/// Posisi kursor fisik `p` seperti dilaporkan capture (hanya saat mengamati).
fn pointer_at(p: &TestPeer, x: i32, y: i32) {
    p.source.emit(Captured::Pointer {
        x,
        y,
        at: Instant::now(),
    });
}

/// Mouse `p` sendiri mendorong kursornya melewati tepi di `x_edge` (arah `dx`).
fn push_own_mouse_over_edge(p: &TestPeer, x_edge: i32, dx: i32) {
    pointer_at(p, x_edge - dx, 500);
    motion(p, dx, 0);
    pointer_at(p, x_edge, 500);
}

/// Input yang diterima sink, tanpa `MoveTo` penempatan masuk.
fn got(sink: &SinkHandle) -> Vec<Input> {
    sink.inputs()
        .into_iter()
        .filter(|i| !matches!(i, Input::MoveTo { .. }))
        .collect()
}

fn wait_got(sink: &SinkHandle, want: Input) -> bool {
    poll_until(WAIT, || got(sink).contains(&want))
}

/// `true` bila `cond` tetap salah selama `window` (pemantauan, bukan sinkronisasi).
fn never(window: Duration, mut cond: impl FnMut() -> bool) -> bool {
    !poll_until(window, &mut cond)
}

fn is_remote(s: &AppState, peer: DeviceId) -> bool {
    s.focus.mode == FocusMode::Remote && s.focus.peer == Some(peer)
}

fn is_local(s: &AppState) -> bool {
    s.focus.mode == FocusMode::Local
}

fn suppressed(p: &TestPeer) -> bool {
    p.source.last_mode() == Some(CaptureMode::Suppress)
}

/// Lokal dengan kursor terlihat dan input sendiri.
fn visible(p: &TestPeer) -> bool {
    !suppressed(p) && is_local(&p.state())
}

/// Ctrl+C di papan ketik `p`.
fn ctrl_c(p: &TestPeer) {
    for i in [key(CTRL), key(KEY_C), key_up(KEY_C), key_up(CTRL)] {
        type_on(p, i);
    }
}

fn set_shared(p: &TestPeer, on: bool) {
    let mut s = p.state().settings;
    s.shared_pointer = on;
    p.call_ok(Cmd::UpdateSettings(s));
}

/// `p` melihat `q` online dan, dari sisi `p`, `q` (tidak) ikut pointer bersama:
/// setelan `p` sendiri, cap `q`, dan izin kendali dua arah.
fn sees(p: &TestPeer, q: &TestPeer, shared: bool) -> bool {
    let s = p.state();
    s.peers.iter().any(|v| {
        v.id == q.id
            && v.online
            && (s.settings.shared_pointer
                && v.caps.contains(Caps::SHARED_POINTER)
                && v.my_perms.control
                && v.their_perms.control)
                == shared
    })
}

/// Pointer model sink `p` tiba di `at`.
fn wait_pointer(p: &TestPeer, at: (i32, i32)) {
    assert!(
        poll_until(WAIT, || p.sink.pointer() == Some(at)),
        "{}: pointer {:?}, seharusnya {at:?}",
        p.name,
        p.sink.pointer()
    );
}

/// Setelan (pointer bersama, peran pengendali) yang disemai sejak start. Peran
/// tidak diubah di tengah tes: perubahan peran/cap menyambung ulang semua sesi.
type Role = (bool, bool);
/// Pointer bersama tanpa peran pengendali: konfigurasi simetris yang diuji.
const SHARED: Role = (true, false);

fn opts(name: &str, (shared, controller): Role) -> PeerOpts {
    let mut settings = Settings::secure_defaults(name, 0, PathBuf::new());
    settings.shared_pointer = shared;
    settings.controller = controller;
    PeerOpts::new(name).persisted(Persisted {
        settings: Some(settings),
        ..Persisted::default()
    })
}

/// Pasangkan `guest` ke `host` lewat penerus (guest yang mendial) dan tunggu sesinya.
fn link(host: &TestPeer, guest: &TestPeer, host_perms: Perms, guest_perms: Perms) -> TcpRelay {
    let relay = TcpRelay::in_front_of(host);
    pair_with(
        host,
        guest,
        PairOpts {
            via: Some(relay.endpoint()),
            host_perms,
            guest_perms,
            make_controller: false,
        },
    );
    wait_session(host, guest);
    relay
}

/// Tata letak yang berlaku di `p`: (perangkat, x), terurut.
fn row(p: &TestPeer) -> Vec<(DeviceId, i32)> {
    let Reply::Layout { doc, .. } = p.call_ok(Cmd::GetLayout) else {
        panic!("GetLayout harus membalas Reply::Layout");
    };
    let mut v: Vec<_> = doc
        .devices
        .iter()
        .map(|d| (d.device.resolve(p.id), d.x))
        .collect();
    v.sort();
    v
}

/// Terapkan di `on` tata letak sebaris (layar 1920x1080 di `x` masing-masing) dan
/// tunggu sinkronisasi tata letak membawanya ke semua `peers` (tanpa tata letak
/// router menolak fokus dengan `NoGeometry`).
fn apply_row(on: &TestPeer, at: &[(DeviceId, i32)], peers: &[&TestPeer]) {
    let devices = at
        .iter()
        .map(|&(id, x)| LayoutDevice {
            device: if id == on.id {
                DeviceRef::SelfDevice
            } else {
                DeviceRef::Peer(id)
            },
            x,
            y: 0,
            monitors: vec![LayoutMonitor {
                id: "m0".into(),
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }],
        })
        .collect();
    on.call_ok(Cmd::ApplyLayout(LayoutDoc {
        devices,
        ..LayoutDoc::empty()
    }));
    let mut want = at.to_vec();
    want.sort();
    for p in peers {
        assert!(
            poll_until(WAIT, || row(p) == want),
            "{}: tata letak tidak tersinkron: {:?}",
            p.name,
            row(p)
        );
    }
}

/// Peer simetris; `links` = (host, guest, penerus di depan host).
struct Mesh {
    p: Vec<TestPeer>,
    links: Vec<(usize, usize, TcpRelay)>,
}

/// `roles[i]` = setelan peer `i`; `pairs` = (host, guest), izin kendali dua
/// arah. Berjajar kiri ke kanan a | b | c; sesi dan tata letak siap.
fn build(roles: &[Role], pairs: &[(usize, usize)]) -> Mesh {
    build_with(roles, pairs, EdgeHold::NONE)
}

fn build_with(roles: &[Role], pairs: &[(usize, usize)], edge_hold: EdgeHold) -> Mesh {
    build_with_opts(roles, pairs, |o| PeerOpts { edge_hold, ..o })
}

fn build_with_opts(
    roles: &[Role],
    pairs: &[(usize, usize)],
    mut adjust: impl FnMut(PeerOpts) -> PeerOpts,
) -> Mesh {
    let p: Vec<TestPeer> = roles
        .iter()
        .enumerate()
        .map(|(i, &role)| {
            let base = PeerOpts {
                edge_hold: EdgeHold::NONE,
                ..opts(NAMES[i], role)
            };
            TestPeer::start(adjust(base))
        })
        .collect();
    let links: Vec<_> = pairs
        .iter()
        .map(|&(h, g)| (h, g, link(&p[h], &p[g], control(), control())))
        .collect();
    for &(h, g) in pairs {
        let both = roles[h].0 && roles[g].0;
        for (x, y) in [(h, g), (g, h)] {
            assert!(
                poll_until(WAIT, || sees(&p[x], &p[y], both)),
                "{} tidak melihat {} (bersama={both}): {:?}",
                p[x].name,
                p[y].name,
                p[x].peer_view(p[y].id)
            );
        }
    }
    for (q, &(shared, controller)) in p.iter().zip(roles) {
        // Pointer bersama menjalankan sumber juga tanpa peran pengendali.
        let runs = controller || (shared && !cfg!(target_os = "linux"));
        assert!(
            poll_until(WAIT, || q.source.start_count() == u32::from(runs)),
            "{}: sumber",
            q.name
        );
    }
    let at: Vec<_> = p
        .iter()
        .enumerate()
        .map(|(i, q)| (q.id, W * i as i32))
        .collect();
    apply_row(&p[A], &at, &p.iter().collect::<Vec<_>>());
    for q in &p {
        q.take_events();
    }
    Mesh { p, links }
}

/// `n` peer, semua berpasangan, semua pointer bersama.
fn mesh(n: usize) -> Mesh {
    let pairs: Vec<_> = (0..n)
        .flat_map(|h| (h + 1..n).map(move |g| (h, g)))
        .collect();
    build(&vec![SHARED; n], &pairs)
}

impl Mesh {
    fn relay(&self, x: usize, y: usize) -> &TcpRelay {
        let (h, g) = (x.min(y), x.max(y));
        &self
            .links
            .iter()
            .find(|l| (l.0, l.1) == (h, g))
            .expect("pasangan tertaut")
            .2
    }

    fn describe(&self) -> String {
        self.p
            .iter()
            .map(|p| {
                format!(
                    "\n  {}: fokus={:?} mode={:?} event={:?}",
                    p.name,
                    p.state().focus,
                    p.source.modes(),
                    p.take_events()
                )
            })
            .collect()
    }

    /// KEADAAN AKHIR: `holder` satu-satunya yang lokal (kursor terlihat, input
    /// sendiri); tiap `followers` menahan inputnya (`Suppress`, kursor
    /// disembunyikan) dan meneruskannya ke `holder`.
    fn expect_roles(&self, holder: usize, followers: &[usize]) {
        let h = &self.p[holder];
        let ok = poll_until(WAIT, || {
            visible(h)
                && followers.iter().all(|&f| {
                    let p = &self.p[f];
                    suppressed(p)
                        && is_remote(&p.state(), h.id)
                        && p.source.hide_cursor_calls().last() == Some(&true)
                })
        });
        assert!(
            ok,
            "pemegang {} dengan pengikut {followers:?} tidak tercapai:{}",
            h.name,
            self.describe()
        );
    }

    /// `holder` memegang pointer dan SEMUA yang lain mengikutinya.
    fn expect_holder(&self, holder: usize) {
        let rest: Vec<usize> = (0..self.p.len()).filter(|&i| i != holder).collect();
        self.expect_roles(holder, &rest);
    }

    /// Tepat SATU pemegang, siapa pun dia, dan semua yang lain mengikutinya.
    fn expect_one_holder(&self) -> usize {
        let mut holder = None;
        let ok = poll_until(WAIT, || {
            holder = (0..self.p.len()).find(|&h| {
                visible(&self.p[h])
                    && (0..self.p.len()).filter(|&f| f != h).all(|f| {
                        suppressed(&self.p[f]) && is_remote(&self.p[f].state(), self.p[h].id)
                    })
            });
            holder.is_some()
        });
        assert!(ok, "tidak konvergen ke satu pemegang:{}", self.describe());
        holder.unwrap()
    }

    /// `A` mengklaim lewat gerakan fisik dan semua yang lain mengikutinya.
    fn settle_on_a(&self) {
        motion(&self.p[A], 20, 0);
        self.expect_holder(A);
    }

    /// Invarian keselamatan tiap tes: tidak ada `dispatch` yang tiba di sink
    /// selagi sumber host itu menahan input, dan tidak ada Notice (coba-ulang
    /// follow, serah-terima, dan kembali lokal semuanya diam).
    fn clean(&self) {
        for p in &self.p {
            assert_eq!(
                p.sink.suppressed_dispatches(),
                0,
                "{}: dispatch selagi Suppress: {:?}",
                p.name,
                p.sink.inputs()
            );
            let notices: Vec<_> = p
                .take_events()
                .into_iter()
                .filter(|e| matches!(e, EngineEvent::Notice { .. }))
                .collect();
            assert!(notices.is_empty(), "{}: {notices:?}", p.name);
        }
    }
}

// 1. Awal: kedua kursor terlihat sampai ada gerakan fisik.
#[test]
#[cfg(not(target_os = "linux"))]
fn startup_keeps_every_cursor_until_physical_motion_picks_the_holder() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    assert!(
        never(QUIET, || suppressed(a) || suppressed(b)),
        "belum ada pemegang: tidak ada yang boleh menahan input"
    );
    for p in &m.p {
        assert!(is_local(&p.state()));
        assert_eq!(p.source.hide_cursor_calls(), [true]);
        assert!(!p.state().settings.controller);
    }

    motion(a, 20, 0);
    m.expect_holder(A);
    assert_eq!(a.source.modes(), [], "pemegang tak pernah menahan input");
    // Pengikut tidak diposisikan dan pemegang tidak "dikendalikan" siapa pun.
    assert!(a.sink.inputs().is_empty());
    assert!(a.state().controlled_by.is_none());
    assert!(b.source.parks().is_empty());
    m.clean();
}

#[test]
#[cfg(not(target_os = "linux"))]
fn a_failed_capture_releases_followers_and_withdraws_shared_pointer() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(CTRL));
    assert!(wait_got(&a.sink, key(CTRL)));

    // The adapter still reports its static capabilities after its worker dies.
    a.source
        .emit(Captured::Stopped(tetituts::ports::StopReason::Fatal));
    assert!(
        poll_until(TWO_SECONDS, || visible(b) && visible(a)),
        "restore both cursors"
    );
    assert!(
        wait_got(&a.sink, key_up(CTRL)),
        "release the follower's modifier"
    );
    b.expect_state("no pointer handoff to a stopped source", |s| {
        s.peers
            .iter()
            .any(|p| p.id == a.id && p.online && !p.caps.contains(Caps::SHARED_POINTER))
    });
    assert!(never(QUIET, || suppressed(b)));
    assert!(a.take_events().iter().any(|e| matches!(
        e,
        EngineEvent::Notice {
            code: "capture_berhenti",
            ..
        }
    )));
    a.call_ok(Cmd::RetryCapture);
    b.expect_state("capture ready again", |s| {
        s.peers
            .iter()
            .any(|p| p.id == a.id && p.online && p.caps.contains(Caps::SHARED_POINTER))
    });
    assert!(a.call(Cmd::RetryCapture).is_err(), "no retry while running");
    m.settle_on_a();
    m.clean();
}

// 2. Mouse pengikut menggerakkan pointer pemegang.
#[test]
#[cfg(not(target_os = "linux"))]
fn follower_mouse_moves_the_pointer_on_the_holder() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    let (x, y) = a.sink.pointer().expect("monitor pemegang diketahui");

    // Satu per satu: gerakan yang masih antre boleh digabung di kawat.
    motion(b, 30, -20);
    wait_pointer(a, (x + 30, y - 20));
    motion(b, -5, 7);
    wait_pointer(a, (x + 25, y - 13));
    assert_eq!(
        a.sink.inputs(),
        [
            Input::Motion { dx: 30, dy: -20 },
            Input::Motion { dx: -5, dy: 7 }
        ]
    );
    // Gerakan pemegang sendiri tetap lokal: tidak sampai ke pengikut.
    motion(a, 9, 9);
    assert!(never(QUIET, || !b.sink.inputs().is_empty()));
    m.expect_holder(A);
    m.clean();
}

#[test]
#[cfg(not(target_os = "linux"))]
fn only_input_from_another_computer_keeps_a_shared_pointer_awake() {
    use std::sync::atomic::Ordering::SeqCst;
    let power = [CountingPower::default(), CountingPower::default()];
    let mut hints = power.iter().cloned();
    let m = build_with_opts(&[SHARED; 2], &[(A, B)], |o| o.power(hints.next().unwrap()));
    let (a, b) = (&m.p[A], &m.p[B]);
    let awake = || [&power[A], &power[B]].map(|p| p.awake.load(SeqCst));
    m.settle_on_a();
    // B holds its lease on A from now on, and A moves its own mouse.
    motion(a, 9, 9);
    assert!(never(QUIET, || awake() != [0, 0]), "{:?}", awake());
    assert_eq!(power[A].active.load(SeqCst), 1);

    motion(b, 30, -20);
    assert!(poll_until(WAIT, || awake() == [1, 1]), "{:?}", awake());
    b.shutdown();
    assert!(poll_until(WAIT, || awake() == [0, 0]), "{:?}", awake());
}

// 3. Papan ketik mengikuti pointer, termasuk chord pengubah dan tukar Ctrl/Cmd.
#[test]
#[cfg(not(target_os = "linux"))]
fn keyboard_follows_the_pointer_in_order_with_modifier_chords() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();

    type_on(b, key(4));
    type_on(b, key_up(4));
    ctrl_c(b);
    assert!(wait_got(&a.sink, key_up(CTRL)));
    assert_eq!(
        a.sink.take_inputs(),
        [
            key(4),
            key_up(4),
            key(CTRL),
            key(KEY_C),
            key_up(KEY_C),
            key_up(CTRL)
        ]
    );

    // Tukar Ctrl/Cmd untuk tujuan A (mis. B Windows, A macOS): Ctrl+C tiba sebagai Cmd+C.
    b.call_ok(Cmd::SetPeerOptions {
        peer: a.id,
        auto_connect: true,
        swap_ctrl_cmd: true,
    });
    ctrl_c(b);
    assert!(wait_got(&a.sink, key_up(CMD)));
    assert_eq!(
        a.sink.take_inputs(),
        [key(CMD), key(KEY_C), key_up(KEY_C), key_up(CMD)]
    );
    m.expect_holder(A);
    // Ketikan pemegang sendiri tidak diteruskan.
    type_on(a, key(9));
    type_on(a, key_up(9));
    assert!(never(QUIET, || !b.sink.inputs().is_empty()));

    // Pointer pindah ke B (chord di B): kini papan ketik A yang tiba di B.
    b.source.emit(Captured::Chord(ChordAction::ReturnLocal));
    m.expect_holder(B);
    ctrl_c(a);
    assert!(wait_got(&b.sink, key_up(CTRL)));
    assert_eq!(
        b.sink.take_inputs(),
        [key(CTRL), key(KEY_C), key_up(KEY_C), key_up(CTRL)]
    );
    assert!(a.sink.inputs().is_empty());
    m.clean();
}

#[test]
#[cfg(not(target_os = "linux"))]
fn reaching_the_edge_hands_off_only_after_a_steady_push() {
    // The app's own edge setting, which the other tests here turn off.
    let m = build_with(&[SHARED; 2], &[(A, B)], EdgeHold::RESPONSIVE);
    let a = &m.p[A];
    m.settle_on_a();
    for _ in 0..3 {
        push_own_mouse_over_edge(a, W - 1, 400);
        motion(a, 60, 0);
        pointer_at(a, W - 1, 500);
        motion(a, -400, 0);
        pointer_at(a, W - 401, 500);
    }
    assert!(never(QUIET, || is_remote(&a.state(), m.p[B].id)));
    pointer_at(a, W - 1, 500);
    assert!(poll_until(WAIT, || {
        motion(a, 5, 0);
        is_remote(&a.state(), m.p[B].id)
    }));
    m.expect_holder(B);
}

#[test]
#[cfg(not(target_os = "linux"))]
fn responsive_edges_round_trip_with_one_mouse_over_ble() {
    use tetituts::proto::RouteKind;
    use tetituts::testkit::{FakeBle, PipeOpts};

    let radio = FakeBle::new();
    radio.set_pipe_opts(PipeOpts {
        mtu: 185,
        jitter: Some(Duration::from_millis(2)),
        seed: 74,
        ..PipeOpts::default()
    });
    let start = |name| {
        TestPeer::start(PeerOpts {
            edge_hold: EdgeHold::RESPONSIVE,
            ..opts(name, SHARED).ble(radio.transport(name))
        })
    };
    let m = Mesh {
        p: vec![start("a"), start("b")],
        links: vec![],
    };
    let (a, b) = (&m.p[A], &m.p[B]);
    let id = ble_candidate_id(a, "b");
    pair_ble(b, a, &id, control(), control(), false, false);
    wait_session(a, b);
    apply_row(a, &[(a.id, 0), (b.id, W)], &[a, b]);
    m.settle_on_a();

    // A single overshoot must not change screens. Continue with A's mouse.
    push_own_mouse_over_edge(a, W - 1, 120);
    assert!(never(QUIET, || suppressed(a)));
    assert!(poll_until(WAIT, || {
        if suppressed(a) {
            return true;
        }
        motion(a, 8, 0);
        false
    }));
    m.expect_holder(B);
    // MoveTo encodes the entire monitor in 0..=u16::MAX.
    let landed = |p: &TestPeer, edge: u16| {
        p.sink
            .inputs()
            .iter()
            .any(|i| matches!(i, Input::MoveTo { x, .. } if *x == edge))
    };
    assert!(poll_until(WAIT, || landed(b, 0)));

    // A is now the follower. Bring the same mouse inside B before reversing.
    motion(a, 80, 0);
    assert!(poll_until(WAIT, || b
        .sink
        .pointer()
        .is_some_and(|(x, _)| x >= 80)));
    motion(a, -4000, 0);
    assert!(poll_until(WAIT, || {
        if visible(a) {
            return true;
        }
        motion(a, -8, 0);
        false
    }));
    m.expect_holder(A);
    assert!(poll_until(WAIT, || landed(a, u16::MAX)));
    assert_eq!(a.sink.pointer().map(|p| p.0), Some(W - 1));
    for (p, q) in [(a, b), (b, a)] {
        assert_eq!(
            p.peer_view(q.id).unwrap().route.unwrap().kind,
            RouteKind::Ble
        );
        assert_eq!(
            p.sink
                .inputs()
                .iter()
                .filter(|i| matches!(i, Input::MoveTo { .. }))
                .count(),
            1
        );
    }
    m.clean();
}

// 4. Serah-terima tepi didorong mouse PEMEGANG sendiri, bolak-balik.
#[test]
#[cfg(not(target_os = "linux"))]
fn edge_handoff_pushed_by_the_holders_own_mouse() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();

    // A -> B lewat tepi kanan A.
    push_own_mouse_over_edge(a, W - 1, 30);
    m.expect_holder(B);
    // `MoveTo` masuk menaruh pointer B di tepi kirinya, setinggi titik seberang.
    assert!(matches!(
        b.sink.inputs()[..],
        [Input::MoveTo {
            monitor: 0,
            x: 0,
            ..
        }]
    ));
    let (x, y) = b.sink.pointer().unwrap();
    assert_eq!(x, 0);
    assert!((y - 500).abs() <= 1, "y={y}");
    assert_eq!(a.source.parks(), [(W - 1, 500)]);
    // Peran berjalan ke arah baru: mouse dan papan ketik A kini milik B.
    motion(a, 40, 5);
    type_on(a, key(4));
    type_on(a, key_up(4));
    assert!(wait_got(&b.sink, key_up(4)));
    assert_eq!(
        got(&b.sink),
        [Input::Motion { dx: 40, dy: 5 }, key(4), key_up(4)]
    );
    assert_eq!(b.sink.pointer(), Some((40, y + 5)));
    type_on(b, key(5));
    type_on(b, key_up(5));
    assert!(never(QUIET, || !a.sink.inputs().is_empty()));

    // B -> A lewat tepi kiri B, didorong mouse B sendiri.
    push_own_mouse_over_edge(b, 0, -30);
    m.expect_holder(A);
    assert_eq!(a.sink.pointer().map(|p| p.0), Some(W - 1));
    type_on(b, key(6));
    assert!(wait_got(&a.sink, key(6)));
    type_on(b, key_up(6));
    assert!(wait_got(&a.sink, key_up(6)));
    m.clean();
}

// 5. Skenario utama: serah-terima tepi didorong mouse PENGIKUT.
#[test]
#[cfg(not(target_os = "linux"))]
fn edge_handoff_pushed_by_the_followers_mouse() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    let (_, y) = a.sink.pointer().unwrap();

    // Mouse B mendorong pointer (yang ada di A) melewati tepi kanan A, ke B.
    motion(b, 4000, 0);
    m.expect_holder(B);
    assert_eq!(a.sink.pointer(), Some((W - 1, y)), "dijepit di tepi A");
    let (bx, by) = b.sink.pointer().unwrap();
    assert_eq!(bx, 0, "pointer masuk di tepi kiri B");
    assert!((by - y).abs() <= 1, "by={by} y={y}");
    // B kini lokal: gerakannya sendiri tidak diteruskan, dan papan ketik A tiba di B.
    motion(b, 50, 0);
    type_on(a, key(4));
    type_on(a, key_up(4));
    assert!(wait_got(&b.sink, key_up(4)));
    assert_eq!(got(&b.sink), [key(4), key_up(4)]);
    assert_eq!(a.sink.inputs(), [Input::Motion { dx: 4000, dy: 0 }]);

    // Dan kembali: mouse A (kini pengikut) membawa pointer masuk ke B dulu (tepi
    // baru aktif lagi setelah kursor meninggalkannya), lalu melewati tepi kiri B.
    motion(a, 60, 0);
    wait_pointer(b, (60, by));
    motion(a, -4000, 0);
    m.expect_holder(A);
    assert_eq!(b.sink.pointer(), Some((0, by)));
    assert_eq!(a.sink.pointer().map(|p| p.0), Some(W - 1));
    type_on(b, key(5));
    assert!(wait_got(&a.sink, key(5)));
    type_on(b, key_up(5));
    assert!(wait_got(&a.sink, key_up(5)));
    m.clean();
}

// 5 (tambahan). Tangan pengguna masih menggerakkan mouse B selagi pointer
// diserahkan ke B: kursor B sendiri (posisi di tengah layar) terlihat lagi di antara
// "mengalah" dan `MoveTo` masuk. Penempatan masuk itu tidak boleh memantulkan
// pointer kembali ke A.
#[test]
#[cfg(not(target_os = "linux"))]
fn handoff_does_not_bounce_when_the_receivers_own_cursor_moved_first() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();

    motion(b, 4000, 0);
    // B mengalah (capture dilepas) sebelum `MoveTo` masuk menempuh jaringan:
    // tepat di celah itu satu posisi kursor fisik B tiba.
    // (Putaran rapat: `poll_until` terlalu kasar untuk celah ini.)
    let deadline = Instant::now() + WAIT;
    while suppressed(b) {
        assert!(Instant::now() < deadline, "B tidak mengalah");
        std::hint::spin_loop();
    }
    pointer_at(b, 700, 300);
    m.expect_holder(B);
    assert!(
        never(QUIET, || !visible(b) || a.sink.inputs().len() > 1),
        "pointer memantul kembali ke A:{}",
        m.describe()
    );
    // A tidak pernah menerima penempatan masuk (pointer tidak kembali ke sana).
    assert_eq!(a.sink.inputs(), [Input::Motion { dx: 4000, dy: 0 }]);
    assert_eq!(b.sink.pointer().map(|p| p.0), Some(0));
    type_on(a, key(4));
    type_on(a, key_up(4));
    assert!(wait_got(&b.sink, key_up(4)));
    m.clean();
}

// 6. Chord di pengikut, atau "kembali ke sini" dari tray/UI, menarik pointer.
#[test]
#[cfg(not(target_os = "linux"))]
fn chord_or_ui_return_on_a_follower_brings_the_pointer_to_it() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(4));
    assert!(wait_got(&a.sink, key(4)));

    b.source.emit(Captured::Chord(ChordAction::ReturnLocal));
    m.expect_holder(B);
    // Tuts yang masih ditahan B di A dilepas saat lease-nya berakhir.
    assert!(wait_got(&a.sink, key_up(4)));
    type_on(a, key(5));
    type_on(a, key_up(5));
    assert!(wait_got(&b.sink, key_up(5)));

    // Tray/UI di A: `Focus(Local)` selagi mengikuti = pointer kembali ke A.
    a.call_ok(Cmd::Focus(FocusTarget::Local));
    m.expect_holder(A);
    type_on(b, key(6));
    type_on(b, key_up(6));
    assert!(wait_got(&a.sink, key_up(6)));
    assert_eq!(got(&b.sink), [key(5), key_up(5)]);
    m.clean();
}

#[test]
#[cfg(not(target_os = "linux"))]
fn repeated_shared_recovery_releases_buttons_and_modifiers_before_switching_sides() {
    let m = mesh(2);
    m.settle_on_a();
    let controls = [Control::Key(CTRL), Control::Key(0xe1), Control::Button(1)];
    for turn in 0..8 {
        let h = turn % 2;
        let (holder, follower) = (&m.p[h], &m.p[1 - h]);
        for control in controls {
            type_on(follower, Input::Down(control));
        }
        assert!(wait_got(&holder.sink, Input::Down(controls[2])));
        // Both machines exercise the emergency shortcut and the UI action.
        if turn % 4 < 2 {
            follower
                .source
                .emit(Captured::Chord(ChordAction::ReturnLocal));
        } else {
            follower.call_ok(Cmd::Focus(FocusTarget::Local));
        }
        assert!(
            poll_until(TWO_SECONDS, || {
                visible(follower)
                    && controls
                        .iter()
                        .all(|c| got(&holder.sink).contains(&Input::Up(*c)))
            }),
            "turn {turn}: {}",
            m.describe()
        );
        m.expect_holder(1 - h);
        let inputs = holder.sink.take_inputs();
        for control in controls {
            for event in [Input::Down(control), Input::Up(control)] {
                assert_eq!(
                    inputs.iter().filter(|&&i| i == event).count(),
                    1,
                    "turn {turn}: {inputs:?}"
                );
            }
            type_on(follower, Input::Up(control));
        }
    }
    m.clean();
}

// `AppState.pointer_on`: kosong sampai ada pemegang, lalu sama di semua perangkat
// (pemegang melihat dirinya, pengikut melihat pemegang); hilang saat setelan mati.
#[test]
#[cfg(not(target_os = "linux"))]
fn app_state_reports_which_device_shows_the_pointer() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    assert!(m.p.iter().all(|p| p.state().pointer_on.is_none()));

    m.settle_on_a();
    for p in &m.p {
        p.expect_state("pointer di A", |s| s.pointer_on == Some(a.id));
    }
    assert!(a.state().controlled_by.is_none());

    b.call_ok(Cmd::Focus(FocusTarget::Local));
    m.expect_holder(B);
    for p in &m.p {
        p.expect_state("pointer di B", |s| s.pointer_on == Some(b.id));
    }

    set_shared(a, false);
    for p in &m.p {
        let s = p.expect_state("tanpa pemegang", |s| s.pointer_on.is_none());
        assert!(!serde_json::to_string(&s).unwrap().contains("pointer_on"));
    }
    m.clean();
}

#[test]
#[cfg(not(target_os = "linux"))]
fn lifecycle_explains_both_roles_and_allows_restart_after_sharing_ends() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    for (p, role) in [(a, "Another computer"), (b, "This computer")] {
        let e = p.call(Cmd::AcquireLifecycle).unwrap_err();
        assert_eq!(e.code, "sesi_aktif");
        assert!(
            e.message.contains(role) && e.message.contains("Shared pointer"),
            "{e}"
        );
    }
    // Both probes must leave the active session alone.
    m.expect_holder(A);
    set_shared(b, false);
    for p in [a, b] {
        assert!(poll_until(WAIT, || match p.call(Cmd::AcquireLifecycle) {
            Ok(Reply::LifecyclePermit { epoch }) => {
                p.call_ok(Cmd::ReleaseLifecycle(epoch));
                true
            }
            Err(e) if e.code == "sesi_aktif" => false,
            other => panic!("unexpected lifecycle result: {other:?}"),
        }));
    }
    m.clean();
}

// 7. Pemegang terkunci: pengikut gagal-terbuka dan tidak mengikuti lagi.
#[test]
#[cfg(not(target_os = "linux"))]
fn holder_lock_frees_followers_and_the_next_mouse_claims() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(4));
    assert!(wait_got(&a.sink, key(4)));
    assert!(poll_until(WAIT, || a.session.watcher_count() > 0));

    a.session.emit(SessionEvent::Locked);
    assert!(
        poll_until(TWO_SECONDS, || visible(b)
            && b.source.last_mode() == Some(CaptureMode::Observe)),
        "pengikut tidak kembali lokal dalam 2 detik:{}",
        m.describe()
    );
    assert!(wait_got(&a.sink, key_up(4)), "tuts tertahan dilepas");
    // Selama terkunci: tidak ada follow ulang (coba-ulang pertama jatuh di 1 s).
    assert!(
        never(PAST_RETRY, || suppressed(b) || suppressed(a)),
        "follow ulang ke pemegang yang terkunci"
    );
    type_on(b, key_up(4));
    type_on(b, key(5));
    type_on(b, key_up(5));
    assert!(never(QUIET, || got(&a.sink).contains(&key(5))));

    // Mouse pengikut berikutnya mengklaim; A (terkunci) belum mengikuti.
    motion(b, 20, 0);
    assert!(never(PAST_RETRY, || suppressed(a) || suppressed(b)));
    // Kunci dibuka: pemegang lama mengikuti pemegang baru.
    a.session.emit(SessionEvent::Unlocked);
    m.expect_holder(B);
    type_on(a, key(6));
    type_on(a, key_up(6));
    assert!(wait_got(&b.sink, key_up(6)));
    m.clean();
}

// 7 (tambahan). PENGIKUT terkunci: lokal tanpa klaim, mengikuti lagi saat dibuka.
#[test]
#[cfg(not(target_os = "linux"))]
fn follower_lock_returns_it_local_and_unlock_follows_again() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(4));
    assert!(wait_got(&a.sink, key(4)));
    assert!(poll_until(WAIT, || b.session.watcher_count() > 0));

    b.session.emit(SessionEvent::Locked);
    assert!(
        poll_until(TWO_SECONDS, || visible(b)
            && b.source.last_mode() == Some(CaptureMode::Observe)),
        "pengikut terkunci tidak kembali lokal:{}",
        m.describe()
    );
    assert!(wait_got(&a.sink, key_up(4)), "tuts tertahan dilepas");
    // Selama terkunci: tidak mengikuti, dan gerakan fisiknya bukan klaim.
    motion(b, 20, 0);
    assert!(never(PAST_RETRY, || suppressed(b) || suppressed(a)));

    b.session.emit(SessionEvent::Unlocked);
    m.expect_holder(A);
    type_on(b, key_up(4));
    type_on(b, key(5));
    assert!(wait_got(&a.sink, key(5)));
    type_on(b, key_up(5));
    assert!(wait_got(&a.sink, key_up(5)));
    m.clean();
}

// 7 (tambahan). Terkunci, tidur, lalu bangun DI LAYAR KUNCI: `DidWake` saja
// belum membuka. Perangkat itu tidak mengikuti dan tidak diikuti sampai `Unlocked`.
#[test]
#[cfg(not(target_os = "linux"))]
fn wake_at_the_lock_screen_keeps_the_device_out_until_it_is_unlocked() {
    use SessionEvent::{DidWake, Locked, Unlocked, WillSleep};
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    assert!(poll_until(WAIT, || a.session.watcher_count() > 0
        && b.session.watcher_count() > 0));

    // Pengikut.
    for ev in [Locked, WillSleep, DidWake] {
        b.session.emit(ev);
    }
    assert!(
        poll_until(TWO_SECONDS, || visible(b)),
        "pengikut terkunci tidak kembali lokal:{}",
        m.describe()
    );
    assert!(
        never(PAST_RETRY, || suppressed(b)),
        "mengikuti dari layar kunci"
    );
    b.session.emit(Unlocked);
    m.expect_holder(A);

    // Pemegang: pengikutnya bebas dan tidak diterima lagi; klaim B selagi A
    // masih di layar kunci tidak membuat A mengikuti.
    for ev in [Locked, WillSleep, DidWake] {
        a.session.emit(ev);
    }
    assert!(
        poll_until(TWO_SECONDS, || visible(b)),
        "pengikut tidak kembali lokal:{}",
        m.describe()
    );
    assert!(
        never(PAST_RETRY, || suppressed(a) || suppressed(b)),
        "pemegang di layar kunci diikuti lagi"
    );
    motion(b, 20, 0);
    assert!(
        never(PAST_RETRY, || suppressed(a) || suppressed(b)),
        "mengikuti dari layar kunci"
    );
    a.session.emit(Unlocked);
    m.expect_holder(B);
    m.clean();
}

// 9 (tambahan). Izin kendali dicabut di tengah jalan, lalu diberikan lagi.
#[test]
#[cfg(not(target_os = "linux"))]
fn revoking_control_ends_the_follow_and_regranting_restores_it() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(4));
    assert!(wait_got(&a.sink, key(4)));

    a.call_ok(Cmd::SetPerms {
        peer: b.id,
        perms: Perms::default(),
    });
    assert!(
        poll_until(TWO_SECONDS, || visible(b)
            && b.source.last_mode() == Some(CaptureMode::Observe)),
        "pengikut tanpa izin tidak kembali lokal:{}",
        m.describe()
    );
    assert!(wait_got(&a.sink, key_up(4)), "tuts tertahan dilepas");
    assert!(poll_until(WAIT, || sees(a, b, false) && sees(b, a, false)));
    // Without mutual permission neither device may suppress the other's input.
    // Local motion can still claim a holder while the old holder is unavailable.
    type_on(b, key_up(4));
    motion(b, 20, 0);
    motion(a, 20, 0);
    assert!(never(PAST_RETRY, || suppressed(a) || suppressed(b)));

    a.call_ok(Cmd::SetPerms {
        peer: b.id,
        perms: control(),
    });
    // A motion claim made during revocation can win when permissions return.
    // Verify convergence and restored input routing for whichever holder wins.
    let holder = m.expect_one_holder();
    let (holder, follower) = (&m.p[holder], &m.p[1 - holder]);
    type_on(follower, key(5));
    assert!(wait_got(&holder.sink, key(5)));
    type_on(follower, key_up(5));
    assert!(wait_got(&holder.sink, key_up(5)));
    m.clean();
}

// 8a. Tautan beku melebihi masa lease, lalu pulih.
#[test]
#[cfg(not(target_os = "linux"))]
fn link_freeze_frees_both_sides_and_thaw_converges_again() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(4));
    assert!(wait_got(&a.sink, key(4)));

    m.relay(A, B).freeze_all();
    let frozen_at = Instant::now();
    assert!(
        poll_until(TWO_SECONDS, || visible(b)
            && visible(a)
            && got(&a.sink).contains(&key_up(4))),
        "tidak gagal-terbuka dalam 2 detik:{}",
        m.describe()
    );
    assert!(frozen_at.elapsed() > LEASE_LIFETIME);
    assert_eq!(b.source.last_mode(), Some(CaptureMode::Observe));

    m.relay(A, B).thaw_all();
    // Pulih: kembali ke tepat satu pemegang (A masih pemegang yang diyakini).
    m.expect_holder(A);
    type_on(b, key_up(4));
    type_on(b, key(5));
    assert!(wait_got(&a.sink, key(5)));
    type_on(b, key_up(5));
    assert!(wait_got(&a.sink, key_up(5)));
    m.clean();
}

// 8a (tambahan). Mouse pengikut disentuh selagi tautan beku: klaim itu yang
// menang setelah pulih, bukan pengumuman ulang pemegang lama.
#[test]
#[cfg(not(target_os = "linux"))]
fn claim_made_during_a_link_freeze_wins_after_thaw() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();

    m.relay(A, B).freeze_all();
    assert!(
        poll_until(TWO_SECONDS, || visible(b)),
        "tidak gagal-terbuka dalam 2 detik:{}",
        m.describe()
    );
    // Pemegang hilang keras: tidak ada coba-ulang; mouse B mengklaim.
    assert!(never(PAST_RETRY, || suppressed(b)));
    motion(b, 20, 0);
    assert!(never(QUIET, || suppressed(a) || suppressed(b)));

    m.relay(A, B).thaw_all();
    m.expect_holder(B);
    type_on(a, key(4));
    assert!(wait_got(&b.sink, key(4)));
    type_on(a, key_up(4));
    assert!(wait_got(&b.sink, key_up(4)));
    m.clean();
}

// 8 (tambahan). Tautan putus lalu tersambung ulang: sesi baru, follow lagi.
#[test]
#[cfg(not(target_os = "linux"))]
fn link_cut_frees_the_follower_and_the_new_session_follows_again() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    type_on(b, key(4));
    assert!(wait_got(&a.sink, key(4)));

    m.relay(A, B).cut();
    // Lokal dulu (entri mode kedua; sesudahnya ia segera mengikuti lagi).
    assert!(
        poll_until(TWO_SECONDS, || b.source.modes().get(1)
            == Some(&CaptureMode::Observe)),
        "pengikut tidak kembali lokal dalam 2 detik:{}",
        m.describe()
    );
    assert!(wait_got(&a.sink, key_up(4)), "tuts sesi lama dilepas");
    // Sesi baru ke pemegang yang sama: mengikuti lagi tanpa klaim baru.
    m.expect_holder(A);
    type_on(b, key_up(4));
    type_on(b, key(5));
    assert!(wait_got(&a.sink, key(5)));
    type_on(b, key_up(5));
    assert!(wait_got(&a.sink, key_up(5)));
    m.clean();
}

// 8 (tambahan). Dua PC: mouse pengikut disentuh selagi sesi ke pemegang (satu-
// satunya peer) PUTUS. Klaim itu yang berlaku saat sesi baru tersambung: input
// pengguna yang sedang bekerja di B tidak direbut pemegang lama.
#[test]
#[cfg(not(target_os = "linux"))]
fn claim_made_while_the_only_holder_is_offline_wins_after_reconnect() {
    let m = mesh(2);
    let (a, b) = (&m.p[A], &m.p[B]);
    m.settle_on_a();
    let offline =
        |p: &TestPeer, q: &TestPeer| p.state().peers.iter().all(|v| v.id != q.id || !v.online);

    m.relay(A, B).refuse(true);
    m.relay(A, B).cut();
    assert!(
        poll_until(TWO_SECONDS, || visible(b) && offline(b, a)),
        "pengikut tidak kembali lokal dalam 2 detik:{}",
        m.describe()
    );
    // Jendela ini juga melewati masa buang gerakan antre (150 ms) sejak lokal.
    assert!(never(QUIET, || !offline(b, a) || suppressed(b)));
    motion(b, 20, 0);

    m.relay(A, B).refuse(false);
    m.expect_holder(B);
    type_on(a, key(4));
    assert!(wait_got(&b.sink, key(4)));
    type_on(a, key_up(4));
    assert!(wait_got(&b.sink, key_up(4)));
    m.clean();
}

// 8b. Pemegang berhenti (aplikasi ditutup): yang lain gagal-terbuka, lalu mouse
// berikutnya yang disentuh menjadi pemegang baru.
#[test]
#[cfg(not(target_os = "linux"))]
fn holder_shutdown_frees_the_followers_within_two_seconds() {
    let m = mesh(3);
    let (a, b, c) = (&m.p[A], &m.p[B], &m.p[C]);
    m.settle_on_a();

    let stopped_at = Instant::now();
    a.shutdown();
    let left = TWO_SECONDS.saturating_sub(stopped_at.elapsed());
    assert!(
        poll_until(left, || [b, c].iter().all(
            |p| visible(p) && p.source.last_mode() == Some(CaptureMode::Observe)
        )),
        "pengikut tidak kembali lokal dalam 2 detik:{}",
        m.describe()
    );
    // Pemegang hilang: tidak ada follow ulang dan tidak ada yang mengklaim sendiri.
    assert!(never(PAST_RETRY, || suppressed(b) || suppressed(c)));
    motion(b, 20, 0);
    m.expect_roles(B, &[C]);
    type_on(c, key(4));
    assert!(wait_got(&b.sink, key(4)));
    type_on(c, key_up(4));
    assert!(wait_got(&b.sink, key_up(4)));
    m.clean();
}

/// Mematikan pointer bersama saat pemegang A juga dikendalikan C secara
/// klasik melepas B tanpa menunggu penyambungan ulang karena perubahan cap.
#[test]
#[cfg(not(target_os = "linux"))]
fn disabling_shared_releases_the_follower_during_classic_control() {
    let m = build(&[SHARED, SHARED, (false, true)], &[(A, B), (A, C), (B, C)]);
    let (a, b, c) = (&m.p[A], &m.p[B], &m.p[C]);
    motion(a, 10, 0);
    m.expect_roles(A, &[B]);
    c.call_ok(Cmd::Focus(FocusTarget::Peer(a.id)));
    c.expect_state("C mengendalikan A", |s| is_remote(s, a.id));
    a.expect_state("lease klasik aktif", |s| {
        s.controlled_by.is_some_and(|v| v.peer == c.id)
    });
    assert!(suppressed(b));
    // B dan C menahan Shift yang sama. Tuts sesudahnya menandai bahwa
    // masing-masing Down sudah diproses sebelum pengaturan diubah.
    let shift = 0xE1;
    type_on(b, key(shift));
    type_on(b, key(7));
    assert!(wait_got(&a.sink, key(7)));
    type_on(c, key(shift));
    type_on(c, key(5));
    type_on(c, key_up(5));
    assert!(wait_got(&a.sink, key_up(5)));

    set_shared(a, false);
    assert!(
        poll_until(Duration::from_secs(1), || {
            visible(b) && got(&a.sink).contains(&key_up(7))
        }),
        "pengikut atau tutsnya belum dilepas:{}",
        m.describe()
    );
    type_on(b, key_up(7));
    type_on(b, key_up(shift));
    type_on(b, key(9));
    type_on(b, key_up(9));
    // Wait for A to refresh its capabilities with B. Otherwise the test can
    // finish before the same refresh interrupts C's classic control session.
    assert!(poll_until(WAIT, || sees(b, a, false)));
    assert!(is_remote(&c.state(), a.id), "{}", m.describe());
    type_on(c, key(8));
    type_on(c, key_up(8));
    assert!(wait_got(&a.sink, key_up(8)), "kendali klasik terputus");
    assert!(!got(&a.sink).contains(&key_up(shift)));
    type_on(c, key_up(shift));
    assert!(wait_got(&a.sink, key_up(shift)));
    let shifts: Vec<_> = got(&a.sink)
        .into_iter()
        .filter(|i| *i == key(shift) || *i == key_up(shift))
        .collect();
    assert_eq!(shifts, [key(shift), key_up(shift)]);
    assert!(never(QUIET, || got(&a.sink).contains(&key(9))));
    c.call_ok(Cmd::Focus(FocusTarget::Local));
    assert!(poll_until(WAIT, || c.state().peers.iter().any(|v| {
        v.id == a.id && v.online && !v.caps.contains(Caps::SHARED_POINTER)
    })));
    m.clean();
}

/// Skenario 9: setelan dimatikan di `off` (pengikut atau pemegang): keduanya lokal, cap
/// hilang setelah sesi tersambung ulang, dan sesudahnya perilaku klasik.
#[cfg(not(target_os = "linux"))]
fn setting_off(off: usize) {
    // Yang tetap menyala juga pengendali klasik (untuk bagian akhir tes).
    let mut roles = [SHARED; 2];
    roles[1 - off].1 = true;
    let m = build(&roles, &[(A, B)]);
    m.settle_on_a();
    let (x, y) = (&m.p[off], &m.p[1 - off]);

    set_shared(x, false);
    // Segera, bukan baru saat sesi tersambung ulang (polling cap, sampai 2 s):
    // pemegang yang mematikan melepas pengikutnya saat itu juga.
    assert!(
        poll_until(Duration::from_secs(1), || !suppressed(y)),
        "lawan masih menahan input:{}",
        m.describe()
    );
    // Yang mematikan: lokal seketika, sumbernya (tanpa peran pengendali) berhenti.
    // (`sees(y, x, false)` di bawah = sesi BARU: cap datang dari `Hello` barunya.)
    assert!(
        poll_until(TWO_SECONDS, || visible(x) && x.source.is_stopped()),
        "yang mematikan tidak segera lokal:{}",
        m.describe()
    );
    assert_eq!(x.source.hide_cursor_calls().last(), Some(&false));
    // Lawannya kembali lokal; cap pointer bersama hilang di kedua sisi.
    assert!(
        poll_until(WAIT, || visible(y)
            && sees(y, x, false)
            && sees(x, y, false)),
        "lawan tidak kembali lokal:{}",
        m.describe()
    );
    // Tidak ada lagi yang mengikuti: gerakan fisik bukan klaim, input tetap lokal.
    motion(y, 20, 0);
    type_on(y, key(4));
    type_on(y, key_up(4));
    assert!(never(PAST_RETRY, || suppressed(x)
        || suppressed(y)
        || !got(&x.sink).is_empty()));
    assert!(m.p.iter().all(|p| is_local(&p.state())));
    m.clean();

    // Perilaku klasik: yang mematikan bukan pengendali; lease klasik dari
    // pengendali ke peer yang kini non-bersama berjalan seperti biasa.
    let err = x
        .call(Cmd::Focus(FocusTarget::Peer(y.id)))
        .expect_err("bukan pengendali");
    assert_eq!(err.code, codes::NOT_CONTROLLER, "{err}");
    y.call_ok(Cmd::Focus(FocusTarget::Peer(x.id)));
    y.expect_state("fokus klasik", |s| is_remote(s, x.id));
    x.expect_state("dikendalikan (lease klasik)", |s| {
        s.controlled_by.is_some_and(|c| c.peer == y.id)
    });
    type_on(y, key(7));
    assert!(wait_got(&x.sink, key(7)));
    type_on(y, key_up(7));
    assert!(wait_got(&x.sink, key_up(7)));
    y.call_ok(Cmd::Focus(FocusTarget::Local));
    x.expect_state("lease klasik berakhir", |s| s.controlled_by.is_none());
    assert!(poll_until(WAIT, || visible(y)));
    m.clean();
}

#[test]
#[cfg(not(target_os = "linux"))]
fn setting_turned_off_on_the_follower_returns_both_to_classic() {
    setting_off(B);
}

#[test]
#[cfg(not(target_os = "linux"))]
fn setting_turned_off_on_the_holder_returns_both_to_classic() {
    setting_off(A);
}

// 10. Tiga engine, semua saling berpasangan.
#[test]
#[cfg(not(target_os = "linux"))]
fn three_peers_follow_one_holder_and_hand_off_between_them() {
    let m = mesh(3);
    let (a, b, c) = (&m.p[A], &m.p[B], &m.p[C]);
    m.settle_on_a();
    let (x, y) = a.sink.pointer().unwrap();

    // B dan C mengikuti A serentak: keduanya mengetik dan menggerakkan pointer A.
    type_on(b, key(5));
    type_on(c, key(6));
    assert!(wait_got(&a.sink, key(5)) && wait_got(&a.sink, key(6)));
    type_on(b, key_up(5));
    type_on(c, key_up(6));
    motion(b, 10, 4);
    motion(c, -3, 6);
    wait_pointer(a, (x + 7, y + 10));
    assert!(wait_got(&a.sink, key_up(5)) && wait_got(&a.sink, key_up(6)));
    assert!(b.sink.inputs().is_empty() && c.sink.inputs().is_empty());

    // Serah-terima A -> B, didorong mouse C melewati tepi kanan A.
    motion(c, 4000, 0);
    m.expect_holder(B);
    assert_eq!(b.sink.pointer().map(|p| p.0), Some(0));
    // C kini mengikuti B: ketikan C dan A tiba di B, bukan di A.
    let at_a = a.sink.inputs().len();
    type_on(c, key(7));
    type_on(a, key(8));
    assert!(wait_got(&b.sink, key(7)) && wait_got(&b.sink, key(8)));
    type_on(c, key_up(7));
    type_on(a, key_up(8));
    assert!(wait_got(&b.sink, key_up(7)) && wait_got(&b.sink, key_up(8)));
    assert_eq!(a.sink.inputs().len(), at_a);
    assert!(c.sink.inputs().is_empty());

    // Lanjut B -> C, didorong mouse A: masuk ke B dulu, lalu melewati tepi kanannya.
    let (_, by) = b.sink.pointer().unwrap();
    motion(a, 900, 0);
    wait_pointer(b, (900, by));
    motion(a, 4000, 0);
    m.expect_holder(C);
    assert_eq!(c.sink.pointer().map(|p| p.0), Some(0));
    type_on(b, key(9));
    assert!(wait_got(&c.sink, key(9)));
    type_on(b, key_up(9));
    assert!(wait_got(&c.sink, key_up(9)));
    m.clean();
}

// 10 (tambahan). Pemegang lama berhenti menjadi pemegang selagi pengikut KETIGA
// masih menahan tuts di sana: tuts itu dilepas sebelum pemegang lama menahan input.
#[test]
#[cfg(not(target_os = "linux"))]
fn third_followers_held_key_is_released_before_the_old_holder_suppresses() {
    let m = mesh(3);
    let (a, b, c) = (&m.p[A], &m.p[B], &m.p[C]);
    m.settle_on_a();
    type_on(c, key(6));
    assert!(wait_got(&a.sink, key(6)));

    // C belum mendengar klaim B (B -> C tertahan), jadi lease C di A masih hidup
    // saat A mulai mengikuti B: A sendiri yang mengakhirinya.
    m.relay(B, C).freeze(Dir::ToClient);
    b.source.emit(Captured::Chord(ChordAction::ReturnLocal));
    m.expect_roles(B, &[A]);
    assert!(wait_got(&a.sink, key_up(6)), "tuts C di A tidak dilepas");
    m.relay(B, C).thaw(Dir::ToClient);
    // C melepas tutsnya secara fisik, lalu ikut pemegang baru.
    type_on(c, key_up(6));
    m.expect_holder(B);
    assert_eq!(got(&a.sink), [key(6), key_up(6)]);
    type_on(c, key(7));
    assert!(wait_got(&b.sink, key(7)));
    type_on(c, key_up(7));
    assert!(wait_got(&b.sink, key_up(7)));
    m.clean();
}

// 10 (tambahan). Klaim serentak: epoch seri diputus id, tetap tepat satu pemegang.
#[test]
#[cfg(not(target_os = "linux"))]
fn simultaneous_claims_converge_to_exactly_one_holder() {
    let m = mesh(3);
    for p in &m.p {
        motion(p, 20, 0);
    }
    let h = m.expect_one_holder();
    // Yang menang benar-benar menerima input kedua pengikutnya.
    let followers: Vec<&TestPeer> = (0..3).filter(|&i| i != h).map(|i| &m.p[i]).collect();
    for (n, f) in followers.iter().enumerate() {
        let k = 4 + n as u16;
        type_on(f, key(k));
        type_on(f, key_up(k));
        assert!(wait_got(&m.p[h].sink, key_up(k)), "{} -> pemegang", f.name);
        assert!(f.sink.inputs().is_empty());
    }
    m.expect_holder(h);
    m.clean();
}

// 11. Tiga engine, C hanya berpasangan dengan A (hub).
#[test]
#[cfg(not(target_os = "linux"))]
fn hub_spoke_stays_usable_and_idle_when_it_cannot_reach_the_holder() {
    let m = build(&[SHARED; 3], &[(A, B), (A, C)]);
    let (a, b, c) = (&m.p[A], &m.p[B], &m.p[C]);
    m.settle_on_a();

    // Pointer pindah ke B, yang tidak dikenal C: A mengikuti B, C tinggal lokal.
    b.source.emit(Captured::Chord(ChordAction::ReturnLocal));
    m.expect_roles(B, &[A]);
    assert!(
        poll_until(TWO_SECONDS, || visible(c)
            && c.source.last_mode() == Some(CaptureMode::Observe)),
        "C tidak kembali lokal:{}",
        m.describe()
    );
    // Diam: tidak berkedip (tanpa perubahan mode capture) melewati coba-ulang.
    let modes = c.source.modes().len();
    assert!(
        never(Duration::from_millis(2500), || c.source.modes().len()
            != modes),
        "C berkedip: {:?}",
        c.source.modes()
    );
    // Tetap dapat dipakai: inputnya sendiri lokal.
    type_on(c, key(4));
    type_on(c, key_up(4));
    assert!(never(QUIET, || !a.sink.inputs().is_empty()
        || !b.sink.inputs().is_empty()));
    m.expect_roles(B, &[A]);

    // Mouse C mengklaim: A (yang mengenal C) berpindah mengikuti C.
    motion(c, 20, 0);
    m.expect_roles(C, &[A]);
    type_on(a, key(5));
    type_on(a, key_up(5));
    assert!(wait_got(&c.sink, key_up(5)));
    assert!(visible(b), "B tidak dapat mengikuti C: tetap lokal");
    m.clean();
}

/// Penolakan lease klasik dari tujuan dengan alasan `why`.
fn expect_denied(controller: &TestPeer, why: &str) {
    controller.expect_event(&format!("tujuan menolak: {why}"), |e| match e {
        EngineEvent::Notice { code, message }
            if *code == "fokus_tidak_tersedia" && message.contains(why) =>
        {
            Some(())
        }
        _ => None,
    });
}

// 12. Setelan MATI di semua: perilaku klasik tidak berubah (dan H5 tetap menolak).
#[test]
fn setting_off_everywhere_keeps_classic_behaviour() {
    let (ctl, plain) = ((false, true), (false, false));
    let m = build(&[ctl, ctl, plain], &[(A, B), (A, C), (B, C)]);
    let (a, b, c) = (&m.p[A], &m.p[B], &m.p[C]);
    assert_eq!(a.source.hide_cursor_calls(), [false]);
    assert!(m.p.iter().all(|p| p
        .state()
        .peers
        .iter()
        .all(|v| !v.caps.contains(Caps::SHARED_POINTER))));

    // Gerakan fisik bukan klaim: tidak ada yang mengikuti siapa pun.
    motion(a, 20, 0);
    motion(b, 20, 0);
    assert!(never(PAST_RETRY, || m.p.iter().any(suppressed)));

    // Fokus klasik A -> B: `controlled_by`, penempatan masuk, input, lalu pelepasan.
    a.call_ok(Cmd::Focus(FocusTarget::Peer(b.id)));
    a.expect_state("fokus ke B", |s| is_remote(s, b.id));
    b.expect_state("dikendalikan A", |s| {
        s.controlled_by.is_some_and(|x| x.peer == a.id)
    });
    type_on(a, key(4));
    assert!(wait_got(&b.sink, key(4)));
    assert!(matches!(
        b.sink.inputs()[..],
        [Input::MoveTo { .. }, Input::Down(_)]
    ));
    assert!(!suppressed(b), "tujuan klasik tidak menahan inputnya");
    a.call_ok(Cmd::Focus(FocusTarget::Local));
    b.expect_state("lease berakhir", |s| s.controlled_by.is_none());
    assert!(wait_got(&b.sink, key_up(4)));
    assert!(poll_until(WAIT, || visible(a)));
    type_on(a, key_up(4));

    // H5: B yang sedang mengendalikan C menolak A dengan `Busy`.
    b.call_ok(Cmd::Focus(FocusTarget::Peer(c.id)));
    b.expect_state("B mengendalikan C", |s| is_remote(s, c.id));
    a.call_ok(Cmd::Focus(FocusTarget::Peer(b.id)));
    expect_denied(a, "the computer is busy");
    assert!(never(QUIET, || b.state().controlled_by.is_some()));
    assert!(is_local(&a.state()));
    for p in &m.p {
        assert_eq!(p.sink.suppressed_dispatches(), 0, "{}", p.name);
    }
}

// 13. Campuran: A bersama B, sekaligus pengendali klasik D yang non-bersama.
#[test]
#[cfg(not(target_os = "linux"))]
fn shared_pair_coexists_with_a_classic_target() {
    let m = build(&[(true, true), SHARED], &[(A, B)]);
    let (a, b) = (&m.p[A], &m.p[B]);
    let d = TestPeer::start(opts("d", (false, false)));
    let _relay = link(&d, a, control(), Perms::default());
    apply_row(a, &[(d.id, -W), (a.id, 0), (b.id, W)], &[a, b, &d]);
    assert!(sees(a, &d, false) && sees(&d, a, false));
    m.settle_on_a();

    // Fokus klasik A -> D: lease klasik penuh (`controlled_by`, penempatan masuk).
    a.call_ok(Cmd::Focus(FocusTarget::Peer(d.id)));
    a.expect_state("fokus ke D", |s| is_remote(s, d.id));
    d.expect_state("D dikendalikan A", |s| {
        s.controlled_by.is_some_and(|x| x.peer == a.id)
    });
    type_on(a, key(4));
    assert!(wait_got(&d.sink, key(4)));
    type_on(a, key_up(4));
    assert!(wait_got(&d.sink, key_up(4)));
    assert!(matches!(d.sink.inputs()[0], Input::MoveTo { .. }));
    // Selama itu B (pemegangnya sibuk) lokal dan inputnya tidak ke mana-mana.
    assert!(poll_until(TWO_SECONDS, || visible(b)));
    type_on(b, key(5));
    type_on(b, key_up(5));
    assert!(never(QUIET, || got(&a.sink).contains(&key(5))
        || got(&d.sink).contains(&key(5))));

    // A kembali lokal: lease klasik berakhir, B mengikuti A lagi (coba-ulang diam).
    a.call_ok(Cmd::Focus(FocusTarget::Local));
    d.expect_state("lease D berakhir", |s| s.controlled_by.is_none());
    m.expect_holder(A);
    type_on(b, key(6));
    type_on(b, key_up(6));
    assert!(wait_got(&a.sink, key_up(6)));
    assert!(!got(&d.sink).contains(&key(6)));
    assert_eq!(d.sink.suppressed_dispatches(), 0);
    m.clean();
}
