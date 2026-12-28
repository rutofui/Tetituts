//! Tes integrasi sesi kendali: 1 pengendali + 3 tujuan, engine nyata di loopback.
//! Harness: `tetituts::testkit::net` (`Fleet`, `TestPeer`, `TcpRelay`).
//! Jam nyata. Sinkronisasi lewat `wait_*`/`poll_until`/hitungan byte penerus; satu-satunya
//! penantian waktu tetap adalah jendela "tidak boleh terjadi" (`never`), pendek dan eksplisit.
#![cfg(feature = "net")]

use std::time::{Duration, Instant};
use tetituts::engine::api::{
    codes, AppState, EngineCommand as Cmd, EngineEvent, FocusMode, FocusTarget, LayoutDoc,
};
use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
use tetituts::lease::{Control, Input};
use tetituts::ports::{CaptureMode, Captured, ChordAction, SessionEvent};
use tetituts::proto::{DeviceId, Perms, LEASE_FAST_DEFAULT};
use tetituts::testkit::misc::monitor;
use tetituts::testkit::net::*;
use tetituts::testkit::SinkHandle;

const LEASE_LIFETIME: Duration = LEASE_FAST_DEFAULT.0;
/// Batas keras kriteria terima: pelepasan dan kembali lokal.
const TWO_SECONDS: Duration = Duration::from_secs(2);
/// Jendela pendek untuk menegaskan sesuatu TIDAK terjadi.
const QUIET: Duration = Duration::from_millis(300);

fn key(n: u16) -> Input {
    Input::Down(Control::Key(n))
}

fn key_up(n: u16) -> Input {
    Input::Up(Control::Key(n))
}

#[test]
fn live_availability_permission_loss_returns_control_and_reapproval_keeps_the_connection() {
    use tetituts::{ports::SinkCaps, proto::Caps};
    let receiver = TestPeer::new("receiver");
    let driver = TestPeer::new("driver");
    pair_with(
        &receiver,
        &driver,
        PairOpts {
            host_perms: control(),
            make_controller: true,
            ..Default::default()
        },
    );
    wait_session(&driver, &receiver);
    apply_layout(&driver, &[receiver.id]);
    driver.call_ok(Cmd::Focus(FocusTarget::Peer(receiver.id)));
    driver.expect_state("initial focus", |s| s.focus.mode == FocusMode::Remote);
    let session = driver.peer_view(receiver.id).unwrap().session.unwrap();
    let expect = |ready: bool| {
        driver.expect_state("live input availability", |s| {
            s.peers.iter().any(|p| {
                p.id == receiver.id && p.online && p.caps.contains(Caps::CONTROL_TARGET) == ready
            })
        });
        let view = driver.peer_view(receiver.id).unwrap();
        assert_eq!(view.session.as_deref(), Some(session.as_str()));
        assert_eq!(
            view.caps
                .contains(Caps::POINTER_ABSOLUTE | Caps::BROADCAST_TARGET),
            ready
        );
        assert!(view.their_perms.control);
    };
    receiver.sink.set_caps(SinkCaps::default());
    driver.expect_state("control released on loss of access", |s| {
        s.focus.mode == FocusMode::Local
    });
    expect(false);
    receiver.sink.set_caps(SinkCaps {
        keyboard: true,
        buttons: true,
        scroll: true,
        pointer_absolute: true,
    });
    expect(true);
    driver.call_ok(Cmd::Focus(FocusTarget::Peer(receiver.id)));
    driver.expect_state("fresh focus after reapproval", |s| {
        s.focus.mode == FocusMode::Remote
    });
    type_on(&driver, key(7));
    type_on(&driver, key_up(7));
    assert!(poll_until(WAIT, || got(&receiver.sink).ends_with(&[key(7), key_up(7)])));
}

#[test]
fn changing_controller_role_retires_the_old_session_before_focus_is_available() {
    let target = TestPeer::new("target");
    let driver = TestPeer::start(PeerOpts::new("driver").manual_clock());
    let relay = TcpRelay::in_front_of(&target);
    pair_with(
        &target,
        &driver,
        PairOpts {
            host_perms: control(),
            guest_perms: control(),
            via: Some(relay.endpoint()),
            make_controller: false,
        },
    );
    wait_session(&driver, &target);
    relay.freeze(Dir::ToTarget);

    // A delayed Hello refresh used to tear down the first successful focus
    // when the OS permission poll ran after a role change.
    driver.call_ok(Cmd::SetController(true));
    let changed = driver.expect_state("controller enabled", |s| s.settings.controller);
    assert!(!changed.peers.iter().any(|p| p.id == target.id && p.online));

    relay.thaw(Dir::ToTarget);
    wait_session(&driver, &target);
    apply_layout(&driver, &[target.id]);
    driver.call_ok(Cmd::Focus(FocusTarget::Peer(target.id)));
    driver.expect_state("remote", |s| s.focus.mode == FocusMode::Remote);
    type_on(&driver, key(7));
    type_on(&driver, key_up(7));
    assert!(poll_until(WAIT, || got(&target.sink) == [key(7), key_up(7)]));
}

#[test]
fn focus_that_loses_its_session_before_the_grant_reports_the_device_offline() {
    let target = TestPeer::new("target");
    let driver = TestPeer::start(PeerOpts::new("driver"));
    let relay = TcpRelay::in_front_of(&target);
    pair_with(
        &target,
        &driver,
        PairOpts {
            host_perms: control(),
            via: Some(relay.endpoint()),
            make_controller: true,
            ..PairOpts::default()
        },
    );
    wait_session(&driver, &target);
    apply_layout(&driver, &[target.id]);

    // The lease request stays inside the relay, then the session drops.
    relay.freeze(Dir::ToTarget);
    driver.call_ok(Cmd::Focus(FocusTarget::Peer(target.id)));
    relay.cut();

    driver.expect_event("device offline", |e| match e {
        EngineEvent::Notice { code, message }
            if *code == "fokus_tidak_tersedia"
                && message == "The destination computer is offline." =>
        {
            Some(())
        }
        _ => None,
    });
    assert!(is_local(&driver.state()));
    assert!(never(Duration::from_millis(500), || {
        target.state().controlled_by.is_some()
    }));
}

fn control() -> Perms {
    Perms {
        control: true,
        ..Perms::default()
    }
}

/// Tata letak `ctrl`: dirinya di (0,0), `ids` berjajar ke kanan (tanpa tata letak
/// router menolak fokus dengan `NoGeometry`).
fn apply_layout(ctrl: &TestPeer, ids: &[DeviceId]) {
    let mon = |x: i32| LayoutDevice {
        device: DeviceRef::SelfDevice,
        x,
        y: 0,
        monitors: vec![LayoutMonitor {
            id: "m0".into(),
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        }],
    };
    let mut devices = vec![mon(0)];
    for (i, id) in ids.iter().enumerate() {
        let mut d = mon(1920 * (i as i32 + 1));
        d.device = DeviceRef::Peer(*id);
        devices.push(d);
    }
    let doc = LayoutDoc {
        devices,
        ..LayoutDoc::empty()
    };
    ctrl.call_ok(Cmd::ApplyLayout(doc));
}

/// `n` tujuan dengan tata letak.
fn fleet(n: usize) -> Fleet {
    let f = Fleet::new(n, control());
    apply_layout(&f.controller, &(0..n).map(|i| f.id(i)).collect::<Vec<_>>());
    f
}

/// Suntik input di pengendali (seolah tertangkap dari papan ketik fisik).
fn type_on(controller: &TestPeer, input: Input) {
    controller.source.emit(Captured::Input {
        input,
        at: Instant::now(),
    });
}

/// Input yang diterima sink, tanpa `MoveTo` penempatan kursor awal router.
fn got(sink: &SinkHandle) -> Vec<Input> {
    sink.inputs()
        .into_iter()
        .filter(|i| !matches!(i, Input::MoveTo { .. }))
        .collect()
}

fn wait_got(sink: &SinkHandle, timeout: Duration, want: Input) -> bool {
    poll_until(timeout, || got(sink).contains(&want))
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

/// Pilih tujuan `i` dan tunggu fokus pengendali berpindah ke sana.
fn focus_on(f: &Fleet, i: usize) {
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(i))));
    if f.controller
        .wait_state(|s| is_remote(s, f.id(i)), Duration::from_secs(3))
        .is_none()
    {
        panic!(
            "fokus tidak berpindah ke tujuan {i}; event={:?}",
            f.controller.take_events()
        );
    }
}

/// Pengguna melepas tuts fisik di pengendali. Router menolak perpindahan dari lokal
/// selama ada tuts tertahan (K30-42 `Unavailable{Held}`), jadi tes melepasnya dulu.
fn release(controller: &TestPeer, keys: &[u16]) {
    for &n in keys {
        type_on(controller, key_up(n));
    }
}

/// Tujuan `i` melaporkan dikendalikan pengendali.
fn wait_controlled(f: &Fleet, i: usize) {
    let c = f.controller.id;
    f.targets[i].expect_state("dikendalikan", |s| {
        s.controlled_by.is_some_and(|cb| cb.peer == c)
    });
}

/// Pengendali menerima penolakan lease dari tujuan dengan alasan `why` (teks `deny_text`).
fn expect_denied(controller: &TestPeer, why: &str) {
    controller.expect_event(&format!("tujuan menolak: {why}"), |e| match e {
        EngineEvent::Notice { code, message }
            if *code == "fokus_tidak_tersedia"
                && message.starts_with("The destination computer did not allow control")
                && message.contains(why) =>
        {
            Some(())
        }
        _ => None,
    });
}

/// Tujuan `i` tidak pernah melaporkan dikendalikan selama `window`.
fn never_controlled(f: &Fleet, i: usize, window: Duration) -> bool {
    never(window, || f.targets[i].state().controlled_by.is_some())
}

fn wait_not_controlled(f: &Fleet, i: usize) {
    f.targets[i].expect_state("tidak lagi dikendalikan", |s| s.controlled_by.is_none());
}

/// Fokus ke tujuan 0, tahan tuts `n`, tunggu sampai tiba di sink tujuan.
fn focus_and_hold(f: &Fleet, n: u16) {
    focus_on(f, 0);
    type_on(&f.controller, key(n));
    assert!(
        wait_got(&f.targets[0].sink, WAIT, key(n)),
        "tuts tidak sampai ke tujuan"
    );
}

/// Tujuan 0 melepas tuts `n` secara fisik dan pengendali kembali lokal.
fn expect_lease_gone(f: &Fleet, n: u16) {
    assert!(
        wait_got(&f.targets[0].sink, TWO_SECONDS, key_up(n)),
        "tuts tertahan tidak dilepas tujuan: {:?}",
        got(&f.targets[0].sink)
    );
    f.controller.expect_state("kembali lokal", is_local);
    wait_not_controlled(f, 0);
}

/// Input baru dari pengendali (fokus lokal) tidak sampai ke tujuan 0.
fn assert_input_stops(f: &Fleet, n: u16) {
    type_on(&f.controller, key(n));
    assert!(
        never(QUIET, || got(&f.targets[0].sink).contains(&key(n))),
        "input diterapkan setelah lease berakhir"
    );
}

#[test]
fn focus_moves_a_b_c_and_routes_input_well_inside_the_lease_lifetime() {
    let f = fleet(3);

    focus_on(&f, 0);
    type_on(&f.controller, key(4));
    assert!(wait_got(&f.targets[0].sink, WAIT, key(4)));

    // A -> B: tuts di A dilepas (konfirmasi pelepasan), bukan menunggu masa lease.
    let t0 = Instant::now();
    focus_on(&f, 1);
    let to_b = t0.elapsed();
    assert!(wait_got(&f.targets[0].sink, WAIT, key_up(4)));
    let released = t0.elapsed();
    type_on(&f.controller, key(5));
    assert!(wait_got(&f.targets[1].sink, WAIT, key(5)));
    let first_input = t0.elapsed();
    for (what, took) in [
        ("fokus ke B", to_b),
        ("A melepas tuts", released),
        ("input pertama tiba di B", first_input),
    ] {
        assert!(
            took < LEASE_LIFETIME / 2,
            "{what} terlalu lama: {took:?} (masa lease {LEASE_LIFETIME:?})"
        );
    }
    assert_eq!(got(&f.targets[0].sink), [key(4), key_up(4)]);

    // B -> C.
    let t1 = Instant::now();
    focus_on(&f, 2);
    type_on(&f.controller, key(6));
    assert!(wait_got(&f.targets[2].sink, WAIT, key(6)));
    assert!(
        t1.elapsed() < LEASE_LIFETIME / 2,
        "B -> C terlalu lama: {:?}",
        t1.elapsed()
    );
    assert!(wait_got(&f.targets[1].sink, WAIT, key_up(5)));

    // Tiap tujuan hanya menerima input saat ia yang difokuskan.
    assert_eq!(got(&f.targets[0].sink), [key(4), key_up(4)]);
    assert_eq!(got(&f.targets[1].sink), [key(5), key_up(5)]);
    assert_eq!(got(&f.targets[2].sink), [key(6)]);
}

#[test]
fn controller_silence_releases_target_keys_within_two_seconds_and_rejects_late_input() {
    let f = fleet(1);
    focus_and_hold(&f, 4);

    // Pengendali berhenti mengirim (koneksi tetap terbuka); input lama tertahan di jalan.
    f.freeze(0, Dir::ToTarget);
    type_on(&f.controller, key(7));
    let frozen_at = Instant::now();
    assert!(
        wait_got(&f.targets[0].sink, TWO_SECONDS, key_up(4)),
        "tuts tertahan tidak dilepas dalam 2 detik"
    );
    assert!(frozen_at.elapsed() <= TWO_SECONDS);
    wait_not_controlled(&f, 0);

    // Byte lama akhirnya sampai, tetapi lease sudah berakhir: ditolak.
    let base = f.relays[0].bytes(Dir::ToTarget);
    f.thaw(0, Dir::ToTarget);
    assert!(f.relays[0].wait_bytes_above(Dir::ToTarget, base, WAIT));
    assert!(
        never(QUIET, || got(&f.targets[0].sink).contains(&key(7))),
        "input lama diterapkan sesudah lease berakhir"
    );
    assert_eq!(got(&f.targets[0].sink), [key(4), key_up(4)]);
}

#[test]
fn target_silence_returns_controller_local_within_two_seconds() {
    let f = fleet(1);
    focus_and_hold(&f, 4);
    assert_eq!(f.controller.source.last_mode(), Some(CaptureMode::Suppress));

    f.freeze(0, Dir::ToClient);
    let frozen_at = Instant::now();
    let local = f
        .controller
        .wait_state(is_local, TWO_SECONDS)
        .expect("pengendali tidak kembali lokal dalam 2 detik");
    assert!(frozen_at.elapsed() <= TWO_SECONDS);
    assert_eq!(local.focus.peer, None);
    // Tangkapan kembali mengamati (papan ketik pengendali dilepas dari penekanan).
    assert!(poll_until(WAIT, || f.controller.source.last_mode()
        == Some(CaptureMode::Observe)));
    f.controller
        .expect_event("catatan lease berakhir", |e| match e {
            EngineEvent::Notice { code, .. } if *code == "lease_berakhir" => Some(()),
            _ => None,
        });
    // Tujuan (tak dibalas, tetapi tenggat lokalnya jalan) melepas tuts.
    assert!(wait_got(&f.targets[0].sink, WAIT, key_up(4)));
}

#[test]
fn after_recovery_the_old_lease_is_dead_and_focus_must_be_picked_again() {
    let f = fleet(1);
    focus_and_hold(&f, 4);
    f.freeze(0, Dir::ToClient);
    f.controller.expect_state("kembali lokal", is_local);
    assert!(wait_got(&f.targets[0].sink, WAIT, key_up(4)));

    // Tautan pulih: frame lama (End, Challenge) sampai, tetapi tidak menghidupkan apa-apa.
    let base = f.relays[0].bytes(Dir::ToClient);
    f.thaw(0, Dir::ToClient);
    assert!(f.relays[0].wait_bytes_above(Dir::ToClient, base, WAIT));
    type_on(&f.controller, key(9));
    assert!(
        never(QUIET, || got(&f.targets[0].sink).contains(&key(9))),
        "input diterapkan lewat lease lama"
    );
    assert!(
        is_local(&f.controller.state()),
        "fokus tidak otomatis pulih"
    );
    wait_not_controlled(&f, 0);

    // Aturan 5: tujuan dipilih ulang, lease baru bekerja.
    release(&f.controller, &[4, 9]);
    focus_on(&f, 0);
    type_on(&f.controller, key(10));
    assert!(wait_got(&f.targets[0].sink, WAIT, key(10)));
    assert!(!got(&f.targets[0].sink).contains(&key(9)));
}

#[test]
fn take_over_on_the_target_ends_the_controller_lease() {
    let f = fleet(1);
    focus_and_hold(&f, 4);
    wait_controlled(&f, 0);

    f.targets[0].call_ok(Cmd::TakeOver);
    expect_lease_gone(&f, 4);
    assert_input_stops(&f, 9);
}

#[test]
fn revoking_control_permission_ends_the_active_lease() {
    let f = fleet(1);
    focus_and_hold(&f, 4);
    wait_controlled(&f, 0);

    f.targets[0].call_ok(Cmd::SetPerms {
        peer: f.controller.id,
        perms: Perms::default(),
    });
    expect_lease_gone(&f, 4);
    assert_input_stops(&f, 9);

    // Memilih ulang tidak membuahkan kendali selama izin dicabut: tunggu penolakan
    // definitif (tuts dilepas dulu supaya penolakan bukan karena tuts tertahan).
    release(&f.controller, &[4, 9]);
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    f.controller
        .expect_event("fokus ulang ditolak", |e| match e {
            EngineEvent::Notice { code, .. } if *code == "fokus_tidak_tersedia" => Some(()),
            _ => None,
        });
    assert!(is_local(&f.controller.state()));
    type_on(&f.controller, key(11));
    assert!(
        never(QUIET, || {
            let g = got(&f.targets[0].sink);
            g.contains(&key(11)) || g.contains(&key(9))
        }),
        "input diterapkan tanpa izin kendali"
    );
    assert!(never_controlled(&f, 0, QUIET));
}

#[test]
fn pairing_again_updates_online_permissions_and_ends_revoked_control() {
    let f = fleet(1);
    let (controller, target) = (&f.controller, &f.targets[0]);
    focus_and_hold(&f, 4);
    wait_controlled(&f, 0);

    let pair_again = |perms| {
        pair(target, controller, perms, false);
        target.expect_state("saved permissions", |s| {
            s.peers
                .iter()
                .any(|p| p.id == controller.id && p.online && p.my_perms == perms)
        });
        controller.expect_state("updated permissions on the live session", |s| {
            s.peers
                .iter()
                .any(|p| p.id == target.id && p.online && p.their_perms == perms)
        });
    };
    pair_again(Perms::default());
    expect_lease_gone(&f, 4);
    assert_input_stops(&f, 9);
    release(controller, &[4, 9]);

    pair_again(control());
    assert!(is_local(&controller.state()));
    focus_and_hold(&f, 10);
    release(controller, &[10]);
    assert!(wait_got(&target.sink, WAIT, key_up(10)));
}

/// Kebijakan grant di SISI TUJUAN (pengendali tidak boleh jadi satu-satunya penjaga):
/// izin dicabut, pengendali tidak mendengar `PermsChanged` (tautan ke pengendali tertahan).
#[test]
fn target_refuses_lease_without_permission_even_if_controller_is_stale() {
    let f = fleet(1);
    f.freeze(0, Dir::ToClient);
    f.targets[0].call_ok(Cmd::SetPerms {
        peer: f.controller.id,
        perms: Perms::default(),
    });
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    assert!(
        never_controlled(&f, 0, Duration::from_millis(1500)),
        "tujuan memberi lease tanpa izin kendali"
    );
    type_on(&f.controller, key(4));
    assert!(never(QUIET, || got(&f.targets[0].sink).contains(&key(4))));
}

#[test]
fn locked_target_refuses_lease() {
    let f = fleet(1);
    let t = &f.targets[0];
    assert!(poll_until(WAIT, || t.session.watcher_count() > 0));
    t.session.emit(SessionEvent::Locked);
    // Kunci diproses aktor tujuan secara asinkron: beri waktu singkat sebelum fokus.
    std::thread::sleep(Duration::from_millis(200));
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    expect_denied(&f.controller, "screen is locked");
    assert!(never_controlled(&f, 0, Duration::from_millis(1500)));
    assert!(is_local(&f.controller.state()));
}

#[test]
fn takeover_pause_blocks_refocus_until_it_expires() {
    // Jeda lebar: langkah sebelum asersi "di dalam jeda" (TakeOver, lease hilang, lepas tuts,
    // Focus ditolak) butuh <1 s, jadi 5 s menyisakan margin untuk mesin sibuk.
    let pause = Duration::from_secs(5);
    let f = Fleet::with_target_opts(1, control(), |o| o.takeover_pause(pause));
    apply_layout(&f.controller, &[f.id(0)]);
    focus_and_hold(&f, 4);
    wait_controlled(&f, 0);

    let taken = Instant::now();
    f.targets[0].call_ok(Cmd::TakeOver);
    expect_lease_gone(&f, 4);
    release(&f.controller, &[4]);

    // Di dalam jeda: ditolak dengan alasan "control was recently taken back".
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    expect_denied(&f.controller, "control was recently taken back");
    assert!(taken.elapsed() < pause, "uji terlalu lambat untuk jeda");
    assert!(never_controlled(&f, 0, QUIET));
    assert!(is_local(&f.controller.state()));

    // Sesudah jeda: diterima.
    std::thread::sleep((pause + Duration::from_millis(100)).saturating_sub(taken.elapsed()));
    focus_on(&f, 0);
    wait_controlled(&f, 0);
    type_on(&f.controller, key(14));
    assert!(wait_got(&f.targets[0].sink, WAIT, key(14)));
}

#[test]
fn target_that_is_controlling_another_peer_refuses_with_busy() {
    // c -> t -> x: t adalah pengendali x sekaligus tujuan c.
    let c = TestPeer::start(PeerOpts::new("pengendali"));
    let t = TestPeer::start(PeerOpts::new("tengah"));
    let x = TestPeer::new("ujung");
    let (rt, rx) = (TcpRelay::in_front_of(&t), TcpRelay::in_front_of(&x));
    let opts = |via: String| PairOpts {
        via: Some(via),
        host_perms: control(),
        make_controller: true,
        ..PairOpts::default()
    };
    // Becoming a controller renegotiates every live session, so `t` takes
    // that role before `c` connects. Pairing `c` first let its focus request
    // race the reconnect and report an offline device instead.
    pair_with(&x, &t, opts(rx.endpoint()));
    wait_session(&t, &x);
    pair_with(&t, &c, opts(rt.endpoint()));
    wait_session(&c, &t);
    apply_layout(&c, &[t.id]);
    apply_layout(&t, &[x.id]);

    t.call_ok(Cmd::Focus(FocusTarget::Peer(x.id)));
    t.expect_state("t mengendalikan x", |s| is_remote(s, x.id));
    x.expect_state("x dikendalikan t", |s| {
        s.controlled_by.is_some_and(|cb| cb.peer == t.id)
    });

    c.call_ok(Cmd::Focus(FocusTarget::Peer(t.id)));
    expect_denied(&c, "the computer is busy");
    assert!(never(Duration::from_millis(1500), || {
        t.state().controlled_by.is_some()
    }));
    assert!(is_local(&c.state()));
}

#[test]
fn late_grant_after_the_deadline_produces_no_input() {
    let f = fleet(1);
    // Tujuan mendengar permintaan tetapi jawabannya tertahan melewati tenggat grant.
    f.freeze(0, Dir::ToClient);
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    f.controller.expect_event("grant kedaluwarsa", |e| match e {
        EngineEvent::Notice { code, .. } if *code == "lease_berakhir" => Some(()),
        _ => None,
    });
    assert!(is_local(&f.controller.state()));

    // Grant terlambat tiba: tidak ada Suppress, tidak ada input.
    let base = f.relays[0].bytes(Dir::ToClient);
    f.thaw(0, Dir::ToClient);
    assert!(f.relays[0].wait_bytes_above(Dir::ToClient, base, WAIT));
    type_on(&f.controller, key(4));
    assert!(
        never(QUIET, || got(&f.targets[0].sink).contains(&key(4))),
        "grant terlambat menghasilkan input"
    );
    assert!(is_local(&f.controller.state()));
    assert!(!f.controller.source.modes().contains(&CaptureMode::Suppress));
    wait_not_controlled(&f, 0);
}

/// Pemicu di tujuan 0 saat lease aktif; lease berakhir dan input berhenti.
fn lease_ends_when(trigger: impl FnOnce(&TestPeer)) -> Fleet {
    let f = fleet(1);
    focus_and_hold(&f, 4);
    wait_controlled(&f, 0);
    trigger(&f.targets[0]);
    expect_lease_gone(&f, 4);
    assert_input_stops(&f, 9);
    f
}

#[test]
fn target_lock_ends_the_lease_and_needs_a_new_focus_after_unlock() {
    let f = lease_ends_when(|t| {
        assert!(poll_until(WAIT, || t.session.watcher_count() > 0));
        t.session.emit(SessionEvent::Locked);
    });
    // Selama terkunci tujuan tidak menerima kendali (tuts dilepas dulu supaya
    // penolakan datang dari kunci, bukan dari tuts tertahan).
    release(&f.controller, &[4, 9]);
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    expect_denied(&f.controller, "screen is locked");
    assert!(is_local(&f.controller.state()));
    type_on(&f.controller, key(12));
    assert!(never(QUIET, || got(&f.targets[0].sink).contains(&key(12))));
    assert!(never_controlled(&f, 0, QUIET));
    release(&f.controller, &[12]);

    let target = &f.targets[0];
    target.expect_state("target locked", |s| s.session_blocked);
    target.session.emit(SessionEvent::Unlocked);
    // Tunggu tujuan memproses sinyal sebelum meminta fokus baru.
    let ready = target.expect_state("target unlocked", |s| !s.session_blocked);
    assert!(ready.controlled_by.is_none());
    assert!(is_local(&f.controller.state()));
    focus_on(&f, 0);
    type_on(&f.controller, key(13));
    assert!(wait_got(&f.targets[0].sink, WAIT, key(13)));
}

#[test]
fn target_sleep_ends_the_lease() {
    lease_ends_when(|t| {
        assert!(poll_until(WAIT, || t.session.watcher_count() > 0));
        t.session.emit(SessionEvent::WillSleep);
    });
}

#[test]
fn target_monitor_change_ends_the_lease() {
    lease_ends_when(|t| {
        assert!(poll_until(WAIT, || t.monitors.watcher_count() > 0));
        t.monitors.set(vec![monitor("m1", 0, 0, 1280, 720, true)]);
    });
}

#[test]
fn focus_on_a_non_controller_device_fails_with_not_controller() {
    let plain = TestPeer::new("biasa");
    let other: DeviceId = [7; 32];
    let err = plain
        .call(Cmd::Focus(FocusTarget::Peer(other)))
        .expect_err("harus ditolak");
    assert_eq!(err.code, codes::NOT_CONTROLLER, "{err}");
}

/// Tahap 1 pointer bersama: pengaturan menyalakan sumber tanpa peran pengendali,
/// meneruskan `set_hide_cursor`, dan mengizinkan `Focus(Local)`; mematikannya
/// menghentikan sumber lagi.
#[test]
#[cfg(not(target_os = "linux"))] // Linux: setelan ini tidak menyalakan sumber.
fn shared_pointer_setting_runs_the_source_without_the_controller_role() {
    let plain = TestPeer::new("biasa");
    let err = plain
        .call(Cmd::Focus(FocusTarget::Local))
        .expect_err("mati: tetap ditolak");
    assert_eq!(err.code, codes::NOT_CONTROLLER, "{err}");
    assert_eq!(plain.source.start_count(), 0);

    let mut s = plain.state().settings;
    s.shared_pointer = true;
    plain.call_ok(Cmd::UpdateSettings(s.clone()));
    assert!(poll_until(TWO_SECONDS, || {
        plain.source.start_count() == 1 && plain.source.hide_cursor_calls() == [true]
    }));
    assert!(!plain.state().settings.controller);
    plain.call_ok(Cmd::Focus(FocusTarget::Local));
    let err = plain
        .call(Cmd::Focus(FocusTarget::Peer([7; 32])))
        .expect_err("fokus ke peer tetap butuh pengendali");
    assert_eq!(err.code, codes::NOT_CONTROLLER, "{err}");

    s.shared_pointer = false;
    plain.call_ok(Cmd::UpdateSettings(s));
    assert!(poll_until(TWO_SECONDS, || plain.source.is_stopped()));
}

/// Linux tidak menjalankan mode pointer bersama: setelannya tidak mengubah apa pun,
/// juga tidak melonggarkan `Focus(Local)` bagi non-pengendali.
#[test]
#[cfg(target_os = "linux")]
fn shared_pointer_setting_changes_nothing_on_linux() {
    let plain = TestPeer::new("biasa");
    let mut s = plain.state().settings;
    s.shared_pointer = true;
    plain.call_ok(Cmd::UpdateSettings(s));
    let err = plain
        .call(Cmd::Focus(FocusTarget::Local))
        .expect_err("tetap ditolak");
    assert_eq!(err.code, codes::NOT_CONTROLLER, "{err}");
    assert_eq!(plain.source.start_count(), 0);
}

/// `Caps::SHARED_POINTER` hanya diiklankan selagi pengaturan hidup; mengubahnya
/// menyambung ulang sesi (jalur caps berubah), jadi lawan tak pernah melihat cap
/// itu dari perangkat yang pengaturannya mati.
#[test]
#[cfg(not(target_os = "linux"))] // Linux belum mengiklankan cap ini.
fn shared_pointer_cap_is_advertised_only_while_the_setting_is_on() {
    let f = Fleet::new(1, control());
    let (c, t) = (&f.controller, &f.targets[0]);
    let online_with_cap = |s: &AppState, want: bool| {
        s.peers.iter().any(|p| {
            p.id == c.id
                && p.online
                && p.caps.contains(tetituts::proto::Caps::SHARED_POINTER) == want
        })
    };
    assert!(online_with_cap(&t.state(), false));

    let mut s = c.state().settings;
    s.shared_pointer = true;
    c.call_ok(Cmd::UpdateSettings(s.clone()));
    t.expect_state("cap pointer bersama terlihat", |s| online_with_cap(s, true));

    s.shared_pointer = false;
    c.call_ok(Cmd::UpdateSettings(s.clone()));
    t.expect_state("cap pointer bersama hilang", |s| online_with_cap(s, false));

    // Izin capture hilang: host ini tak bisa mengikuti maupun menyerahkan pointer
    // kembali, jadi ia berhenti mengaku peer bersama walau setelannya hidup.
    s.shared_pointer = true;
    c.call_ok(Cmd::UpdateSettings(s));
    t.expect_state("cap terlihat lagi", |s| online_with_cap(s, true));
    c.source.emit(Captured::Stopped(
        tetituts::ports::StopReason::PermissionLost,
    ));
    t.expect_state("cap hilang tanpa izin capture", |s| {
        online_with_cap(s, false)
    });
}

#[test]
fn repeated_edge_round_trips_release_the_mouse_and_modifiers_before_reentry() {
    let f = fleet(1);
    let sink = &f.targets[0].sink;
    let held = [Control::Key(0xe0), Control::Key(0xe1), Control::Button(1)];
    for round in 0..6 {
        // Move away from the seam to re-arm it, then enter again. No direct
        // focus command may hide a failure to cross on the second trip.
        for (x, dx) in [(1800, -1), (1919, 119)] {
            type_on(&f.controller, Input::Motion { dx, dy: 0 });
            f.controller.source.emit(Captured::Pointer {
                x,
                y: 500,
                at: Instant::now(),
            });
        }
        f.controller
            .expect_state("edge crossing", |s| is_remote(s, f.id(0)));
        wait_controlled(&f, 0);
        if round % 3 == 0 {
            // Cross back normally, after leaving the landing edge.
            type_on(&f.controller, Input::Motion { dx: 96, dy: 0 });
            assert!(poll_until(WAIT, || sink
                .pointer()
                .is_some_and(|(x, _)| x > 0)));
            type_on(&f.controller, Input::Motion { dx: -120, dy: 0 });
        } else {
            for control in held {
                type_on(&f.controller, Input::Down(control));
            }
            assert!(wait_got(sink, WAIT, Input::Down(held[2])));
            if round % 3 == 1 {
                f.controller
                    .source
                    .emit(Captured::Chord(ChordAction::ReturnLocal));
            } else {
                f.controller.call_ok(Cmd::Focus(FocusTarget::Local));
            }
        }
        f.controller.expect_state("recover local input", is_local);
        wait_not_controlled(&f, 0);
        assert_eq!(f.controller.source.last_mode(), Some(CaptureMode::Observe));
        if round % 3 != 0 {
            for control in held {
                assert!(wait_got(sink, TWO_SECONDS, Input::Up(control)));
                type_on(&f.controller, Input::Up(control));
            }
        }
        let inputs = sink.take_inputs();
        for control in held {
            for event in [Input::Down(control), Input::Up(control)] {
                assert_eq!(
                    inputs.iter().filter(|&&i| i == event).count(),
                    usize::from(round % 3 != 0),
                    "round {round}, {event:?}: {inputs:?}"
                );
            }
        }
    }
}

#[test]
fn edge_history_is_available_through_the_engine_handle() {
    use tetituts::engine::api::{EdgeOutcome, Reply};
    let f = fleet(1);
    for (x, dx) in [(1800, -1), (1919, 119)] {
        type_on(&f.controller, Input::Motion { dx, dy: 0 });
        f.controller.source.emit(Captured::Pointer {
            x,
            y: 500,
            at: Instant::now(),
        });
    }
    assert!(poll_until(TWO_SECONDS, || {
        let Reply::EdgeAttempts { attempts } = f.controller.call_ok(Cmd::GetEdgeAttempts) else {
            panic!("unexpected reply");
        };
        attempts
            .last()
            .is_some_and(|entry| entry.outcome == EdgeOutcome::Entered)
    }));
}

#[test]
fn capture_retry_requires_a_failed_enabled_source_and_unlocked_session() {
    use tetituts::engine::api::CaptureStatus;
    let f = fleet(1);
    let c = &f.controller;
    c.expect_state("capture ready", |s| {
        s.capture == Some(CaptureStatus::Running)
    });
    assert!(f.targets[0].call(Cmd::RetryCapture).is_err());
    assert!(c.call(Cmd::RetryCapture).is_err());
    c.source
        .emit(Captured::Stopped(tetituts::ports::StopReason::Fatal));
    c.expect_state("failure visible", |s| {
        s.capture == Some(CaptureStatus::Failed)
    });
    let count = c.source.start_count();
    c.session.emit(SessionEvent::Locked);
    c.expect_state("locked", |s| s.session_blocked);
    assert!(c.call(Cmd::RetryCapture).is_err());
    assert_eq!(c.source.start_count(), count);
    c.session.emit(SessionEvent::Unlocked);
    c.expect_state("unlocked", |s| !s.session_blocked);
    c.call_ok(Cmd::RetryCapture);
    assert!(c.call(Cmd::RetryCapture).is_err());
    c.expect_state("restarted once", |s| {
        s.capture == Some(CaptureStatus::Running)
    });
    assert_eq!(c.source.start_count(), count + 1);
    assert!(is_local(&c.state()));
    focus_on(&f, 0);
    type_on(c, key(5));
    assert!(wait_got(&f.targets[0].sink, WAIT, key(5)));
    release(c, &[5]);
}

#[test]
fn retrying_remote_input_requires_a_closed_session_and_a_local_user() {
    use tetituts::ports::RemoteInputStatus as Status;
    let f = fleet(1);
    let t = &f.targets[0];
    assert!(t.call(Cmd::RetryRemoteInput).is_err());
    t.sink.set_remote_input(Status::PermissionDenied);
    t.expect_state("denied", |s| {
        s.remote_input == Some(Status::PermissionDenied)
    });
    t.session.emit(SessionEvent::Locked);
    t.expect_state("locked", |s| s.session_blocked);
    assert!(t.call(Cmd::RetryRemoteInput).is_err());
    t.session.emit(SessionEvent::Unlocked);
    t.expect_state("unlocked", |s| !s.session_blocked);
    t.call_ok(Cmd::RetryRemoteInput);
    assert!(t.call(Cmd::RetryRemoteInput).is_err());
    t.expect_state("pending", |s| s.remote_input == Some(Status::Starting));
    for status in [Status::Ready, Status::Paused, Status::Unsupported] {
        t.sink.set_remote_input(status);
        t.expect_state("retry unavailable", |s| s.remote_input == Some(status));
        assert!(t.call(Cmd::RetryRemoteInput).is_err());
    }
    t.sink.set_remote_input(Status::Failed);
    t.expect_state("closed", |s| s.remote_input == Some(Status::Failed));
    t.call_ok(Cmd::RetryRemoteInput);
}
