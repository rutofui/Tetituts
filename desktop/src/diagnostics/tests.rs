use super::*;
use tetituts::engine::api::{EdgeFailure, EdgeOutcome, Settings};
use tetituts::proto::RouteClass;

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
        sender.record(Event::TapEnabled);
    }
    assert_eq!(dropped.load(Ordering::Relaxed), 10);
    let tmp = tempfile::tempdir().unwrap();
    drop(sender);
    write_events(tmp.path(), events.into_iter().take(1), &dropped);
    let text = fs::read_to_string(tmp.path().join(CURRENT)).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("dropped 10\n"));
}
