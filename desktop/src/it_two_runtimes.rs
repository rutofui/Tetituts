//! Tes integrasi WS-40: dua runtime desktop (profil `a` dan `b`) dalam satu proses,
//! adaptor testkit, jaringan hanya loopback 127.0.0.1, keyring DIGANTI identitas dalam
//! memori (keyring nyata tidak disentuh), runtime tiruan Tauri. Perintah dipanggil lewat
//! IPC tiruan (`get_ipc_response`), event dibaca dari `emit` perekam.
//!
//! Alur: `pairing_open` di b -> `pair_with` di a -> prompt di kedua sisi ->
//! `pairing_confirm` di a -> `pairing_review` dan persetujuan di b -> saling `online`; lalu kedua runtime
//! dihentikan dan dimulai ulang dari direktori yang sama -> peer bertahan.

use crate::app_rt::{Emit, Rt, EV_PAIRING};
use crate::profile::{Profile, ProfileDirs};
use crate::runtime::{self, Parts};
use crate::store::{self, FileStore};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{App, Manager, WebviewWindow};
use tetituts::engine::api::{AppState, EngineCommand, Reply, Store};
use tetituts::engine::net::{BackoffCfg, BindMode, NetTuning};
use tetituts::engine::EngineEnv;
use tetituts::identity::Identity;
use tetituts::ports::Adapters;
use tetituts::proto::{Caps, Perms};
use tetituts::testkit::{
    FixedMonitors, GrantedPermissions, ManualSession, MemoryClipboard, NoPower, RecordingSink,
    ScriptedSource,
};

type Events = Arc<Mutex<Vec<(String, Value)>>>;

struct Node {
    app: App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
    events: Events,
}

fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(v) = check() {
            return v;
        }
        assert!(Instant::now() < deadline, "tenggat habis menunggu: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn testkit_adapters() -> Adapters {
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

impl Node {
    /// Satu runtime dari direktori `root` (bagian dari direktori sementara tes).
    fn start(name: &str, root: &Path, identity: Identity) -> Node {
        let profile = Profile {
            name: Some(name.into()),
            port: 0,
        };
        let dirs = ProfileDirs {
            config: root.join("config"),
            receive: root.join("receive"),
            cache: root.join("cache"),
        };
        std::fs::create_dir_all(&dirs.cache).unwrap();
        let receive = store::prepare_receive(&dirs.receive).unwrap();
        let dirs = ProfileDirs { receive, ..dirs };
        let events: Events = Default::default();
        let sink = events.clone();
        let emit: Emit = Arc::new(move |event, payload| {
            sink.lock().unwrap().push((event.to_string(), payload));
        });
        let env = EngineEnv {
            net: NetTuning {
                bind: BindMode::Loopback,
                advertise: false,
                backoff: BackoffCfg {
                    min: Duration::from_millis(100),
                    max: Duration::from_millis(400),
                },
                tailscale_auto: None,
                ..NetTuning::default()
            },
            ..EngineEnv::default()
        };
        let (rt, bridge) = runtime::build(Parts {
            cfg: runtime::engine_config(&profile, "host", &dirs),
            identity,
            adapters: testkit_adapters(),
            store: Box::new(FileStore::new(&dirs.config).unwrap()),
            env,
            emit,
            profile_dir: dirs.config.clone(),
            on_state: Vec::new(),
        })
        .expect("engine start");
        let app = crate::register_for_test(mock_builder())
            .manage(rt)
            .build(mock_context(noop_assets()))
            .expect("aplikasi tiruan");
        bridge.spawn().expect("thread jembatan");
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("jendela tiruan");
        Node {
            app,
            window,
            events,
        }
    }

    fn rt(&self) -> tauri::State<'_, Rt> {
        self.app.state::<Rt>()
    }

    /// Panggil perintah lewat IPC tiruan.
    fn invoke(&self, cmd: &str, args: Value) -> Result<Value, Value> {
        get_ipc_response::<WebviewWindow<MockRuntime>>(
            &self.window,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: self.window.url().unwrap(),
                body: tauri::ipc::InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    fn state(&self) -> AppState {
        wait_for("state pertama", || self.rt().state())
    }

    fn port(&self) -> u16 {
        self.state().me.port
    }

    fn id(&self) -> String {
        hex(&self.state().me.id)
    }

    fn pairing_event(&self, kind: &str) -> Value {
        // A terminal result cannot produce another prompt. Report it promptly
        // without dumping the recorded events, device identifiers or codes.
        let event = wait_for(kind, || {
            self.events
                .lock()
                .unwrap()
                .iter()
                .find(|(name, v)| {
                    name == EV_PAIRING && (v["type"] == kind || v["type"] == "pairing_result")
                })
                .map(|(_, v)| v.clone())
        });
        if event["type"] == "pairing_result" && event["ok"] != true {
            let cause = match event["why"].as_str() {
                Some("connection_timeout") => "connection timeout before the code",
                Some("target_window_closed") => "pairing window closed",
                Some("expired") => "code expired",
                Some("rejected") => "declined",
                Some("access_changed") => "access changed",
                Some("gagal_simpan") => "could not save",
                _ => "session ended",
            };
            panic!("Pairing stopped while waiting for {kind} ({cause})");
        }
        assert!(event["type"] == kind, "Pairing completed without {kind}");
        event
    }

    fn stop(self) {
        runtime::shutdown(&self.rt());
    }
}

fn hex(id: &[u8; 32]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

/// True bila `node` melihat peer `other` di `AppState` (`online` bila diminta).
fn sees(node: &Node, other: &str, online: bool) -> bool {
    node.rt().state().is_some_and(|s| {
        s.peers
            .iter()
            .any(|p| hex(&p.id) == other && (p.online || !online))
    })
}

#[test]
fn two_runtimes_pair_connect_and_survive_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let (root_a, root_b) = (tmp.path().join("a"), tmp.path().join("b"));
    let (ident_a, ident_b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let (rec_a, rec_b) = (ident_a.credential_record(), ident_b.credential_record());
    let a = Node::start("a", &root_a, ident_a);
    let b = Node::start("b", &root_b, ident_b);
    let (id_a, id_b) = (a.id(), b.id());
    assert_ne!(id_a, id_b);

    // b membuka jendela pairing; a memulai pairing ke 127.0.0.1:<port b>.
    b.invoke("pairing_open", json!({})).expect("pairing_open");
    let endpoint = json!({ "type": "ip", "value": format!("127.0.0.1:{}", b.port()) });
    let started = a
        .invoke("pair_with", json!({ "endpoint": endpoint }))
        .expect("pair_with");
    assert!(started["attempt"].as_u64().is_some(), "{started}");

    // Pengguna a mengajukan tiga fitur. Hanya b yang meninjau usulan.
    let prompt_a = a.pairing_event("pairing_prompt");
    let prompt_b = b.pairing_event("pairing_prompt");
    assert_eq!(prompt_a["attempt"], started["attempt"]);
    assert_eq!(prompt_a["supports_requests"], true);
    assert_eq!(prompt_b["supports_requests"], true);
    assert_eq!(prompt_a["code"].as_str().unwrap().len(), 6);
    assert!(prompt_a["code"] == prompt_b["code"]);
    wait_for("kedua komputer menunggu keputusan", || {
        (a.state().pairing.awaiting_decision && b.state().pairing.awaiting_decision).then_some(())
    });
    let waiting = json!(b.state().pairing);
    assert_eq!(waiting["awaiting_decision"], true);
    assert_eq!(waiting["incoming_attempt"], prompt_b["attempt"]);
    assert!(waiting.get("incoming_review").is_none());
    assert!(waiting.get("preferred_attempt").is_none());
    assert!(json!(a.state().pairing).get("incoming_attempt").is_none());
    for key in ["code", "fingerprint", "request"] {
        assert!(waiting.get(key).is_none());
    }
    // Simulate a webview joining after both comparison events were sent.
    for (node, prompt) in [(&a, &prompt_a), (&b, &prompt_b)] {
        node.events
            .lock()
            .unwrap()
            .retain(|(event, _)| event != EV_PAIRING);
        assert!(node.invoke("pairing_refresh", json!({})).unwrap().is_null());
        assert!(node.pairing_event("pairing_prompt") == *prompt);
        assert!(json!(node.state().pairing).get("code").is_none());
    }
    let request = json!({
        "control": true, "clipboard": true, "files": true, "shared_pointer": false,
        "clipboard_return": false, "files_return": true
    });
    let grants_a = Perms {
        clip_read: true,
        files_send: true,
        files_receive: true,
        ..Perms::default()
    };
    // A request must match what this computer allows, in both directions.
    let mut unmatched = request.clone();
    unmatched["clipboard_return"] = json!(true);
    a.invoke(
        "pairing_confirm",
        json!({ "attempt": prompt_a["attempt"], "accept": true, "perms": grants_a,
            "make_controller": true, "request": unmatched }),
    )
    .expect_err("a return direction without the matching access");
    a.invoke(
        "pairing_confirm",
        json!({ "attempt": prompt_a["attempt"], "accept": true, "perms": grants_a,
            "make_controller": true, "request": request }),
    )
    .expect("confirm a");
    let review = b.pairing_event("pairing_review");
    assert_eq!(review["attempt"], prompt_b["attempt"]);
    assert_eq!(review["request"], request);
    b.events
        .lock()
        .unwrap()
        .retain(|(event, _)| event != EV_PAIRING);
    assert!(b.invoke("pairing_refresh", json!({})).unwrap().is_null());
    assert!(b.pairing_event("pairing_prompt") == prompt_b);
    assert!(b.pairing_event("pairing_review") == review);
    // PairingReview is delivered immediately. The receiver's rate-limited
    // snapshot can still describe the comparison before the request arrived.
    let reviewing = wait_for("penerima meninjau permintaan akses", || {
        let receiver = b.state().pairing;
        (!a.state().pairing.awaiting_decision
            && receiver.awaiting_decision
            && receiver.incoming_review.is_some())
        .then(|| json!(receiver))
    });
    assert_eq!(reviewing["incoming_attempt"], prompt_b["attempt"]);
    assert_eq!(reviewing["incoming_review"]["attempt"], prompt_b["attempt"]);
    assert!(reviewing.get("request").is_none());
    assert!(a.state().peers.is_empty() && b.state().peers.is_empty());

    // Keputusan lokal b mengecualikan clipboard. `request` tetap opsional di IPC.
    let grants_b = Perms {
        control: true,
        files_receive: true,
        ..Perms::default()
    };
    b.invoke(
        "pairing_confirm",
        json!({ "attempt": prompt_b["attempt"], "accept": true, "perms": grants_b,
            "make_controller": false }),
    )
    .expect("confirm b");

    for (node, prompt) in [(&a, &prompt_a), (&b, &prompt_b)] {
        let result = node.pairing_event("pairing_result");
        assert_eq!(result["attempt"], prompt["attempt"]);
    }
    wait_for("a dan b saling online", || {
        (sees(&a, &id_b, true) && sees(&b, &id_a, true)).then_some(())
    });
    assert_eq!(a.state().peers[0].my_perms, grants_a);
    assert_eq!(b.state().peers[0].my_perms, grants_b);
    assert!(!b.state().pairing.awaiting_decision);
    assert!(json!(b.state().pairing).get("awaiting_decision").is_none());
    assert!(json!(b.state().pairing).get("incoming_attempt").is_none());
    assert!(!a
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(name, payload)| name == EV_PAIRING && payload["type"] == "pairing_review"));
    // Tes penjaga: caps berbagi yang diiklankan engine
    // lewat Hello harus sama dengan penanda desktop `Rt::sharing`. Gagal bila engine memasang
    // kait berbaginya sendiri (T1) tanpa titik pasang WS-31 di `runtime::start`, atau bila
    // desktop salah menurunkan penandanya.
    for (node, peer, other) in [(&a, &id_b, &b), (&b, &id_a, &a)] {
        let caps = wait_for("caps peer dari Hello", || {
            node.rt()
                .state()?
                .peers
                .into_iter()
                .find(|p| hex(&p.id) == *peer)
                .map(|p| p.caps)
                .filter(|c| !c.is_empty())
        });
        let sharing = other.rt().sharing;
        assert!(
            sharing,
            "runtime produksi menyalakan berbagi (T1 + titik pasang WS-31)"
        );
        assert_eq!(caps.contains(Caps::FILE_SEND), sharing, "{caps:?}");
        assert_eq!(caps.contains(Caps::FILE_RECEIVE), sharing, "{caps:?}");
    }
    // IPC `app_state` memberi snapshot yang sama dengan jembatan.
    let via_ipc = a.invoke("app_state", json!({})).expect("app_state");
    assert_eq!(via_ipc["me"]["id"], id_a);

    // Hentikan, lalu mulai ulang dari direktori yang sama: peer bertahan.
    a.stop();
    b.stop();
    assert!(root_a.join("config").join(store::PEERS).exists());
    let a = Node::start(
        "a",
        &root_a,
        Identity::from_credential_record(&rec_a).unwrap(),
    );
    let b = Node::start(
        "b",
        &root_b,
        Identity::from_credential_record(&rec_b).unwrap(),
    );
    assert_eq!(a.id(), id_a, "identitas sama setelah restart");
    wait_for("peer bertahan di a", || {
        sees(&a, &id_b, false).then_some(())
    });
    wait_for("peer bertahan di b", || {
        sees(&b, &id_a, false).then_some(())
    });
    assert_eq!(b.state().peers[0].my_perms, grants_b);
    a.stop();
    b.stop();
}

/// `runtime::saved_receive_dir` menyalin aturan privat
/// `effective_settings` engine. Tripwire: folder yang dipakai engine (dari settings.json
/// tersimpan) == aturan desktop, untuk folder terisi dan string kosong.
fn open_both_directions(a: &Node, b: &Node) {
    for node in [a, b] {
        node.invoke("pairing_open", json!({})).unwrap();
    }
    for (sender, receiver) in [(a, b), (b, a)] {
        let endpoint = json!({ "type": "ip", "value": format!("127.0.0.1:{}", receiver.port()) });
        sender
            .invoke("pair_with", json!({ "endpoint": endpoint }))
            .unwrap();
    }
    for node in [a, b] {
        wait_for("both pairing prompts", || {
            let events = node.events.lock().unwrap();
            (events
                .iter()
                .filter(|(name, v)| name == EV_PAIRING && v["type"] == "pairing_prompt")
                .count()
                == 2)
                .then_some(())
        });
        wait_for("both decisions in state", || {
            let view = node.state().pairing;
            (view.incoming_attempt.is_some() && view.outgoing_review.is_some()).then_some(())
        });
    }
}

fn recover_selected(node: &Node) -> Value {
    let state = json!(node.state().pairing);
    let selected = state["preferred_attempt"].as_u64().unwrap();
    for key in ["code", "name", "fingerprint", "request"] {
        assert!(state.get(key).is_none());
    }
    {
        let mut events = node.events.lock().unwrap();
        assert!(!events
            .iter()
            .any(|(name, v)| name == EV_PAIRING && v["type"] == "pairing_result"));
        events.retain(|(name, _)| name != EV_PAIRING);
    }
    assert!(node.invoke("pairing_refresh", json!({})).unwrap().is_null());
    let prompt = node.pairing_event("pairing_prompt");
    assert_eq!(prompt["attempt"], selected);
    assert!(node.state().peers.is_empty());
    prompt
}

#[test]
fn crossed_pairing_recovers_one_shared_code_and_saves_only_explicit_choices() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Node::start("a", &tmp.path().join("a"), Identity::generate().unwrap());
    let b = Node::start("b", &tmp.path().join("b"), Identity::generate().unwrap());
    open_both_directions(&a, &b);
    let (first, second) = if a.id() < b.id() { (&a, &b) } else { (&b, &a) };
    let send = recover_selected(first);
    let receive = recover_selected(second);
    assert_eq!(send["initiator"], true);
    assert_eq!(receive["initiator"], false);
    assert!(send["code"].as_str().is_some_and(|s| s.len() == 6));
    assert!(send["code"] == receive["code"]);
    let grants = Perms {
        files_send: true,
        ..Perms::default()
    };
    first
        .invoke(
            "pairing_confirm",
            json!({ "attempt": send["attempt"], "accept": true, "perms": grants,
          "make_controller": false,
          "request": { "control": false, "clipboard": false, "files": true, "shared_pointer": false,
            "clipboard_return": false, "files_return": false } }),
        )
        .unwrap();
    // Accepting one comparison retires the duplicate link for that peer.
    // Its result must not be mistaken for the selected link's decision.
    wait_for("access request on the selected link", || {
        second
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|(name, v)| {
                name == EV_PAIRING
                    && v["type"] == "pairing_review"
                    && v["attempt"] == receive["attempt"]
                    && v["request"]["files"] == true
            })
            .then_some(())
    });
    assert!(first.state().peers.is_empty() && second.state().peers.is_empty());
    second.invoke(
        "pairing_confirm",
        json!({ "attempt": receive["attempt"], "accept": true, "perms": Perms::default(), "make_controller": false }),
    ).unwrap();
    wait_for("paired over one connection", || {
        (sees(first, &second.id(), true) && sees(second, &first.id(), true)).then_some(())
    });
    for (node, prompt, perms) in [(first, send, grants), (second, receive, Perms::default())] {
        wait_for("both links ended", || {
            let events = node.events.lock().unwrap();
            (events
                .iter()
                .filter(|(name, v)| name == EV_PAIRING && v["type"] == "pairing_result")
                .count()
                == 2)
                .then_some(())
        });
        let state = node.state();
        assert_eq!(state.peers.len(), 1);
        assert_eq!(state.peers[0].my_perms, perms);
        assert!(!state.pairing.awaiting_decision);
        assert!(state.pairing.preferred_attempt.is_none());
        let events = node.events.lock().unwrap();
        let results: Vec<_> = events
            .iter()
            .filter(|(name, v)| name == EV_PAIRING && v["type"] == "pairing_result")
            .collect();
        assert_eq!(results.len(), 2);
        assert!(results
            .iter()
            .any(|(_, v)| v["attempt"] == prompt["attempt"] && v["ok"] == true));
        assert!(results
            .iter()
            .any(|(_, v)| v["attempt"] != prompt["attempt"] && v["ok"] == false));
    }
    a.stop();
    b.stop();
}

#[test]
fn different_pairing_peers_still_use_the_newest_code_and_can_decline_separately() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Node::start("a", &tmp.path().join("a"), Identity::generate().unwrap());
    let b = Node::start("b", &tmp.path().join("b"), Identity::generate().unwrap());
    let c = Node::start("c", &tmp.path().join("c"), Identity::generate().unwrap());
    for (sender, receiver) in [(&a, &b), (&b, &c)] {
        receiver.invoke("pairing_open", json!({})).unwrap();
        let endpoint = json!({ "type": "ip", "value": format!("127.0.0.1:{}", receiver.port()) });
        sender
            .invoke("pair_with", json!({ "endpoint": endpoint }))
            .unwrap();
        receiver.pairing_event("pairing_prompt");
    }
    wait_for("two different peers", || {
        let view = b.state().pairing;
        (view.incoming_attempt == Some(1) && view.outgoing_review.is_some_and(|x| x.attempt == 2))
            .then_some(())
    });
    for (id, other) in [(2, &c), (1, &a)] {
        assert!(json!(b.state().pairing).get("preferred_attempt").is_none());
        b.events
            .lock()
            .unwrap()
            .retain(|(name, _)| name != EV_PAIRING);
        b.invoke("pairing_refresh", json!({})).unwrap();
        let prompt = b.pairing_event("pairing_prompt");
        assert_eq!(prompt["attempt"], id);
        assert!(prompt["fingerprint"] == other.id());
        b.invoke(
            "pairing_confirm",
            json!({ "attempt": id, "accept": false,
             "perms": Perms::default(), "make_controller": false }),
        )
        .unwrap();
        wait_for("only selected link ended", || {
            b.events
                .lock()
                .unwrap()
                .iter()
                .any(|(name, v)| {
                    name == EV_PAIRING
                        && v["type"] == "pairing_result"
                        && v["attempt"] == id
                        && v["ok"] == false
                })
                .then_some(())
        });
    }
    for node in [a, b, c] {
        wait_for("no remaining comparison", || {
            (!node.state().pairing.awaiting_decision).then_some(())
        });
        assert!(node.state().peers.is_empty());
        node.stop();
    }
}

#[test]
fn saved_receive_dir_matches_the_engine_rule() {
    for chosen in ["pilihan", ""] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = if chosen.is_empty() {
            std::path::PathBuf::new()
        } else {
            tmp.path().join(chosen)
        };
        let saved = tetituts::engine::api::Settings::secure_defaults("a", 0, dir);
        FileStore::new(tmp.path().join("config"))
            .unwrap()
            .save_settings(&saved)
            .unwrap();
        let node = Node::start("a", tmp.path(), Identity::generate().unwrap());
        let cfg_receive = store::prepare_receive(&tmp.path().join("receive")).unwrap();
        let want = runtime::saved_receive_dir(Some(saved)).unwrap_or(cfg_receive);
        assert_eq!(node.state().settings.receive_dir, want, "{chosen:?}");
        node.stop();
    }
}

#[test]
fn diagnostics_follow_the_profile_and_saved_switch_with_mock_adapters() {
    let tmp = tempfile::tempdir().unwrap();
    let node = Node::start("local-check", tmp.path(), Identity::generate().unwrap());
    let initial = node.state();
    let path = node.rt().profile_dir.join("logs/current.log");
    let toggle = |after: bool| {
        node.invoke(
            "settings_set",
            json!({"patch":{"diagnostics":{"before":!after,"after":after}}}),
        )
        .unwrap();
    };
    node.invoke("set_controller", json!({"on":true})).unwrap();
    let first = wait_for("capture start log", || {
        std::fs::read_to_string(&path)
            .ok()
            .filter(|s| s.contains("capture Started"))
    });
    for code in ["start ", "roles controller=true", "permissions "] {
        assert!(first.contains(code));
    }
    assert!(!first.contains(&initial.me.name));
    assert!(!first.contains(&node.id()));
    toggle(false);
    assert!(
        !FileStore::new(tmp.path().join("config"))
            .unwrap()
            .load()
            .unwrap()
            .settings
            .unwrap()
            .diagnostics
    );
    node.invoke("take_over", json!({})).unwrap();
    node.invoke("copy_diagnostics", json!({})).unwrap();
    toggle(true);
    node.invoke("set_controller", json!({"on":false})).unwrap();
    let last = wait_for("capture stop log", || {
        std::fs::read_to_string(&path)
            .ok()
            .filter(|s| s.contains("capture Off"))
    });
    assert!(!last.contains("take_over"));
    assert_eq!(last.matches("start ").count(), 2);
    node.stop();
}

#[test]
fn settings_and_layout_commits_via_ipc_reach_profile_files() {
    let tmp = tempfile::tempdir().unwrap();
    let node = Node::start("editor", tmp.path(), Identity::generate().unwrap());
    let initial = node.state();
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut settings = initial.settings;
    settings.port = busy.local_addr().unwrap().port();
    settings.name = "New device name".into();
    settings.auto_accept_files = false;
    settings.clipboard_paused = true;
    let saved = node
        .invoke("settings_set", json!({ "settings": settings }))
        .unwrap();
    assert_eq!(saved["settings_rev"], initial.settings_rev + 1);
    let store = FileStore::new(tmp.path().join("config")).unwrap();
    assert_eq!(store.load().unwrap().settings, Some(settings.clone()));
    let notice = wait_for("busy port notice", || {
        node.events
            .lock()
            .unwrap()
            .iter()
            .find(|(ev, payload)| {
                ev == crate::app_rt::EV_NOTICE && payload["code"] == "listen_gagal"
            })
            .map(|(_, payload)| payload.clone())
    });
    assert!(notice["message"].as_str().unwrap().contains("retry"));
    assert_eq!(node.port(), initial.me.port);
    drop(busy);
    node.invoke("set_listening", json!({ "on": true })).unwrap();
    wait_for("saved port bound", || {
        node.rt().state().filter(|s| s.me.port == settings.port)
    });
    assert_eq!(
        node.state().settings_rev,
        saved["settings_rev"].as_u64().unwrap()
    );

    let patch = json!({"name": {"before": settings.name, "after": "Patched name"}});
    let reply = node
        .invoke("settings_set", json!({ "patch": patch }))
        .unwrap();
    settings.name = "Patched name".into();
    assert_eq!(reply["settings"], json!(settings));
    assert_eq!(reply["settings_rev"], initial.settings_rev + 2);
    assert_eq!(node.state().settings, settings);
    assert!(node.state().clipboard.paused);
    let conflict = node
        .invoke(
            "settings_set",
            json!({
                "patch": {"name":{"before":"New device name","after":"Stale name"}}
            }),
        )
        .unwrap_err();
    assert_eq!(conflict["code"], "settings_conflict");
    assert_eq!(store.load().unwrap().settings, Some(settings));

    let layout = node.invoke("layout_get", json!({})).unwrap();
    let base = &layout["doc"];
    let stale_detection = node
        .invoke(
            "layout_apply",
            json!({ "base": base, "base_detected": [], "doc": base }),
        )
        .unwrap_err();
    assert_eq!(stale_detection["code"], "layout_conflict");
    let first = node
        .invoke(
            "layout_apply",
            json!({ "base": base, "base_detected": layout["detected"], "doc": base }),
        )
        .unwrap();
    let conflict = node
        .invoke("layout_apply", json!({ "base": base, "doc": base }))
        .unwrap_err();
    assert_eq!(conflict["code"], "layout_conflict");
    assert_eq!(json!(store.load().unwrap().layout), first["doc"]);
    assert_eq!(
        node.invoke("layout_get", json!({})).unwrap()["doc"],
        first["doc"]
    );
    node.stop();
}

/// Bagian runtime/store tanpa bergantung pada badan `cmd_*`: `Rt::call` langsung.
#[test]
fn rt_call_reaches_the_engine_and_state_is_published() {
    let tmp = tempfile::tempdir().unwrap();
    let node = Node::start("a", tmp.path(), Identity::generate().unwrap());
    let state = node.state();
    assert_eq!(state.me.port, node.port());
    assert!(state.peers.is_empty());
    assert!(matches!(
        node.rt().call(EngineCommand::OpenPairing),
        Ok(Reply::Done)
    ));
    // Izin OS lewat adaptor bersama (testkit: semua diberikan).
    let perms = tetituts::ports::OsPermissions::status(&node.rt().perms);
    assert_eq!(
        perms,
        tetituts::ports::OsPermissions::status(&GrantedPermissions::new())
    );
    node.stop();
}
