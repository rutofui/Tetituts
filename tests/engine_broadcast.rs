//! Tes integrasi Broadcast: 1 pengendali + 3 tujuan engine nyata di loopback
//! (WS-30 F2b; K30-34, K30-35, K30-40). Harness: `tetituts::testkit::net::Fleet`.
//! Tanpa sleep tetap: semua sinkronisasi lewat `wait_state`/`poll_until` (tenggat 10 s).
#![cfg(feature = "net")]

use std::time::Instant;
use tetituts::broadcast::Mode;
use tetituts::engine::api::{EngineCommand as Cmd, EngineEvent, FocusMode, FocusTarget, Reply};
use tetituts::lease::{Control, Input};
use tetituts::ports::{Captured, ChordAction, SessionEvent};
use tetituts::proto::{DeviceId, Perms};
use tetituts::testkit::misc::monitor;
use tetituts::testkit::net::*;

const DOWN: Input = Input::Down(Control::Key(4));
const UP: Input = Input::Up(Control::Key(4));

fn fleet(n: usize) -> Fleet {
    Fleet::new(
        n,
        Perms {
            control: true,
            broadcast: true,
            ..Perms::default()
        },
    )
}

/// Suntik satu input mentah di pengendali.
fn emit(f: &Fleet, input: Input) {
    f.controller.source.emit(Captured::Input {
        input,
        at: Instant::now(),
    });
}

fn received(f: &Fleet, i: usize, input: Input) -> bool {
    f.targets[i].sink.inputs().contains(&input)
}

/// Tunggu sampai tujuan `i` menerima `input`.
fn wait_received(f: &Fleet, i: usize, input: Input) {
    assert!(
        poll_until(WAIT, || received(f, i, input)),
        "tujuan-{i} tidak menerima {input:?}; terima: {:?}",
        f.targets[i].sink.inputs()
    );
}

fn ids(f: &Fleet, idx: &[usize]) -> Vec<DeviceId> {
    let mut v: Vec<DeviceId> = idx.iter().map(|&i| f.id(i)).collect();
    v.sort();
    v
}

/// Anggota Broadcast di fokus pengendali (terurut), `None` bila bukan Broadcast.
fn members(f: &Fleet) -> Option<Vec<DeviceId>> {
    let s = f.controller.state();
    (s.focus.mode == FocusMode::Broadcast).then(|| {
        let mut v: Vec<DeviceId> = s
            .focus
            .members
            .unwrap_or_default()
            .iter()
            .map(|m| m.peer)
            .collect();
        v.sort();
        v
    })
}

fn start(f: &Fleet, members: &[(usize, u16)]) {
    let list = members.iter().map(|&(i, m)| (f.id(i), m)).collect();
    f.controller.call_ok(Cmd::BroadcastStart {
        members: list,
        mode: Mode::Both,
    });
}

/// Mulai Broadcast dan tunggu semua anggota bergabung (fokus = tepat himpunan itu).
fn start_and_join(f: &Fleet, members: &[(usize, u16)]) {
    start(f, members);
    let want = ids(f, &members.iter().map(|&(i, _)| i).collect::<Vec<_>>());
    f.controller
        .expect_state("anggota Broadcast bergabung", |s| {
            s.focus.mode == FocusMode::Broadcast && {
                let mut v: Vec<DeviceId> =
                    s.focus.members.iter().flatten().map(|m| m.peer).collect();
                v.sort();
                v == want
            }
        });
}

fn wait_local(f: &Fleet) {
    f.controller
        .expect_state("fokus kembali lokal", |s| s.focus.mode == FocusMode::Local);
}

/// Tujuan `i` tidak lagi dikendalikan (lease berakhir di sisinya).
fn wait_free(f: &Fleet, i: usize) {
    f.targets[i].expect_state("lease tujuan berakhir", |s| s.controlled_by.is_none());
}

fn wait_controlled(f: &Fleet, i: usize) {
    f.targets[i].expect_state("tujuan dikendalikan lewat Broadcast", |s| {
        s.controlled_by.is_some_and(|c| c.broadcast)
    });
}

fn wait_idle(f: &Fleet) {
    assert!(poll_until(WAIT, || {
        match f.controller.call(Cmd::AcquireLifecycle) {
            Ok(Reply::LifecyclePermit { epoch }) => {
                f.controller.call_ok(Cmd::ReleaseLifecycle(epoch));
                true
            }
            Err(e) if e.code == "sesi_aktif" => false,
            result => panic!("unexpected lifecycle reply: {result:?}"),
        }
    }));
}

fn expect_locked(f: &Fleet) {
    f.controller
        .expect_event("denied while locked or sleeping", |e| match e {
            EngineEvent::Notice {
                code: "fokus_tidak_tersedia",
                message,
            } if message.contains("screen is locked") => Some(()),
            _ => None,
        });
}

#[test]
fn lock_and_sleep_block_both_modes_and_a_denied_broadcast_releases_lifecycle() {
    use SessionEvent::{DidWake, Locked, Unlocked, WillSleep};
    for (clear, last) in [(DidWake, Unlocked), (Unlocked, DidWake)] {
        let f = fleet(2);
        let target = &f.targets[0];
        assert!(poll_until(WAIT, || target.session.watcher_count() > 0));
        start_and_join(&f, &[(0, 0)]);
        wait_controlled(&f, 0);
        for event in [Locked, WillSleep, clear, clear] {
            target.session.emit(event);
        }
        wait_free(&f, 0);
        wait_local(&f);
        wait_idle(&f);

        f.controller.call_ok(Cmd::RequestFocus {
            peer: f.id(0),
            request_id: 42,
        });
        expect_locked(&f);
        f.controller
            .expect_state("denied focus request completed", |s| {
                s.focus.mode == FocusMode::Local && s.focus_request_finished == Some(42)
            });
        start(&f, &[(0, 0)]);
        expect_locked(&f);
        wait_idle(&f);
        f.controller
            .expect_state("denied Broadcast attempt completed", |s| {
                s.focus.mode == FocusMode::Local && s.broadcast_finished > 1
            });

        start(&f, &[(0, 0), (1, 0)]);
        expect_locked(&f);
        wait_controlled(&f, 1);
        assert!(poll_until(WAIT, || members(&f) == Some(vec![f.id(1)])));
        assert_eq!(
            f.controller.call(Cmd::AcquireLifecycle).unwrap_err().code,
            "sesi_aktif"
        );
        emit(&f, DOWN);
        emit(&f, UP);
        wait_received(&f, 1, UP);
        f.controller.call_ok(Cmd::BroadcastStop);
        wait_local(&f);
        wait_idle(&f);
        // Session events arrive on a separate channel from focus requests.
        target.expect_state("remaining session block", |s| s.session_blocked);
        target.session.emit(last);
        target.session.emit(last);
        let ready = target.expect_state("unlocked and awake", |s| !s.session_blocked);
        assert!(ready.controlled_by.is_none());
        f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
        target.expect_state("fresh classic lease", |s| {
            s.controlled_by.is_some_and(|c| !c.broadcast)
        });
        assert!(
            !received(&f, 0, DOWN),
            "input from the denied session was replayed"
        );
    }
}

#[test]
fn input_reaches_all_members_and_no_non_member() {
    let f = fleet(3);
    start_and_join(&f, &[(0, 0), (2, 0)]);
    let s = f.controller.state();
    assert_eq!(s.focus.mode, FocusMode::Broadcast);
    assert_eq!(s.focus.members.as_ref().map(Vec::len), Some(2));
    assert!(s.focus.broadcast_mode.is_some());
    assert_eq!(s.focus.peer, None);

    emit(&f, DOWN);
    emit(&f, UP);
    for i in [0, 2] {
        wait_received(&f, i, UP);
        assert!(received(&f, i, DOWN));
        wait_controlled(&f, i);
    }
    assert!(!received(&f, 1, DOWN) && !received(&f, 1, UP));
    assert!(f.targets[1].state().controlled_by.is_none());
}

#[test]
fn wire_monitor_ffff_is_replaced_by_the_chosen_member_monitor() {
    let f = fleet(2);
    for t in &f.targets {
        t.monitors.set(vec![
            monitor("m0", 0, 0, 1920, 1080, true),
            monitor("m1", 1920, 0, 1920, 1080, false),
        ]);
        t.monitors.notify();
        assert!(poll_until(WAIT, || t
            .sink
            .last_monitors()
            .is_some_and(|m| m.len() == 2)));
    }
    start_and_join(&f, &[(0, 1), (1, 0)]);
    emit(&f, Input::Motion { dx: 30, dy: 10 });
    // Penunjuk Broadcast dikirim sebagai MoveTo; adaptor tujuan tidak pernah melihat 0xFFFF.
    for (i, want) in [(0, 1u16), (1, 0u16)] {
        assert!(
            poll_until(WAIT, || f.targets[i]
                .sink
                .inputs()
                .iter()
                .any(|e| matches!(e, Input::MoveTo { .. }))),
            "tujuan-{i} tidak menerima MoveTo"
        );
        let moves: Vec<u16> = f.targets[i]
            .sink
            .inputs()
            .iter()
            .filter_map(|e| match e {
                Input::MoveTo { monitor, .. } => Some(*monitor),
                _ => None,
            })
            .collect();
        assert!(
            moves.iter().all(|m| *m == want),
            "tujuan-{i}: monitor {moves:?}, harapan hanya {want}"
        );
    }
}

#[test]
fn a_member_that_stops_replying_is_dropped_without_stalling_the_others() {
    let f = fleet(3);
    start_and_join(&f, &[(0, 0), (1, 0), (2, 0)]);
    emit(&f, DOWN);
    for i in 0..3 {
        wait_received(&f, i, DOWN);
    }

    // Tujuan 1 berhenti membalas, koneksi tetap terbuka.
    f.freeze(1, Dir::ToClient);
    // Anggota lain tetap menerima selama itu.
    emit(&f, UP);
    wait_received(&f, 0, UP);
    wait_received(&f, 2, UP);

    // Tujuan 1 dikeluarkan dalam batas wajar; yang lain tetap anggota.
    let want = ids(&f, &[0, 2]);
    f.controller
        .expect_state("tujuan-1 dikeluarkan dari Broadcast", |s| {
            s.focus.mode == FocusMode::Broadcast
                && s.focus.members.iter().flatten().all(|m| m.peer != f.id(1))
        });
    assert_eq!(members(&f), Some(want));
    let k = Input::Down(Control::Key(9));
    emit(&f, k);
    wait_received(&f, 0, k);
    wait_received(&f, 2, k);

    // Pulih: anggota yang dikeluarkan tidak menerima input baru kecuali dipilih ulang.
    f.thaw(1, Dir::ToClient);
    let k2 = Input::Down(Control::Key(10));
    emit(&f, k2);
    wait_received(&f, 0, k2);
    wait_received(&f, 2, k2);
    assert!(!received(&f, 1, k) && !received(&f, 1, k2));
    wait_free(&f, 1);

    // Dipilih ulang: kembali menerima.
    f.controller.wait_online(&f.targets[1]);
    start_and_join(&f, &[(0, 0), (1, 0), (2, 0)]);
    let k3 = Input::Down(Control::Key(11));
    emit(&f, k3);
    for i in 0..3 {
        wait_received(&f, i, k3);
    }
}

#[test]
fn reselecting_members_repeatedly_releases_old_members_and_leaks_nothing() {
    let f = fleet(3);
    let sets: [&[(usize, u16)]; 4] = [
        &[(0, 0), (1, 0), (2, 0)],
        &[(0, 0)],
        &[(1, 0), (2, 0)],
        &[(0, 0), (2, 0)],
    ];
    for (round, set) in sets.iter().enumerate() {
        start_and_join(&f, set);
        let k = Input::Down(Control::Key(20 + round as u16));
        emit(&f, k);
        for &(i, _) in *set {
            wait_received(&f, i, k);
        }
        // Peer yang bukan anggota putaran ini: lease dilepas dan tuts tertahan
        // dilepas secara fisik (Up menyusul Down).
        for i in 0..3 {
            if set.iter().all(|&(m, _)| m != i) {
                wait_free(&f, i);
                // Anggota putaran sebelumnya yang kini dikeluarkan menerima Up.
                if received(&f, i, Input::Down(Control::Key(19 + round as u16))) {
                    let up = Input::Up(Control::Key(19 + round as u16));
                    wait_received(&f, i, up);
                }
                assert!(!received(&f, i, k), "tujuan-{i} menerima input tak berhak");
            }
        }
    }
    // Berhenti total: semua tujuan bebas dan semua tuts tertahan sudah dilepas.
    f.controller.call_ok(Cmd::BroadcastStop);
    wait_local(&f);
    for i in 0..3 {
        wait_free(&f, i);
    }
    for (i, t) in f.targets.iter().enumerate() {
        let log = t.sink.inputs();
        for (n, e) in log.iter().enumerate() {
            if let Input::Down(c) = e {
                assert!(
                    log[n + 1..].contains(&Input::Up(*c)),
                    "tujuan-{i}: {c:?} tertahan setelah Broadcast berhenti; log {log:?}"
                );
            }
        }
    }
}

#[test]
fn broadcast_can_be_stopped_before_the_first_grant_arrives() {
    let f = fleet(2);
    // Let the target grant control, but keep that reply off the controller.
    f.freeze(0, Dir::ToClient);
    start(&f, &[(0, 0)]);
    wait_controlled(&f, 0);
    f.controller
        .expect_state("cancellable Broadcast without recipients", |s| {
            s.focus.mode == FocusMode::Broadcast && s.focus.members.as_deref() == Some(&[])
        });
    f.controller.call_ok(Cmd::BroadcastStop);
    wait_local(&f);
    f.thaw(0, Dir::ToClient);
    wait_free(&f, 0);
    wait_idle(&f);
    assert_eq!(members(&f), None);

    // A late grant must not make the cancelled device a recipient.
    start_and_join(&f, &[(1, 0)]);
    emit(&f, DOWN);
    emit(&f, UP);
    wait_received(&f, 1, UP);
    assert!(!received(&f, 0, DOWN));
    f.controller.call_ok(Cmd::BroadcastStop);
    wait_local(&f);
}

#[test]
fn broadcast_from_remote_hides_the_retiring_recipient_and_can_be_cancelled() {
    let f = fleet(2);
    f.controller.call_ok(Cmd::Focus(FocusTarget::Peer(f.id(0))));
    f.controller
        .expect_state("remote control", |s| s.focus.peer == Some(f.id(0)));
    f.freeze(1, Dir::ToClient);
    start(&f, &[(1, 0)]);
    wait_controlled(&f, 1);
    f.controller
        .expect_state("starting Broadcast after remote", |s| {
            s.focus.mode == FocusMode::Broadcast
                && s.focus.members.as_deref() == Some(&[])
                && s.focus.peer.is_none()
                && s.pointer_on.is_none()
        });
    f.controller.call_ok(Cmd::BroadcastStop);
    wait_local(&f);
    f.thaw(1, Dir::ToClient);
    wait_free(&f, 1);
    wait_idle(&f);
    assert_eq!(members(&f), None);
}

#[test]
fn broadcast_stop_ends_broadcast_and_returns_local_then_can_restart() {
    let f = fleet(2);
    start_and_join(&f, &[(0, 0), (1, 0)]);
    emit(&f, DOWN);
    wait_received(&f, 0, DOWN);
    wait_received(&f, 1, DOWN);

    f.controller.call_ok(Cmd::BroadcastStop);
    wait_local(&f);
    // Tuts yang ditahan dilepas di semua anggota.
    wait_received(&f, 0, UP);
    wait_received(&f, 1, UP);
    wait_free(&f, 0);
    wait_free(&f, 1);
    let s = f.controller.state();
    assert!(s.focus.members.is_none() && s.focus.broadcast_mode.is_none());

    // Mulai lagi berjalan normal.
    start_and_join(&f, &[(1, 0)]);
    let k = Input::Down(Control::Key(7));
    emit(&f, k);
    wait_received(&f, 1, k);
    assert!(!received(&f, 0, k));
}

#[test]
fn chord_return_local_ends_broadcast_and_releases_held_keys() {
    let f = fleet(2);
    start_and_join(&f, &[(0, 0), (1, 0)]);
    emit(&f, DOWN);
    wait_received(&f, 0, DOWN);
    wait_received(&f, 1, DOWN);

    f.controller
        .source
        .emit(Captured::Chord(ChordAction::ReturnLocal));
    wait_local(&f);
    for i in 0..2 {
        wait_received(&f, i, UP);
        wait_free(&f, i);
    }
    // Capture kembali Observe (lokal).
    assert!(poll_until(WAIT, || f.controller.source.last_mode()
        == Some(tetituts::ports::CaptureMode::Observe)));
}

#[test]
fn a_member_whose_lease_expires_is_dropped_and_the_rest_continue() {
    let f = fleet(3);
    start_and_join(&f, &[(0, 0), (1, 0), (2, 0)]);
    emit(&f, DOWN);
    for i in 0..3 {
        wait_received(&f, i, DOWN);
    }
    // Pengendali tak lagi sampai ke tujuan 2: lease di sisinya habis (tanpa
    // perpanjangan) dan ia mengakhiri lease; anggota ini dikeluarkan.
    f.freeze(2, Dir::ToTarget);
    f.controller
        .expect_state("tujuan-2 dikeluarkan setelah lease habis", |s| {
            s.focus.mode == FocusMode::Broadcast
                && s.focus.members.iter().flatten().all(|m| m.peer != f.id(2))
        });
    assert_eq!(members(&f), Some(ids(&f, &[0, 1])));
    wait_free(&f, 2);
    let k = Input::Down(Control::Key(12));
    emit(&f, k);
    wait_received(&f, 0, k);
    wait_received(&f, 1, k);
    f.thaw(2, Dir::ToTarget);
    assert!(!received(&f, 2, k));
}

#[test]
fn reviewed_broadcast_checks_all_connections_permissions_and_display_ids_before_start() {
    use tetituts::engine::api::{BroadcastMember, DisplayReview};

    let f = fleet(2);
    let review = || {
        let state = f.controller.state();
        [f.id(0), f.id(1)].map(|peer| {
            let view = state.peers.iter().find(|p| p.id == peer).unwrap();
            (
                BroadcastMember { peer, monitor: 0 },
                DisplayReview {
                    monitor_id: view.monitors[0].id.clone(),
                    session: view.session.clone().unwrap(),
                },
            )
        })
    };
    let submit = |members| {
        f.controller.call(Cmd::BroadcastReviewed {
            members,
            mode: Mode::Both,
        })
    };
    let initial = review();
    let mut wrong = initial.clone();
    wrong[1].1.session.push('0');
    assert!(submit(wrong.to_vec()).is_err());
    assert!(submit(vec![initial[0].clone(), initial[0].clone()]).is_err());

    let target = &f.targets[1];
    target
        .monitors
        .set(vec![monitor("external", 0, 0, 1920, 1080, true)]);
    target.monitors.notify();
    f.controller
        .expect_state("a replacement screen now uses the same index", |s| {
            s.peers
                .iter()
                .any(|p| p.id == f.id(1) && p.monitors.first().is_some_and(|m| m.id == "external"))
        });
    assert!(submit(initial.to_vec()).is_err());
    wait_idle(&f);
    assert_eq!(members(&f), None);
    assert!(f.targets.iter().all(|t| t.state().controlled_by.is_none()));
    submit(review().to_vec()).unwrap();
    f.controller
        .expect_state("both reviewed computers joined", |s| {
            s.focus.mode == FocusMode::Broadcast
                && s.focus.members.as_ref().is_some_and(|m| m.len() == 2)
        });
    emit(&f, DOWN);
    for i in [0, 1] {
        wait_received(&f, i, DOWN);
    }
    f.controller.call_ok(Cmd::BroadcastStop);
    wait_local(&f);
    for i in [0, 1] {
        wait_received(&f, i, UP);
        wait_free(&f, i);
    }
    target.call_ok(Cmd::SetPerms {
        peer: f.controller.id,
        perms: Perms {
            control: true,
            ..Perms::default()
        },
    });
    f.controller
        .expect_state("the second device withdrew broadcast access", |s| {
            s.peers
                .iter()
                .any(|p| p.id == f.id(1) && p.online && !p.their_perms.broadcast)
        });
    assert!(submit(review().to_vec()).is_err());
    wait_idle(&f);
}
