use super::*;
use tetituts::engine::api::{EdgeFailure, EdgeOutcome, Settings};
use tetituts::proto::RouteClass;

#[test]
fn utc_milliseconds_cover_epoch_and_century_boundaries() {
    for (ms, expected) in [
        (-1, "1969-12-31T23:59:59.999Z"),
        (0, "1970-01-01T00:00:00.000Z"),
        (951_868_799_999, "2000-02-29T23:59:59.999Z"),
        (978_307_199_999, "2000-12-31T23:59:59.999Z"),
        (1_797_686_658_088, "2026-12-19T13:24:18.088Z"),
        (4_107_542_400_000, "2100-03-01T00:00:00.000Z"),
        (i128::MIN, "0001-01-01T00:00:00.000Z"),
        (i128::MAX, "9999-12-31T23:59:59.999Z"),
    ] {
        assert_eq!(utc(ms), expected);
    }
}

#[test]
fn packaged_version_must_look_like_a_version() {
    assert_eq!(plain_version("0.1.33-local.9"), Some("0.1.33-local.9"));
    assert_eq!(plain_version("1.2.3+build.7"), Some("1.2.3+build.7"));
    for odd in [
        "",
        "v1.2.3",
        "1.2.3 Kitchen-Laptop",
        "1.2.3/home",
        "1.2.3\n",
        "1.2.3:8080",
        &"1".repeat(41),
    ] {
        assert_eq!(plain_version(odd), None, "{odd}");
    }
}

#[cfg(unix)]
#[test]
fn log_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("logs");
    for marker in ["a", "b"] {
        append(&dir, &marker.repeat(LIMIT as usize)).unwrap();
    }
    for name in [CURRENT, PREVIOUS] {
        let mode = fs::metadata(dir.join(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

#[test]
fn rotation_keeps_only_two_complete_files() {
    let tmp = tempfile::tempdir().unwrap();
    for marker in ["a", "b", "c"] {
        append(tmp.path(), &marker.repeat(LIMIT as usize)).unwrap();
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    for (name, marker) in [(CURRENT, "c"), (PREVIOUS, "b")] {
        assert_eq!(
            fs::read_to_string(tmp.path().join(name)).unwrap(),
            marker.repeat(LIMIT as usize)
        );
    }
    assert!(append(tmp.path(), &"x".repeat(LIMIT as usize + 1)).is_err());
}

const PRIVATE:&str="Kitchen-Laptop aabbccddeeff 192.0.2.51 lab.invalid /home/alex/notes.txt clipboard-secret KeyQ key=81 x=4242 y=8989 pairing=572919";
#[test]
fn log_excludes_private_payloads() {
    let tmp = tempfile::tempdir().unwrap();
    let log = Log::start(tmp.path().to_owned());
    log.sender.configure(&Settings::default());
    let mut state = crate::testkit::fixture_state();
    state.me.name = PRIVATE.into();
    state.peers[0].id = [171; 32];
    state.peers[1].id = [205; 32];
    log.observe(&EngineEvent::State(state));
    for code in ["edge_failed", PRIVATE] {
        log.observe(&EngineEvent::Notice {
            code,
            message: PRIVATE.into(),
        });
    }
    for peer in [[171; 32], [205; 32], [171; 32]] {
        log.sender.record(Event::Session {
            peer,
            up: true,
            class: RouteClass::Slow,
        });
    }
    log.sender.record(Event::Connection {
        peer: [171; 32],
        event: tetituts::engine::diagnostics::ConnectionEvent::DialFailed(io::ErrorKind::TimedOut),
    });
    log.sender.record(Event::Edge {
        outcome: EdgeOutcome::Blocked,
        blocked: Some(EdgeFailure::Held),
    });
    let path = tmp.path().join(CURRENT);
    let mut output = String::new();
    for _ in 0..200 {
        output = fs::read_to_string(&path).unwrap_or_default();
        if output.contains("Blocked Held") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for word in PRIVATE.split_whitespace() {
        assert!(!output.contains(word), "{word}");
    }
    assert!(!output.contains("abababab") && !output.contains("171, 171"));
    assert!(output.contains("notice edge_failed") && output.contains("notice unknown"));
    assert!(output.contains("connection peer#1 DialFailed(TimedOut)"));
    assert_eq!(output.matches("peer#1 up Slow").count(), 2);
    assert!(output.contains("peer#2 up Slow") && output.contains("Blocked Held"));
}

#[test]
fn opt_out_and_full_channel_never_wait_for_the_writer() {
    let (sender, events, dropped) = Diagnostics::channel();
    let mut settings: Settings = serde_json::from_str("{}").unwrap();
    assert!(settings.diagnostics);
    settings.diagnostics = false;
    sender.configure(&settings);
    sender.record(Event::Shortcut);
    assert!(events.try_recv().is_err());
    settings.diagnostics = true;
    sender.configure(&settings);
    for _ in 0..520 {
        sender.record(Event::Tap(TapEvent::Enabled));
    }
    assert_eq!(dropped.load(Ordering::Relaxed), 10);
    let tmp = tempfile::tempdir().unwrap();
    drop(sender);
    write_events(
        tmp.path(),
        events.into_iter().take(1),
        &dropped,
        &Mutex::default(),
    );
    let text = fs::read_to_string(tmp.path().join(CURRENT)).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("dropped 10\n"));
}

#[test]
fn report_excludes_private_payloads() {
    use tetituts::engine::api::*;
    let log = Log::default();
    let mut s = crate::testkit::fixture_state();
    s.me.name = PRIVATE.into();
    s.me.addresses = vec![PRIVATE.into()];
    s.settings.chord.key = PRIVATE.into();
    s.settings.receive_dir = PRIVATE.into();
    for peer in &mut s.peers {
        if let Some(route) = peer.route.as_mut() {
            route.rtt_ms = Some(130);
        }
        peer.name = PRIVATE.into();
        peer.addresses = vec![PRIVATE.into()];
        peer.last_error = Some(PRIVATE.into());
    }
    log.observe(&EngineEvent::State(s.clone()));
    log.observe(&EngineEvent::Notice {
        code: "edge_failed",
        message: PRIVATE.into(),
    });
    log.observe(&EngineEvent::PairingPrompt {
        attempt: 1,
        name: PRIVATE.into(),
        code: PRIVATE.into(),
        fingerprint: PRIVATE.into(),
        initiator: true,
        supports_requests: false,
    });
    let a = EdgeAttempt {
        offset_ms: 1,
        origin: EdgeOrigin::Physical,
        mode: None,
        holder: HolderRole::None,
        state: EdgeState::Local,
        armed: true,
        segment_matched: true,
        outward: true,
        tracked_held: 0,
        physical_held: PhysicalHeld::Clear,
        held_summary: None,
        generation: None,
        outcome: EdgeOutcome::Failed {
            reason: EdgeFailure::Timeout,
        },
        elapsed_ms: 500,
    };
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(CURRENT), PRIVATE).unwrap();
    write_events(
        tmp.path(),
        [(UNIX_EPOCH, Event::BringHere)],
        &Default::default(),
        &log.history,
    );
    let text = report::render(&s, Some([10, 1, 2]), &[a], &log.history.lock().unwrap());
    for word in PRIVATE.split_whitespace() {
        assert!(!text.contains(word), "{word}");
    }
    for peer in &s.peers {
        assert!(!text.contains(&format!("{:?}", peer.id)));
    }
    for field in [
        "10.1.2",
        "permissions",
        "peer#1",
        "directed_edges=",
        "rtt_ms<=130",
        "Timeout",
        "edge_failed",
        "bring_here",
        "1970-01-01T00:00:00.000Z bring_here",
    ] {
        assert!(text.contains(field), "{field}");
    }
}

#[test]
fn held_log_and_report_include_only_counts_and_probe_classes() {
    use tetituts::engine::api::*;
    use tetituts::ports::HeldSummary;
    let summary = HeldSummary {
        non_modifiers: 2,
        stale: 1,
        modifiers: 1,
        button: false,
    };
    let state = crate::testkit::fixture_state();
    let tmp = tempfile::tempdir().unwrap();
    let history = Mutex::default();
    let events = [
        Event::HeldBlocked {
            tracked: 1,
            physical: PhysicalHeld::Held,
            summary: Some(summary),
        },
        Event::Tap(TapEvent::SuppressBlocked {
            local: 1,
            remote: 0,
            summary,
        }),
        Event::Tap(TapEvent::StaleAdded(1)),
        Event::Tap(TapEvent::StaleReleased(1)),
        Event::HeldBlocked {
            tracked: 0,
            physical: PhysicalHeld::Error,
            summary: None,
        },
    ];
    write_events(
        tmp.path(),
        events.map(|e| (UNIX_EPOCH, e)),
        &Default::default(),
        &history,
    );
    let body = fs::read_to_string(tmp.path().join(CURRENT)).unwrap();
    let report = report::render(&state, None, &[], &history.lock().unwrap());
    for text in [&body, &report] {
        for field in [
            "edge Blocked Held tracked=1 physical=Held",
            "tracked=0 physical=Error summary=None",
            "suppress_blocked local=1 remote=0",
            "non_modifiers: 2, stale: 1, modifiers: 1, button: false",
            "stale_added count=1",
            "stale_released count=1",
        ] {
            assert!(text.contains(field), "{field}");
        }
        for word in PRIVATE.split_whitespace() {
            assert!(!text.contains(word), "{word}");
        }
    }
}

#[test]
fn version_excludes_banner_and_host_suffix() {
    assert_eq!(
        report::numeric_version("Windows [Version 10.0.26000.12]"),
        Some([10, 0, 26000])
    );
    assert_eq!(report::numeric_version("6.8.0-user-host"), Some([6, 8, 0]));
    assert_eq!(report::numeric_version("14.4"), Some([14, 4, 0]));
    assert_eq!(report::numeric_version("private"), None);
}
