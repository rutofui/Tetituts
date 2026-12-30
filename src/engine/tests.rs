use super::capabilities::{compute_caps, shared_pointer_cap};
use super::control_events::{deny_text, end_text};
use super::roster::roster_for;
use super::sessions::close_error;
use super::snapshots::{focus_state, SNAPSHOT_INTERVAL};
use super::*;
use crate::engine::api::{Endpoint, PeerRecord};
use crate::proto::Perms;
use crate::testkit::net::MemoryStore;
use crate::testkit::{
    FixedMonitors, GrantedPermissions, ManualClock, ManualSession, MemoryClipboard, NoPower,
    RecordingSink, ScriptedSource,
};

fn hello(name: &str, caps: Caps, perms: Perms, monitors: usize) -> HelloInfo {
    HelloInfo {
        name: name.to_string(),
        os: Os::Linux,
        caps,
        controller: false,
        monitors: (0..monitors)
            .map(|i| MonitorInfo {
                id: format!("m{i}"),
                x: 0,
                y: 0,
                w: 100,
                h: 100,
                scale_milli: 1000,
                primary: i == 0,
            })
            .collect(),
        perms,
        receive_label: "Terima".into(),
    }
}

#[test]
fn manual_clock_is_an_engine_clock() {
    let c = Arc::new(ManualClock::new());
    let hits = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let h = hits.clone();
    EngineClock::on_advance(
        &*c,
        Box::new(move || {
            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
    );
    let t0 = EngineClock::now(&*c);
    let u0 = EngineClock::unix_ms(&*c);
    c.advance(Duration::from_secs(2));
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(EngineClock::now(&*c) - t0, Duration::from_secs(2));
    assert_eq!(EngineClock::unix_ms(&*c) - u0, 2000);
    assert!(EngineEnv::default().clock.unix_ms() > 0);
}

#[test]
fn snapshot_gate_limits_to_ten_hertz() {
    let t0 = Instant::now();
    let mut g = SnapshotGate::default();
    assert!(!g.due(t0), "tidak kotor -> tidak terbit");
    assert_eq!(g.next_deadline(t0), None);
    g.mark();
    assert!(g.due(t0), "kotor pertama terbit segera");
    g.emitted(t0);
    g.mark();
    assert!(!g.due(t0 + Duration::from_millis(50)));
    assert_eq!(
        g.next_deadline(t0 + Duration::from_millis(50)),
        Some(t0 + SNAPSHOT_INTERVAL)
    );
    assert!(g.due(t0 + SNAPSHOT_INTERVAL));
    g.emitted(t0 + SNAPSHOT_INTERVAL);
    assert!(!g.due(t0 + SNAPSHOT_INTERVAL + Duration::from_millis(1)));
}

#[test]
fn ev_waker_never_blocks_when_full() {
    let (tx, _rx) = EvTx::channel();
    let wake = tx.waker();
    for _ in 0..(EV_CAPACITY * 2) {
        wake();
    }
}

#[test]
fn caps_follow_adapters_and_sharing() {
    let none = compute_caps(
        SinkCaps::default(),
        SourceCaps::default(),
        ClipCaps::default(),
        false,
    );
    assert!(none.is_empty(), "komponen nol = tanpa kemampuan");
    let sink = SinkCaps {
        pointer_absolute: true,
        keyboard: true,
        buttons: true,
        scroll: true,
    };
    let src = SourceCaps {
        pointer_observe: true,
        barriers: false,
    };
    let clip = ClipCaps {
        text: true,
        files: false,
    };
    let caps = compute_caps(sink, src, clip, true);
    for f in [
        Caps::CONTROL_TARGET,
        Caps::CONTROL_SOURCE,
        Caps::POINTER_ABSOLUTE,
        Caps::BROADCAST_TARGET,
        Caps::CLIP_TEXT,
        Caps::FILE_RECEIVE,
        Caps::FILE_SEND,
        Caps::LAYOUT_SYNC,
    ] {
        assert!(caps.contains(f), "{f:?}");
    }
    assert!(!caps.contains(Caps::CLIP_FILES));
    // Pointer bersama: butuh pengaturan, pengamatan pointer dan pointer absolut.
    assert_eq!(
        shared_pointer_cap(true, sink, src),
        !cfg!(target_os = "linux")
    );
    assert!(!shared_pointer_cap(false, sink, src));
    assert!(!shared_pointer_cap(true, sink, SourceCaps::default()));
    assert!(!shared_pointer_cap(true, SinkCaps::default(), src));
    // Sink tanpa pointer absolut: tujuan Focus, bukan target Broadcast.
    let rel = SinkCaps {
        pointer_absolute: false,
        keyboard: true,
        ..SinkCaps::default()
    };
    let c = compute_caps(rel, SourceCaps::default(), ClipCaps::default(), false);
    assert!(c.contains(Caps::CONTROL_TARGET) && !c.contains(Caps::BROADCAST_TARGET));
    // `caps()` clipboard dibaca ulang: perubahan memengaruhi hasil (K30-43).
    let c2 = compute_caps(
        rel,
        SourceCaps::default(),
        ClipCaps {
            text: true,
            files: true,
        },
        false,
    );
    assert_ne!(c, c2);
}

#[test]
fn swap_default_only_when_exactly_one_side_is_macos() {
    for (me, peer, want) in [
        (Os::Macos, Os::Windows, true),
        (Os::Macos, Os::Linux, true),
        (Os::Windows, Os::Macos, true),
        (Os::Macos, Os::Macos, false),
        (Os::Windows, Os::Linux, false),
        (Os::Linux, Os::Linux, false),
    ] {
        assert_eq!(swap_default(me, peer), want, "{me:?} -> {peer:?}");
    }
}

/// Pointer bersama menyalakan sumber tanpa peran pengendali (lalu hanya ke
/// peer bersama), kecuali di Linux yang tidak pernah mengiklankan cap-nya.
#[test]
fn shared_pointer_source_rules() {
    let mut s = Settings::secure_defaults("a", 1, std::path::PathBuf::new());
    assert!(!shared_mode(&s) && !source_runs(&s) && !shared_only(&s));
    s.shared_pointer = true;
    let on = !cfg!(target_os = "linux");
    assert_eq!(
        (shared_mode(&s), source_runs(&s), shared_only(&s)),
        (on, on, on)
    );
    s.controller = true;
    assert!(source_runs(&s) && !shared_only(&s));
}

#[test]
fn effective_settings_prefers_file_and_fills_blanks() {
    let cfg = {
        let mut c = EngineConfig::new(
            "Mac A",
            0,
            "default",
            std::path::PathBuf::from("/r"),
            std::path::PathBuf::new(),
        );
        c.controller = true;
        c
    };
    let fresh = effective_settings(None, &cfg);
    assert_eq!(fresh.name, "Mac A");
    assert!(fresh.controller && fresh.listening && !fresh.auto_accept_files);
    let stored = Settings {
        port: 4000,
        controller: false,
        ..Settings::default()
    };
    let merged = effective_settings(Some(stored), &cfg);
    assert_eq!(merged.name, "Mac A", "nama kosong diisi dari config");
    assert_eq!(merged.receive_dir, std::path::PathBuf::from("/r"));
    assert_eq!(merged.port, 4000);
    assert!(!merged.controller, "berkas menang atas config.controller");
    let legacy = Settings {
        chord: crate::ports::Chord {
            ctrl: false,
            alt: false,
            shift: true,
            meta: false,
            key: "KeyA".into(),
        },
        ..Settings::default()
    };
    let fixed = effective_settings(Some(legacy), &cfg);
    assert_eq!(
        fixed.chord,
        crate::ports::Chord::default(),
        "chord Shift saja diganti bawaan"
    );
}

fn record(name: &str) -> PeerRecord {
    let id = Identity::generate().unwrap();
    TrustedPeer::new(id.certificate().clone(), name, Perms::default())
        .unwrap()
        .to_record()
}

#[test]
fn corrupt_peer_records_are_dropped_not_fatal() {
    let good = record("baik");
    let mut bad_id = record("id salah");
    bad_id.id = [9; 32];
    let mut bad_cert = record("sert rusak");
    bad_cert.cert_b64 = "!!!bukan-base64".into();
    let dup = good.clone();
    let (trust, dropped) = load_trust(&[good.clone(), bad_id, bad_cert, dup]);
    assert_eq!(dropped, 3);
    assert_eq!(trust.len(), 1);
    assert!(trust.contains(&good.id));
}

#[test]
fn pending_expires_after_ten_minutes_of_engine_time() {
    let t0 = Instant::now();
    assert!(!pending_expired(t0, t0 + Duration::from_secs(599)));
    assert!(pending_expired(t0, t0 + Duration::from_secs(600)));
    assert_eq!(pending_age(100, 160), Duration::from_secs(60));
    assert_eq!(pending_age(200, 100), Duration::ZERO, "jam mundur -> nol");
    assert_eq!(PENDING_TTL, Duration::from_secs(600));
}

#[test]
fn lock_and_sleep_are_independent_in_either_order_including_duplicate_events() {
    use SessionEvent::{DidWake, Locked, Unlocked, WillSleep};
    for (first, second) in [(Locked, WillSleep), (WillSleep, Locked)] {
        for (clear, last) in [(Unlocked, DidWake), (DidWake, Unlocked)] {
            let mut blocks = SessionBlocks::default();
            for event in [first, first, second, second, clear, clear] {
                blocks.update(event);
                assert!(blocks.blocked(), "{first:?} {second:?} {event:?}");
            }
            for event in [last, last] {
                blocks.update(event);
                assert!(!blocks.blocked());
            }
        }
    }
}

#[test]
fn focus_state_maps_router_view() {
    assert_eq!(focus_state(&FocusView::Local, None), FocusState::local());
    assert_eq!(
        focus_state(&FocusView::Peer([3; 32]), None),
        FocusState::remote([3; 32])
    );
    let bc = BroadcastInfo {
        attempt: 1,
        members: vec![([1; 32], 2), ([2; 32], 0)],
        mode: Mode::Both,
        evicted: Vec::new(),
    };
    let pending = focus_state(&FocusView::Local, Some(&bc));
    assert_eq!(focus_state(&FocusView::Peer([3; 32]), Some(&bc)), pending);
    assert_eq!(pending.mode, FocusMode::Broadcast);
    assert_eq!(pending.members, Some(vec![]));
    assert_eq!(pending.broadcast_mode, Some(api::BroadcastModeView::Both));
    // Anggota yang sudah dikeluarkan router tidak tampil; monitor dari parameter.
    let s = focus_state(
        &FocusView::Broadcast {
            members: vec![[1; 32]],
        },
        Some(&bc),
    );
    assert_eq!(s.mode, FocusMode::Broadcast);
    assert_eq!(
        s.members,
        Some(vec![api::BroadcastMember {
            peer: [1; 32],
            monitor: 2
        }])
    );
    assert_eq!(s.broadcast_mode, Some(api::BroadcastModeView::Both));
    assert_eq!(s.peer, None);
}

#[test]
fn roster_excludes_target_and_reflects_receive_ability() {
    let can = Perms {
        files_receive: true,
        ..Perms::default()
    };
    let open = vec![
        ([1; 32], hello("A", Caps::FILE_RECEIVE, can, 1)),
        ([2; 32], hello("B", Caps::FILE_RECEIVE, Perms::default(), 1)),
        ([3; 32], hello("C", Caps::empty(), can, 1)),
    ];
    let for_a = roster_for(Some([1; 32]), &open, None);
    assert_eq!(for_a.len(), 2);
    assert!(for_a.iter().all(|r| r.id != [1; 32]));
    assert!(!for_a[0].files_receive, "B tak mengizinkan terima");
    assert!(!for_a[1].files_receive, "C tanpa kemampuan FILE_RECEIVE");
    let all = roster_for(None, &open, None);
    assert_eq!(all.len(), 3);
    assert!(all[0].files_receive);
    assert_eq!(all[0].receive_label, "Terima");
}

#[test]
fn roster_lists_hub_first_so_targets_can_send_to_it() {
    let open = vec![([2; 32], hello("B", Caps::FILE_RECEIVE, Perms::default(), 1))];
    let hub = RosterView {
        via: None,
        id: [9; 32],
        name: "Hub".into(),
        files_receive: true,
        receive_label: "Masuk".into(),
    };
    let list = roster_for(Some([1; 32]), &open, Some(hub.clone()));
    assert_eq!(list[0], hub);
    assert_eq!(list[1].id, [2; 32]);
    assert_eq!(list.len(), 2);
    // Batas MAX_ROSTER tetap berlaku dengan hub di depan.
    let many: Vec<_> = (0..(MAX_ROSTER + 5))
        .map(|i| {
            (
                [i as u8 + 10; 32],
                hello("X", Caps::empty(), Perms::default(), 0),
            )
        })
        .collect();
    let capped = roster_for(None, &many, Some(hub));
    assert_eq!(capped.len(), MAX_ROSTER);
    assert_eq!(capped[0].id, [9; 32]);
}

#[test]
fn manual_address_limit_rejects_ninth_but_allows_known_ones() {
    let target: RouteTarget = "10.0.0.9:24832".parse().unwrap();
    let mut have: Vec<String> = (1..=8).map(|i| format!("10.0.0.{i}:24832")).collect();
    have.push(format!("{REMEMBERED_PREFIX}10.0.0.99:24832"));
    assert!(
        manual_full(&have, &target),
        "ke-9 ditolak; `last:` tak dihitung"
    );
    let known: RouteTarget = "10.0.0.3:24832".parse().unwrap();
    assert!(
        !manual_full(&have, &known),
        "alamat yang sudah ada tidak menambah"
    );
    have.pop();
    have.pop();
    assert!(!manual_full(&have, &target), "7 alamat: masih muat");
}

#[test]
fn lifecycle_fence_checks_live_actor_and_shutdown_releases_listener() {
    let temp = crate::testkit::TempDir::new("lifecycle");
    let cfg = EngineConfig::new(
        "Lifecycle",
        0,
        "test",
        temp.path().join("recv"),
        temp.path().join("cache"),
    );
    let env = EngineEnv {
        net: NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..Default::default()
        },
        ..Default::default()
    };
    let (engine, events) = start_with(
        cfg,
        Identity::generate().unwrap(),
        fake_adapters(),
        Box::new(MemoryStore::default()),
        env,
    )
    .unwrap();
    let port = loop {
        if let EngineEvent::State(s) = events.recv_timeout(Duration::from_secs(2)).unwrap() {
            assert!(s.me.listening);
            break s.me.port;
        }
    };
    engine.call(Cmd::OpenPairing).unwrap();
    assert!(engine.call(Cmd::AcquireLifecycle).is_err());
    engine.call(Cmd::ClosePairing).unwrap();
    let acquire = || match engine.call(Cmd::AcquireLifecycle).unwrap() {
        Reply::LifecyclePermit { epoch } => epoch,
        _ => panic!("expected epoch"),
    };
    let first = acquire();
    assert!(engine.call(Cmd::AcquireLifecycle).is_err());
    assert!(engine.call(Cmd::OpenPairing).is_err());
    engine.call(Cmd::ReleaseLifecycle(first)).unwrap();
    let second = acquire();
    assert_ne!(first, second);
    assert!(engine.call(Cmd::ReleaseLifecycle(first)).is_err());
    engine
        .call_timeout(Cmd::ShutdownLifecycle(second), Duration::from_secs(5))
        .unwrap();
    std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
}

pub(super) fn pairing_engine() -> (Engine, crate::testkit::net::StoreHandle) {
    let store = MemoryStore::default();
    let sh = store.handle();
    let cfg = EngineConfig::new(
        "Uji",
        0,
        "default",
        std::path::PathBuf::from("/tmp/terima"),
        std::path::PathBuf::new(),
    );
    let env = EngineEnv {
        net: NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..NetTuning::default()
        },
        ..EngineEnv::default()
    };
    let (eng, _ev, _out) = build(
        cfg,
        Identity::generate().unwrap(),
        fake_adapters(),
        Box::new(store),
        env,
    )
    .unwrap();
    (eng, sh)
}

fn paired(peer: &Identity, dialed: &str) -> PairedPeer {
    PairedPeer {
        attempt: 0,
        paired: crate::pairing::Paired {
            peer_cert: peer.certificate().clone(),
            fingerprint: peer.fingerprint(),
            name: "lawan".into(),
            pending: false,
        },
        perms: Perms::default(),
        make_controller: false,
        inbound: None,
        dialed: Some(dialed.parse().unwrap()),
    }
}

#[test]
fn a_forgotten_dial_cannot_finish_the_next_pairing_attempt() {
    let (mut eng, _) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    let old = net::DialAttempt::default();
    eng.store_paired(paired(&peer, "127.0.0.1:24832"), eng.now())
        .unwrap();
    eng.entry_mut(id).dial.inflight = Some(old.clone());
    eng.cmd_forget(id).unwrap();
    assert!(old.stopped());

    eng.store_paired(paired(&peer, "127.0.0.1:24832"), eng.now())
        .unwrap();
    let current = net::DialAttempt::default();
    eng.entry_mut(id).dial.inflight = Some(current.clone());
    eng.handle_net(NetEvent::DialFailed {
        peer: id,
        attempt: old,
        errors: vec![],
    });
    let entry = &eng.core.peers[&id];
    assert!(entry.dial.inflight.as_ref().unwrap().same_as(&current));
    assert!(entry.last_error.is_none());
    assert!(!current.stopped());
    assert!(eng.finish());
}

#[test]
fn stopping_a_dial_preserves_a_new_request_while_the_worker_finishes() {
    let (mut eng, _) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    eng.store_paired(paired(&peer, "127.0.0.1:24832"), eng.now())
        .unwrap();
    let current = net::DialAttempt::default();
    eng.entry_mut(id).dial.inflight = Some(current.clone());
    eng.cmd_disconnect(id).unwrap();
    assert!(current.stopped());
    eng.cmd_connect(id).unwrap();
    assert!(!eng.dial_candidate(&eng.core.peers[&id]));
    eng.handle_net(NetEvent::DialFailed {
        peer: id,
        attempt: current,
        errors: vec![],
    });
    let entry = &eng.core.peers[&id];
    assert!(entry.dial.inflight.is_none());
    assert!(entry.dial.forced && eng.dial_candidate(entry));
    assert!(entry.last_error.is_none());
    assert_eq!(entry.dial.backoff.failures(), 0);
    assert!(eng.finish());
}

#[test]
fn bluetooth_recovery_respects_disconnect_auto_connect_and_forget() {
    let (mut eng, _) = pairing_engine();
    eng.cmd_set_listening(false).unwrap();
    let radio = crate::testkit::FakeBle::new();
    eng.core.net.attach_ble(radio.transport("central"));
    let now = eng.now();
    let network = Identity::generate().unwrap();
    eng.store_paired(paired(&network, "127.0.0.1:24000"), now)
        .unwrap();
    eng.entry_mut(network.fingerprint()).dial.forced = false;
    eng.entry_mut(network.fingerprint())
        .dial
        .backoff
        .on_failure(now);
    let remote = Identity::generate().unwrap();
    let id = remote.fingerprint();
    eng.store_paired(paired(&remote, "ble://remote"), now)
        .unwrap();
    eng.entry_mut(id).dial.forced = false;
    let begin = |eng: &mut Engine| {
        eng.entry_mut(id).dial.backoff.on_failure(now);
        eng.recover_bluetooth(now);
        loop {
            let ev = eng.rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if let Ev::Net(NetEvent::BleStatus(scan, api::BleStatus::Active)) = ev {
                eng.handle_net(NetEvent::BleStatus(scan.clone(), api::BleStatus::Active));
                assert!(eng.core.net.ble_deadline().is_some());
                return scan;
            }
        }
    };
    let stopped = |eng: &mut Engine, scan: Arc<std::sync::atomic::AtomicBool>| {
        eng.recover_bluetooth(now);
        assert!(scan.load(std::sync::atomic::Ordering::Acquire));
        assert!(eng.core.net.ble_deadline().is_none());
        assert!(
            eng.next_dial_at(&eng.core.peers[&network.fingerprint()], now)
                .unwrap()
                > now
        );
    };
    let scan = begin(&mut eng);
    eng.cmd_disconnect(id).unwrap();
    stopped(&mut eng, scan);
    eng.cmd_connect(id).unwrap();
    eng.entry_mut(id).dial.forced = false;
    let scan = begin(&mut eng);
    eng.cmd_set_peer_options(id, false, false).unwrap();
    stopped(&mut eng, scan);
    eng.cmd_set_peer_options(id, true, false).unwrap();
    let scan = begin(&mut eng);
    eng.cmd_forget(id).unwrap();
    stopped(&mut eng, scan);
    assert!(eng.finish());
}

#[test]
fn startup_waits_only_for_automatic_tailnet_connections_until_lan_is_available() {
    let (mut eng, _) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    let now = eng.now();
    eng.store_paired(paired(&peer, "100.70.1.2:24832"), now)
        .unwrap();
    eng.core.last_os_poll = Some(now);
    eng.core.snapshot.emitted(now);
    let until = now + Duration::from_millis(500);
    eng.core.lan_startup_until = Some(until);
    // Explicit requests can start immediately. Automatic retries wait for mDNS.
    assert_eq!(eng.next_deadline(now), Some(now));
    eng.entry_mut(id).dial.forced = false;
    eng.maybe_dial(now);
    assert!(eng.core.peers[&id].dial.inflight.is_none());
    assert_eq!(eng.next_deadline(now), Some(until));
    assert_eq!(eng.next_deadline(until), Some(until));
    eng.core
        .net
        .add_manual(id, "192.168.1.8:24832".parse().unwrap());
    assert_eq!(eng.next_deadline(now), Some(now));
    assert!(eng.finish());
}

#[test]
fn abandoned_lifecycle_request_restores_admission_and_replays_monitor_change() {
    let (mut eng, _) = pairing_engine();
    let (handle, calls) = EngineHandle::channel();
    // No actor is reading yet. The request stays queued after the caller gives up.
    assert!(handle
        .call_timeout(Cmd::AcquireLifecycle, Duration::ZERO)
        .is_err());
    eng.handle_call(calls.try_recv().unwrap());
    assert!(eng.lifecycle.waiting());

    eng.core.local_monitors.clear();
    eng.handle_os(OsEvent::MonitorsChanged);
    assert!(eng.core.local_monitors.is_empty());

    let until = Instant::now() + Duration::from_secs(3);
    while eng.lifecycle.waiting() && Instant::now() < until {
        eng.poll_fence();
        std::thread::yield_now();
    }
    assert!(!eng.lifecycle.fenced());
    assert_eq!(eng.core.local_monitors.len(), 1);
    assert!(eng.finish());
}

#[test]
fn broadcast_tracks_only_requested_members_until_they_rejoin() {
    let (mut eng, _) = pairing_engine();
    let (first, second, other) = ([1; 32], [2; 32], [3; 32]);
    eng.handle_ctl(CtlEvent::BroadcastStarted {
        attempt: 2,
        members: vec![(first, 1), (second, 2)],
        mode: Mode::Both,
    });
    let focus = |members| CtlEvent::Focus(FocusView::Broadcast { members });
    eng.handle_ctl(CtlEvent::BroadcastRemoved {
        attempt: 1,
        peer: second,
    });
    eng.handle_ctl(CtlEvent::BroadcastRemoved {
        attempt: 2,
        peer: other,
    });
    assert!(eng.build_state().focus.evicted.is_empty());
    eng.handle_ctl(CtlEvent::BroadcastRemoved {
        attempt: 2,
        peer: first,
    });
    assert_eq!(eng.build_state().focus.evicted, [first]);
    eng.handle_ctl(focus(vec![second]));
    eng.handle_ctl(focus(vec![first, second, other]));
    assert!(eng.build_state().focus.evicted.is_empty());
    eng.handle_ctl(focus(vec![second]));
    eng.handle_ctl(CtlEvent::BroadcastEnded(1));
    assert_eq!(eng.core.broadcast.as_ref().unwrap().evicted, [first]);
    eng.handle_ctl(focus(vec![first, second]));
    assert!(eng.core.broadcast.as_ref().unwrap().evicted.is_empty());
    eng.handle_ctl(CtlEvent::BroadcastEnded(2));
    assert!(eng.core.broadcast.is_none());
    assert!(eng.finish());
}

#[test]
fn later_snapshots_keep_the_latest_requested_focus_result() {
    let (mut eng, _) = pairing_engine();
    eng.core.pending_focus_request = Some(3);
    eng.handle_ctl(CtlEvent::FocusRequestFinished(1));
    assert_eq!(eng.core.focus_request_finished, None);
    eng.handle_ctl(CtlEvent::FocusRequestFinished(3));
    eng.handle_ctl(CtlEvent::FocusRequestFinished(2));
    assert_eq!(eng.core.focus_request_finished, Some(3));
}

#[test]
fn shared_focus_expiry_preserves_cleanup_and_ignores_stale_generations() {
    let (mut eng, _) = pairing_engine();
    let peer = [1; 32];
    eng.core.shared_incoming.insert(peer, 2);
    eng.core.shared_focus = Some((peer, 2));
    eng.handle_ctl(CtlEvent::Target(TargetEvent::SharedFocusEnded {
        peer,
        gen: 1,
    }));
    assert_eq!(eng.core.shared_focus, Some((peer, 2)));
    eng.handle_ctl(CtlEvent::Target(TargetEvent::SharedFocusEnded {
        peer,
        gen: 2,
    }));
    assert_eq!(eng.core.shared_focus, None);
    assert_eq!(eng.core.shared_incoming.get(&peer), Some(&2));
    eng.core.shared_focus = Some(([2; 32], 1));
    eng.handle_ctl(CtlEvent::Target(TargetEvent::LeaseEnded {
        peer,
        gen: 2,
        why: EndReason::Expired,
        shared: true,
        interrupted_button: false,
    }));
    assert!(eng.core.shared_incoming.is_empty());
    assert_eq!(eng.core.shared_focus, Some(([2; 32], 1)));
}

#[test]
fn portal_button_interruption_supplies_local_advice_instead_of_a_second_warning() {
    let (mut eng, _) = pairing_engine();
    let (tx, rx) = mpsc::channel();
    eng.core.out = tx;
    let peer = [3; 32];
    for shared in [false, true] {
        if shared {
            eng.core.shared_incoming.insert(peer, 1);
            eng.core.shared_focus = Some((peer, 1));
        } else {
            eng.core.incoming = Some((peer, 1, LeasePurpose::Focus));
            eng.core.controlled_by = Some(ControlledBy {
                peer,
                broadcast: false,
            });
        }
        let ended = |gen| {
            CtlEvent::Target(TargetEvent::LeaseEnded {
                peer,
                gen,
                why: EndReason::Error,
                shared,
                interrupted_button: true,
            })
        };
        eng.handle_ctl(ended(0));
        assert_eq!(eng.core.shared_focus.is_some(), shared);
        assert_eq!(eng.core.controlled_by.is_some(), !shared);
        assert!(!rx
            .try_iter()
            .any(|e| matches!(e, EngineEvent::Notice { .. })));
        eng.handle_ctl(ended(1));
        eng.handle_ctl(ended(1));
        let notices: Vec<_> = rx
            .try_iter()
            .filter_map(|e| match e {
                EngineEvent::Notice { code, message } => Some((code, message)),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, notice::REMOTE_BUTTON_INTERRUPTED);
        assert!(notices[0].1.contains("release the mouse buttons"));
        assert!(notices[0].1.contains("this computer"));
        assert!(eng.core.controlled_by.is_none() && eng.core.incoming.is_none());
        assert!(eng.core.shared_incoming.is_empty());
        assert!(eng.core.shared_focus.is_none());
    }
    assert!(eng.finish());
}

#[test]
fn storage_errors_suggest_recovery_without_exposing_paths() {
    use io::ErrorKind::*;
    for (kind, tip) in [
        (PermissionDenied, "can write to its settings folder"),
        (ReadOnlyFilesystem, "read-only"),
        (StorageFull, "free up space"),
        (QuotaExceeded, "free up space"),
        (WouldBlock, "try again"),
        (Other, "storage"),
    ] {
        let error = storage_err(&io::Error::new(kind, "/private/profile/user-name.json"));
        assert_eq!(error.code, api::codes::STORAGE);
        assert!(error.message.to_lowercase().contains(tip));
        assert!(!error.message.contains("user-name"));
        assert!(!error.message.contains(&format!("{kind:?}")));
    }
}

#[test]
fn listening_retry_cannot_turn_incoming_connections_back_on() {
    let (mut eng, store) = pairing_engine();
    let reviewed = eng.core.settings.port;
    eng.cmd_set_listening(false).unwrap();
    let revision = eng.settings_rev();
    let writes = store.save_settings_calls();
    for result in [eng.cmd_retry_listening(reviewed), eng.cmd_retry_bluetooth()] {
        assert_eq!(result.unwrap_err().code, api::codes::SETTINGS_CONFLICT);
    }
    assert!(!eng.core.settings.listening);
    assert!(eng.core.net.listening_port().is_none());
    assert_eq!(eng.settings_rev(), revision);
    assert!(!store.settings().unwrap().listening);
    assert_eq!(store.save_settings_calls(), writes);
}

#[test]
fn listening_retry_checks_the_reviewed_port_and_never_saves() {
    let (mut eng, store) = pairing_engine();
    eng.cmd_set_listening(true).unwrap();
    let reviewed = eng.core.settings.port;
    let bound = eng.core.net.listening_port().unwrap();
    let writes = store.save_settings_calls();
    let revision = eng.settings_rev();
    store.fail_all_saves();
    assert_eq!(
        eng.cmd_retry_listening(reviewed.wrapping_add(1))
            .unwrap_err()
            .code,
        api::codes::SETTINGS_CONFLICT
    );
    assert_eq!(eng.cmd_retry_listening(reviewed), Ok(Reply::Done));
    assert_eq!(
        eng.cmd_retry_bluetooth().unwrap_err().code,
        api::codes::SETTINGS_CONFLICT
    );
    assert_eq!(eng.core.net.listening_port(), Some(bound));
    assert_eq!(eng.settings_rev(), revision);
    assert_eq!(store.save_settings_calls(), writes);
}

#[test]
fn listening_retry_for_bluetooth_preserves_the_active_port_and_scan() {
    let (mut eng, store) = pairing_engine();
    eng.cmd_set_listening(true).unwrap();
    let bound = eng.core.net.listening_port().unwrap();
    let mut settings = eng.core.settings.clone();
    settings.integrations.ble = true;
    eng.apply_settings(settings).unwrap();
    let fake = crate::testkit::FakeBle::new();
    eng.core.net.attach_ble(fake.transport("listener"));
    eng.core.net.browse_ble(true).unwrap();
    let scan = eng.core.net.ble_view().unwrap().scan_id;

    // A failed change preserves the previous TCP listener. Trying Bluetooth
    // again must not bind a new port, even once the requested port is free.
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut changed = eng.core.settings.clone();
    changed.port = busy.local_addr().unwrap().port();
    assert_eq!(eng.apply_settings(changed).unwrap_err().code, err::LISTEN);
    drop(busy);
    let writes = store.save_settings_calls();
    let revision = eng.settings_rev();
    let (handle, calls) = api::EngineHandle::channel();
    let caller = std::thread::spawn(move || handle.call(Cmd::RetryBluetooth));
    eng.handle_call(calls.recv().unwrap());
    assert_eq!(caller.join().unwrap(), Ok(Reply::Done));
    assert_eq!(eng.core.net.listening_port(), Some(bound));
    assert_eq!(eng.core.net.ble_view().unwrap().scan_id, scan);
    assert_eq!(eng.settings_rev(), revision);
    assert_eq!(store.save_settings_calls(), writes);
}

#[test]
fn the_theme_is_saved_alone_and_a_stale_choice_is_refused() {
    let (mut eng, store) = pairing_engine();
    let edit = |json: &str| serde_json::from_str::<api::SettingsPatch>(json).unwrap();
    let before = eng.core.settings.clone();
    let dark = r#"{"theme":{"before":"system","after":"dark"}}"#;
    let Reply::SettingsPatched { settings, .. } = eng.cmd_patch_settings(edit(dark)).unwrap()
    else {
        panic!("a patch answers with the saved settings");
    };
    let expected = api::Settings {
        theme: api::Theme::Dark,
        ..before
    };
    assert_eq!(settings, expected);
    assert_eq!(store.settings(), Some(expected.clone()));
    let stale = r#"{"theme":{"before":"system","after":"light"}}"#;
    let error = eng.cmd_patch_settings(edit(stale)).unwrap_err();
    assert_eq!(error.code, api::codes::SETTINGS_CONFLICT);
    assert_eq!(eng.core.settings, expected);
    assert!(serde_json::from_str::<api::SettingsPatch>(
        r#"{"theme":{"before":"system","after":"sepia"}}"#
    )
    .is_err());
}

#[test]
fn clipboard_receipt_identifies_the_policy_change_after_an_unrelated_settings_save() {
    let (mut eng, _) = pairing_engine();
    let mut renamed = eng.core.settings.clone();
    renamed.name = "Studio East".into();
    let paused = renamed.clipboard_paused;
    eng.cmd_update_settings(renamed).unwrap();
    let previous = eng.settings_rev();

    for (on, expected) in [
        (!paused, previous + 1),
        (!paused, previous + 1),
        (paused, previous + 2),
    ] {
        let reply = eng.cmd_sharing(Cmd::ClipboardPause(on)).unwrap();
        let Reply::SettingsPatched {
            settings_rev,
            settings,
        } = reply
        else {
            panic!("clipboard changes must identify the saved revision");
        };
        assert_eq!(settings_rev, expected);
        assert_eq!(settings_rev, eng.settings_rev());
        assert_eq!(settings.clipboard_paused, on);
        assert_eq!(settings.name, "Studio East");
    }
}

#[test]
fn reviewed_peer_edits_cannot_restore_control_even_after_failed_removal() {
    use api::{PeerEdit, SettingEdit};

    let (mut eng, store) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    eng.store_paired(paired(&peer, "127.0.0.1:24832"), Instant::now())
        .unwrap();
    let mut initial = eng.require_peer(&id).unwrap().perms;
    initial.control = true;
    initial.clip_read = false;
    eng.cmd_set_perms(id, initial).unwrap();

    let edit = |before, after| PeerEdit::Permissions(SettingEdit { before, after });
    let mut revoked = initial;
    revoked.control = false;
    eng.cmd_edit_peer(id, edit(initial, revoked)).unwrap();
    store.fail_all_saves();
    assert!(eng.cmd_forget(id).is_err());
    store.clear_failure();

    let mut stale = initial;
    stale.clip_read = true;
    let err = eng.cmd_edit_peer(id, edit(initial, stale)).unwrap_err();
    assert_eq!(err.code, api::codes::SETTINGS_CONFLICT);
    assert_eq!(eng.require_peer(&id).unwrap().perms, revoked);
    assert_eq!(store.peers()[0].perms, revoked);

    let mut reviewed = revoked;
    reviewed.clip_read = true;
    eng.cmd_edit_peer(id, edit(revoked, reviewed)).unwrap();
    assert_eq!(store.peers()[0].perms, reviewed);
    eng.cmd_forget(id).unwrap();
    let err = eng.cmd_edit_peer(id, edit(reviewed, initial)).unwrap_err();
    assert_eq!(err.code, api::codes::UNKNOWN_PEER);
    assert!(store.peers().is_empty());
}

#[test]
fn reviewed_peer_edits_are_independent_and_compare_the_entire_group() {
    use api::{PeerEdit, SettingEdit};

    let (mut eng, store) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    eng.store_paired(paired(&peer, "127.0.0.1:24832"), Instant::now())
        .unwrap();
    let mut perms = eng.require_peer(&id).unwrap().perms;
    perms.files_receive = true;
    eng.cmd_set_perms(id, perms).unwrap();
    let initial = eng.require_peer(&id).unwrap().options;
    let connection = |auto_connect, swap_ctrl_cmd| PeerEdit::Connection {
        auto_connect: SettingEdit {
            before: initial.auto_connect,
            after: auto_connect,
        },
        swap_ctrl_cmd: SettingEdit {
            before: initial.swap_ctrl_cmd,
            after: swap_ctrl_cmd,
        },
    };
    let files = |after| {
        PeerEdit::Files(SettingEdit {
            before: initial.files,
            after,
        })
    };
    let mut approved = initial.files;
    approved.allow_drop = true;
    eng.cmd_edit_peer(id, files(approved)).unwrap();
    eng.cmd_edit_peer(id, connection(!initial.auto_connect, initial.swap_ctrl_cmd))
        .unwrap();

    let mut stale = initial.files;
    stale.accept_direct = true;
    for edit in [
        files(stale),
        connection(initial.auto_connect, !initial.swap_ctrl_cmd),
    ] {
        let err = eng.cmd_edit_peer(id, edit).unwrap_err();
        assert_eq!(err.code, api::codes::SETTINGS_CONFLICT);
    }
    let current = eng.require_peer(&id).unwrap();
    assert_eq!(current.options.files, approved);
    assert_eq!(current.options.auto_connect, !initial.auto_connect);
    assert_eq!(current.options.swap_ctrl_cmd, initial.swap_ctrl_cmd);
    assert_eq!(store.peers(), vec![current.to_record()]);
}

#[test]
fn failed_forget_preserves_the_saved_grant_until_a_new_decision() {
    let (mut eng, store) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    eng.store_paired(paired(&peer, "127.0.0.1:24832"), Instant::now())
        .unwrap();
    let mut perms = eng.require_peer(&id).unwrap().perms;
    perms.control = true;
    eng.cmd_set_perms(id, perms).unwrap();

    store.fail_all_saves();
    let Err(error) = eng.cmd_forget(id) else {
        panic!("forget must not claim success when storage rejects the change");
    };
    assert_eq!(error.code, api::codes::STORAGE);
    assert!(eng.require_peer(&id).unwrap().perms.control);
    assert!(store.peers()[0].perms.control);

    store.clear_failure();
    eng.cmd_forget(id).unwrap();
    assert!(eng.require_peer(&id).is_err());
    assert!(store.peers().is_empty());
}

#[test]
fn failed_peer_edits_preserve_first_hello_default_and_permissions() {
    let (mut eng, store) = pairing_engine();
    let peer = Identity::generate().unwrap();
    let id = peer.fingerprint();
    eng.store_paired(paired(&peer, "127.0.0.1:24832"), Instant::now())
        .unwrap();
    let before = eng.require_peer(&id).unwrap();
    assert!(eng.require_peer(&id).unwrap().awaiting_peer_os);
    store.fail_all_saves();
    assert!(eng.cmd_set_peer_options(id, false, false).is_err());
    let mut perms = before.perms;
    perms.control = !perms.control;
    assert!(eng.cmd_set_perms(id, perms).is_err());
    assert_eq!(eng.require_peer(&id).unwrap(), before);
    assert_eq!(store.peers(), vec![before.to_record()]);
    assert!(eng.require_peer(&id).unwrap().awaiting_peer_os);

    store.clear_failure();
    eng.cmd_set_peer_options(id, false, false).unwrap();
    assert!(!eng.require_peer(&id).unwrap().awaiting_peer_os);
    assert!(!store.peers()[0].auto_connect);
    assert!(!store.peers()[0].awaiting_peer_os);
}

/// simpan pairing gagal = alamat Manual hasil dial dikembalikan, baik peer
/// baru (old=None) maupun peer yang sudah dipercaya (old=Some).
#[test]
fn diagnostics_write_is_marked_local_for_clipboard_sync() {
    let (mut engine, _) = pairing_engine();
    let (handle, rx) = api::EngineHandle::channel();
    let caller =
        std::thread::spawn(move || handle.call(Cmd::CopyDiagnostics("local report".into())));
    engine.handle_call(rx.recv().unwrap());
    assert_eq!(caller.join().unwrap(), Ok(Reply::Done));
    let clip = engine.core.clipboard.read().unwrap();
    assert!(clip.ours);
    assert_eq!(
        clip.content,
        crate::ports::ClipContent::Text("local report".into())
    );
}

#[test]
fn failed_pairing_save_restores_manual_addresses() {
    let (mut eng, sh) = pairing_engine();
    let now = Instant::now();
    let (b, c) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let (bid, cid) = (b.fingerprint(), c.fingerprint());
    eng.store_paired(paired(&b, "10.0.0.1:24832"), now).unwrap();
    let saved = eng.core.net.persisted_addresses(bid);
    assert_eq!(saved, vec!["10.0.0.1:24832".to_string()]);

    sh.fail_all_saves();
    // old=Some: pairing ulang lewat alamat baru gagal disimpan.
    assert!(eng.store_paired(paired(&b, "10.0.0.2:24832"), now).is_err());
    assert_eq!(eng.core.net.persisted_addresses(bid), saved);
    assert_eq!(eng.core.trust.get(&bid).unwrap().addresses, saved);
    // old=None: peer baru gagal disimpan, tak ada alamat yatim.
    assert!(eng.store_paired(paired(&c, "10.0.0.3:24832"), now).is_err());
    assert!(eng.core.net.persisted_addresses(cid).is_empty());
    assert!(eng.core.trust.get(&cid).is_none());

    // Persist berikutnya yang sukses tidak membawa alamat yang gagal.
    sh.clear_failure();
    eng.commit_peers(None, None).unwrap();
    let rec = sh.peers().into_iter().find(|r| r.id == bid).unwrap();
    assert_eq!(rec.addresses, saved);
}

#[test]
fn identify_numbers_monitors_globally() {
    let (mine, per, total) = identify_plan(2, &[([1; 32], 1), ([2; 32], 2), ([3; 32], 0)]);
    assert_eq!(mine, vec![(0, 1), (1, 2)]);
    assert_eq!(per[&[1; 32]], vec![(0, 3)]);
    assert_eq!(per[&[2; 32]], vec![(0, 4), (1, 5)]);
    assert!(per[&[3; 32]].is_empty());
    assert_eq!(total, 5);
    assert_eq!(identify_text(3, &mine), "3;0=1,1=2");
    assert_eq!(identify_plan(0, &[]).2, 0);
}

#[test]
fn device_name_for_discovery_survives_recovery_and_rejects_controls() {
    let cfg = EngineConfig::new("Desk (blue)", 24832, "blue", "/r".into(), "/cache".into());
    let fresh = effective_settings(None, &cfg);
    assert_eq!(fresh.name, "Desk (blue)");
    let mut saved = fresh;
    saved.name = "Ruang 👩‍💻".into();
    assert!(validate_settings(&saved).is_ok());
    assert_eq!(
        effective_settings(Some(saved.clone()), &cfg).name,
        saved.name
    );
    for c in [
        '\n', '\t', '\0', '\u{85}', '\u{061c}', '\u{202e}', '\u{2066}', '\u{200b}',
    ] {
        saved.name = format!("Desk{c} A");
        assert!(validate_settings(&saved).is_err(), "U+{:04X}", c as u32);
        assert_eq!(effective_settings(Some(saved.clone()), &cfg).name, "Desk A");
    }
    saved.name = "家".repeat(24);
    assert_eq!(effective_settings(Some(saved), &cfg).name, "家".repeat(21));
}

#[test]
fn settings_validation_rejects_bad_input() {
    let ok = Settings::secure_defaults("Mac", 0, std::path::PathBuf::from("/r"));
    assert!(validate_settings(&ok).is_ok());
    let mut s = ok.clone();
    s.name = "  ".into();
    assert_eq!(
        validate_settings(&s).unwrap_err().code,
        api::codes::INVALID_ARGUMENT
    );
    s.name = "x".repeat(MAX_NAME_BYTES + 1);
    assert!(validate_settings(&s).is_err());
    let mut s = ok;
    s.chord.key = "TidakAda".into();
    assert!(validate_settings(&s).is_err());
}

#[test]
fn clamp_bytes_respects_char_boundaries() {
    assert_eq!(clamp_bytes("abc", 10), "abc");
    assert_eq!(clamp_bytes("abcdef", 3), "abc");
    // "é" = 2 byte: memotong di tengah karakter mundur ke batas.
    assert_eq!(clamp_bytes("aé", 2), "a");
    assert_eq!(clamp_bytes("éé", 3), "é");
}

#[test]
fn closing_reasons_have_short_private_free_text() {
    assert_eq!(close_error(&CloseWhy::Local), None);
    assert_eq!(close_error(&CloseWhy::PeerBye(ByeReason::Duplicate)), None);
    assert!(close_error(&CloseWhy::HelloTimeout).is_some());
    // A slow answer is not the other computer misbehaving.
    assert_ne!(
        close_error(&CloseWhy::LeaseTimeout),
        close_error(&CloseWhy::Protocol("frame before Hello"))
    );
    assert!(close_error(&CloseWhy::Transport(io::ErrorKind::TimedOut))
        .unwrap()
        .contains("TimedOut"));
    assert_eq!(deny_text(DenyReason::Locked), "screen is locked");
    assert_eq!(end_text(EndReason::Revoked), "access was removed");
}

#[test]
fn only_recent_input_or_a_moving_transfer_keeps_the_computer_awake() {
    use super::capabilities::in_use;
    use api::TransferState::*;
    let none = || std::iter::empty();
    assert!(!in_use(None, none()), "a connection alone is not use");
    assert!(in_use(Some(Duration::ZERO), none()));
    assert!(in_use(
        Some(AWAKE_AFTER_INPUT - Duration::from_secs(1)),
        none()
    ));
    assert!(!in_use(Some(AWAKE_AFTER_INPUT), none()));
    for moving in [Preparing, Accepted, Running, Verified] {
        assert!(in_use(None, [Queued, moving].iter()));
    }
    let conflict = Conflict { entries: vec![] };
    let waiting = [Queued, Offered, Suspended, conflict, Cancelled, Declined];
    assert!(!in_use(None, waiting.iter()));
}

#[test]
fn listener_can_stop_while_the_actor_queue_is_full() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (ev, rx) = EvTx::channel();
    let failure = || NetEvent::ListenFailed {
        listener: Arc::new(AtomicBool::new(false)),
        error: io::ErrorKind::Other,
        detail: "test".into(),
    };
    let stopped = Arc::new(AtomicBool::new(false));
    ev.net_until_stopped(failure(), &stopped);
    assert!(matches!(
        rx.try_recv(),
        Ok(Ev::Net(NetEvent::ListenFailed { .. }))
    ));
    for _ in 0..EV_CAPACITY {
        ev.tx.try_send(Ev::Wake).unwrap();
    }
    let cancel = stopped.clone();
    let (done, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        ev.net_until_stopped(failure(), &cancel);
        let _ = done.send(());
    });
    assert_eq!(
        done_rx.recv_timeout(Duration::from_millis(20)),
        Err(RecvTimeoutError::Timeout)
    );
    stopped.store(true, Ordering::Release);
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.join().unwrap();
    assert!(rx.try_iter().all(|event| matches!(event, Ev::Wake)));
}

#[test]
fn min_opt_picks_earliest() {
    let t = Instant::now();
    let later = t + Duration::from_secs(1);
    assert_eq!(min_opt(None, None), None);
    assert_eq!(min_opt(Some(later), None), Some(later));
    assert_eq!(min_opt(Some(later), Some(t)), Some(t));
}

fn fake_adapters() -> Adapters {
    Adapters {
        sink: Box::new(RecordingSink::new()),
        source: Box::new(ScriptedSource::observing()),
        monitors: Box::new(FixedMonitors::single()),
        clipboard: Box::new(MemoryClipboard::new()),
        session: Box::new(ManualSession::new()),
        permissions: Box::new(GrantedPermissions::new()),
        power: Box::new(NoPower),
        ble: None,
    }
}

fn next_state(rx: &Receiver<EngineEvent>) -> AppState {
    loop {
        match rx.recv_timeout(Duration::from_secs(5)).expect("State") {
            EngineEvent::State(s) => return s,
            _ => continue,
        }
    }
}

fn start_peer(name: &str) -> (EngineHandle, Receiver<EngineEvent>) {
    let cfg = EngineConfig::new(
        name,
        0,
        "default",
        std::path::PathBuf::from("/tmp/terima"),
        std::path::PathBuf::new(),
    );
    let env = EngineEnv {
        net: NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..NetTuning::default()
        },
        ..EngineEnv::default()
    };
    start_with(
        cfg,
        Identity::generate().unwrap(),
        fake_adapters(),
        Box::new(MemoryStore::default()),
        env,
    )
    .expect("start")
}

/// Tunggu event pertama yang cocok (maks 15 detik).
fn wait_for<T>(rx: &Receiver<EngineEvent>, mut f: impl FnMut(&EngineEvent) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let ev = rx
            .recv_timeout(left)
            .expect("event yang ditunggu tidak datang");
        if let Some(t) = f(&ev) {
            return t;
        }
    }
}

/// Pairing ujung ke ujung lalu sambung kendali sendiri (pemrakarsa = pengendali).
#[test]
fn two_engines_pair_then_connect_and_expose_session() {
    let (a, arx) = start_peer("A");
    let (b, brx) = start_peer("B");
    let port = next_state(&arx).me.port;
    a.call(Cmd::OpenPairing).unwrap();
    let attempt_b = match b
        .call(Cmd::PairWith {
            endpoint: Endpoint::Ip(format!("127.0.0.1:{port}")),
        })
        .unwrap()
    {
        Reply::Attempt { attempt } => attempt,
        other => panic!("{other:?}"),
    };
    let (attempt_a, code_a) = wait_for(&arx, |e| match e {
        EngineEvent::PairingPrompt { attempt, code, .. } => Some((*attempt, code.clone())),
        _ => None,
    });
    let code_b = wait_for(&brx, |e| match e {
        EngineEvent::PairingPrompt { attempt, code, .. } if *attempt == attempt_b => {
            Some(code.clone())
        }
        _ => None,
    });
    assert_eq!(code_a, code_b, "kedua sisi menampilkan SAS yang sama");
    let allow = Perms {
        control: true,
        ..Perms::default()
    };
    a.call(Cmd::ConfirmPairing {
        attempt: attempt_a,
        accept: true,
        perms: allow,
        make_controller: false,
        request: None,
    })
    .unwrap();
    b.call(Cmd::ConfirmPairing {
        attempt: attempt_b,
        accept: true,
        perms: Perms::default(),
        make_controller: true,
        request: None,
    })
    .unwrap();
    for rx in [&arx, &brx] {
        let ok = wait_for(rx, |e| match e {
            EngineEvent::PairingResult { ok, .. } => Some(*ok),
            _ => None,
        });
        assert!(ok, "pairing harus sukses");
    }
    // Pemrakarsa menjadi pengendali dan tersambung sendiri; kedua sisi melihat sesi terbuka.
    let sb = wait_for(&brx, |e| match e {
        EngineEvent::State(s) if s.peers.first().is_some_and(|p| p.online) => Some(s.clone()),
        _ => None,
    });
    assert!(sb.me.controller);
    assert!(!sb.peers[0].pending_pair || sb.peers[0].online);
    let sa = wait_for(&arx, |e| match e {
        EngineEvent::State(s) if s.peers.first().is_some_and(|p| p.online) => Some(s.clone()),
        _ => None,
    });
    assert_eq!(
        sa.peers[0].my_perms, allow,
        "izin dialog berlaku di sesi pertama"
    );
    assert!(sb.peers[0].route.is_some());
    // Hub (B) menerbitkan roster berisi dirinya ke tujuan (A).
    let hub_id = sa.peers[0].id;
    if !sa.roster.iter().any(|r| r.id == hub_id) {
        wait_for(&arx, |e| match e {
            EngineEvent::State(s) if s.roster.iter().any(|r| r.id == hub_id) => Some(()),
            _ => None,
        });
    }
    // Lupakan di A: A kosong, sesi ditutup dan B melihat A luring (tidak dial ulang ditolak).
    let b_peer = sb.peers[0].id;
    assert_eq!(
        a.call(Cmd::Forget {
            peer: sa.peers[0].id
        }),
        Ok(Reply::Done)
    );
    wait_for(&arx, |e| match e {
        EngineEvent::State(s) if s.peers.is_empty() => Some(()),
        _ => None,
    });
    wait_for(&brx, |e| match e {
        EngineEvent::State(s) if s.peers.iter().all(|p| p.id != b_peer || !p.online) => Some(()),
        _ => None,
    });
    assert_eq!(
        a.call(Cmd::Forget {
            peer: sa.peers[0].id
        })
        .unwrap_err()
        .code,
        api::codes::UNKNOWN_PEER
    );
    assert_eq!(a.call(Cmd::Shutdown), Ok(Reply::Done));
    assert_eq!(b.call(Cmd::Shutdown), Ok(Reply::Done));
}

/// Pemulihan otomatis tata letak manual mempertahankan revisi (hanya
/// `updated_at_ms` yang maju); suntingan pengguna tetap menaikkannya.
#[test]
fn auto_heal_of_manual_layout_keeps_revision_but_advances_rank() {
    use crate::engine::api::Persisted;
    use crate::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
    use crate::testkit::misc::monitor;
    let lmon = |w, h| LayoutMonitor {
        id: "m0".into(),
        x: 0,
        y: 0,
        w,
        h,
    };
    // `updated_at_ms` di masa depan: cabang `old + 1` yang teruji, bukan jam.
    let t0 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    let manual = LayoutDoc {
        devices: vec![LayoutDevice {
            device: DeviceRef::SelfDevice,
            x: 0,
            y: 0,
            monitors: vec![lmon(1920, 1080)],
        }],
        sync: Some(LayoutSyncMeta {
            revision: 5,
            updated_at_ms: t0,
            origin: [9; 32],
            auto: false,
        }),
        ..LayoutDoc::empty()
    };
    let (store, saved) = MemoryStore::pair(Persisted {
        layout: Some(manual.clone()),
        ..Persisted::default()
    });
    let monitors = FixedMonitors::single();
    let mon = monitors.handle();
    let env = EngineEnv {
        net: NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..NetTuning::default()
        },
        ..EngineEnv::default()
    };
    let (h, rx) = start_with(
        EngineConfig::new(
            "Uji",
            0,
            "default",
            std::path::PathBuf::from("/tmp/terima"),
            std::path::PathBuf::new(),
        ),
        Identity::generate().unwrap(),
        Adapters {
            monitors: Box::new(monitors),
            ..fake_adapters()
        },
        Box::new(store),
        env,
    )
    .expect("start");
    let me = next_state(&rx).me.id;
    let mut rank = layout_sync::layout_rank(&manual, me);
    for (i, (w, hgt)) in [(1280, 800), (2560, 1440)].into_iter().enumerate() {
        mon.set(vec![monitor("m0", 0, 0, w, hgt, true)]);
        let doc = wait_for(&rx, |_| {
            saved
                .layout()
                .filter(|d| d.devices[0].monitors == vec![lmon(w, hgt)])
        });
        let sync = doc.sync.clone().expect("sync");
        assert_eq!(
            (sync.revision, sync.updated_at_ms, sync.auto),
            (5, t0 + 1 + i as u64, false)
        );
        let healed = layout_sync::layout_rank(&doc, me);
        assert!(healed > rank, "peringkat maju: LayoutSync tetap terkirim");
        rank = healed;
    }
    // Suntingan pengguna (revisi + 1) mengalahkan berapa pun pemulihan.
    match h.call(Cmd::ApplyLayout(manual.clone())).expect("apply") {
        Reply::Layout { doc, .. } => {
            assert_eq!(doc.sync.as_ref().map(|s| s.revision), Some(6));
            assert!(layout_sync::layout_rank(&doc, me) > rank);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.call(Cmd::Shutdown), Ok(Reply::Done));
}

/// `start` jalan dengan adaptor palsu dan perintah non-berbagi dibalas `Reply`
/// (bergantung pada `Net`/`Control` milik berkas lain).
#[test]
fn start_with_fakes_answers_commands_without_panicking() {
    let cfg = EngineConfig::new(
        "Uji",
        0,
        "default",
        std::path::PathBuf::from("/tmp/terima"),
        std::path::PathBuf::new(),
    );
    let env = EngineEnv {
        net: NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..NetTuning::default()
        },
        ..EngineEnv::default()
    };
    let (h, rx) = start_with(
        cfg,
        Identity::generate().unwrap(),
        fake_adapters(),
        Box::new(MemoryStore::default()),
        env,
    )
    .expect("start");
    let st = next_state(&rx);
    assert_ne!(st.me.port, 0, "port terikat tampil di State pertama");
    assert!(st.me.listening && !st.me.controller);
    assert_eq!(st.pairing.open_until, None);

    let unknown = [7u8; 32];
    assert_eq!(
        h.call(Cmd::Connect { peer: unknown }).unwrap_err().code,
        api::codes::UNKNOWN_PEER
    );
    assert_eq!(
        h.call(Cmd::SetPeerOptions {
            peer: unknown,
            auto_connect: false,
            swap_ctrl_cmd: true
        })
        .unwrap_err()
        .code,
        api::codes::UNKNOWN_PEER
    );
    assert_eq!(
        h.call(Cmd::PairWith {
            endpoint: Endpoint::Ip("bukan alamat".into())
        })
        .unwrap_err()
        .code,
        api::codes::INVALID_ARGUMENT
    );
    match h.call(Cmd::GetLayout).expect("layout") {
        Reply::Layout { detected, .. } => assert_eq!(detected.len(), 1),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        h.call(Cmd::PreviewLayout {
            req: 7,
            doc: LayoutDoc::empty()
        }),
        Ok(Reply::Done)
    );
    let mut saw_preview = false;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(2)) {
        if matches!(ev, EngineEvent::LayoutPreview { req: 7, .. }) {
            saw_preview = true;
            break;
        }
    }
    assert!(saw_preview);
    assert!(matches!(
        h.call(Cmd::Identify),
        Ok(Reply::Count { count: 1 })
    ));
    assert_eq!(h.call(Cmd::Shutdown), Ok(Reply::Done));
    // Aktor berhenti: kanal event ditutup.
    while rx.recv_timeout(Duration::from_secs(5)).is_ok() {}
    assert_eq!(
        h.call(Cmd::BrowseLan(true)).unwrap_err().code,
        api::codes::ENGINE_STOPPED
    );
}

#[test]
fn session_lease_timing_survives_route_class_asymmetry() {
    use crate::proto::{LEASE_FAST_DEFAULT, LEASE_SLOW_DEFAULT};

    let cfg = EngineConfig::new(
        "Uji",
        0,
        "default",
        std::path::PathBuf::from("/tmp/terima"),
        std::path::PathBuf::new(),
    );
    let lan_ip: SocketAddr = "192.168.1.94:24832".parse().unwrap();
    let ts_ip: SocketAddr = "100.126.20.119:24832".parse().unwrap();

    // LAN tetap memakai parameter cepat bawaan.
    assert_eq!(
        session_lease_timing(&cfg, Some(RouteKind::Lan), RouteClass::Fast, Some(lan_ip)),
        LEASE_FAST_DEFAULT
    );

    // Tailscale (baik Fast maupun Slow, maupun nama pendek yang beresolusi ke IP Tailscale)
    // memakai masa lease 1500 ms dengan heartbeat 200 ms agar kompatibel dua arah dengan
    // peer Fast (750 ms) maupun Slow (400 ms).
    let expected_ts = (
        LEASE_SLOW_DEFAULT.0,
        LEASE_FAST_DEFAULT.1,
        LEASE_SLOW_DEFAULT.2,
    );
    assert_eq!(
        session_lease_timing(
            &cfg,
            Some(RouteKind::Tailscale),
            RouteClass::Slow,
            Some(ts_ip)
        ),
        expected_ts
    );
    assert_eq!(
        session_lease_timing(
            &cfg,
            Some(RouteKind::Tailscale),
            RouteClass::Fast,
            Some(ts_ip)
        ),
        expected_ts
    );
    assert_eq!(
        session_lease_timing(&cfg, Some(RouteKind::Lan), RouteClass::Fast, Some(ts_ip)),
        expected_ts
    );
    assert_eq!(
        session_lease_timing(&cfg, Some(RouteKind::Ble), RouteClass::Slow, None),
        expected_ts
    );

    // Konfigurasi lease tak sah tetap diteruskan apa adanya agar tetap ditolak mesin lease.
    let mut bad = cfg.clone();
    bad.lease_slow = (
        Duration::from_millis(200),
        Duration::from_millis(200),
        Duration::from_millis(500),
    );
    assert_eq!(
        session_lease_timing(
            &bad,
            Some(RouteKind::Tailscale),
            RouteClass::Slow,
            Some(ts_ip)
        ),
        bad.lease_slow
    );
}

#[test]
fn desktop_settings_guard_capture_keys_and_default_profile_login() {
    use api::{DesktopBackend, DesktopSession::*};
    let (mut eng, _) = pairing_engine();
    let mut old = eng.core.settings.clone();
    old.autostart = true;
    for (session, key) in [(Windows, "Pause"), (X11, "F13"), (X11, "F24")] {
        old.chord.key = key.into();
        assert!(session.supports_return_chord(&old.chord));
    }
    for (session, key) in [(Macos, "F24"), (Macos, "CapsLock")] {
        eng.core.cfg.desktop = Some(DesktopBackend {
            session,
            wayland: false,
            ble: false,
        });
        old.chord.key = key.into();
        let safe = effective_settings(Some(old.clone()), &eng.core.cfg);
        assert_eq!(safe.chord, crate::ports::Chord::default());
        assert!(!safe.autostart);
        let mut invalid = safe.clone();
        invalid.chord = old.chord.clone();
        assert!(eng.apply_settings(invalid).is_err());
        assert!(eng
            .apply_settings(Settings {
                autostart: true,
                ..safe
            })
            .is_err());
    }
    assert!(Wayland.supports_return_chord(&old.chord));
    assert!(Windows.supports_return_chord(&old.chord));
    eng.core.cfg.profile.clear();
    assert!(effective_settings(Some(old), &eng.core.cfg).autostart);
}
