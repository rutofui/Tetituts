//! Snapshot IPC: men-serialisasi contoh `AppState`, tiap `EngineEvent`,
//! `Settings`, dan beberapa `Reply` ke `fixtures/ipc/*.json`. Tes gagal bila
//! berkas berbeda dari hasil serialisasi; `TETITUTS_UPDATE_SNAPSHOTS=1`
//! menulis ulang. Tidak ada fixture status yang ditulis tangan.
#![cfg(feature = "net")]

use serde_json::Value;
use std::path::PathBuf;
use tetituts::engine::api::*;
use tetituts::layout_doc::{LayoutDevice, LayoutMonitor, UnplacedMonitor};
use tetituts::ports::{PermState, PermStatus};
use tetituts::proto::{Caps, DeviceId, EntryOutcome, MonitorInfo, OfferId, Perms};

const ME: DeviceId = [0x11; 32];
const MAC: DeviceId = [0x22; 32];
const WIN: DeviceId = [0x33; 32];
const OFFER_A: OfferId = [0xa1; 16];
const OFFER_B: OfferId = [0xb2; 16];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/ipc")
}

fn render<T: serde::Serialize>(v: &T) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap();
    s.push('\n');
    s
}

fn check_snapshot(name: &str, text: &str) {
    let path = dir().join(name);
    if std::env::var("TETITUTS_UPDATE_SNAPSHOTS").as_deref() == Ok("1") {
        std::fs::create_dir_all(dir()).unwrap();
        std::fs::write(&path, text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| {
            panic!("snapshot {name} belum ada; jalankan dengan TETITUTS_UPDATE_SNAPSHOTS=1")
        })
        .replace("\r\n", "\n");
    assert_eq!(
        want, text,
        "snapshot {name} berubah; jalankan dengan TETITUTS_UPDATE_SNAPSHOTS=1 bila disengaja"
    );
}

fn monitor(id: &str, x: i32, w: u32, h: u32, scale: u32, primary: bool) -> MonitorInfo {
    MonitorInfo {
        id: id.into(),
        x,
        y: 0,
        w,
        h,
        scale_milli: scale,
        primary,
    }
}

fn perms(control: bool, clip: bool, files: bool) -> Perms {
    Perms {
        control,
        broadcast: control,
        clip_read: clip,
        clip_write: clip,
        files_send: files,
        files_receive: files,
    }
}

fn os_permissions() -> PermStatus {
    PermStatus {
        post_events: PermState::Granted,
        listen_events: PermState::Granted,
        accessibility: PermState::Denied,
        local_network: PermState::Granted,
        bluetooth: PermState::NotDetermined,
        pasteboard: PermState::NotApplicable,
    }
}

fn layout_doc() -> LayoutDoc {
    let mut doc = LayoutDoc::empty();
    doc.devices = vec![
        LayoutDevice {
            device: DeviceRef::SelfDevice,
            x: 0,
            y: 0,
            monitors: vec![LayoutMonitor {
                id: "mac-utama".into(),
                x: 0,
                y: 0,
                w: 1728,
                h: 1117,
            }],
        },
        LayoutDevice {
            device: DeviceRef::Peer(WIN),
            x: 1728,
            y: 0,
            monitors: vec![
                LayoutMonitor {
                    id: "win-1".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                },
                LayoutMonitor {
                    id: "win-2".into(),
                    x: 1920,
                    y: 0,
                    w: 1280,
                    h: 1024,
                },
            ],
        },
    ];
    doc.unplaced = vec![MAC];
    doc.unplaced_monitors = vec![UnplacedMonitor {
        device: DeviceRef::Peer(WIN),
        id: "win-3".into(),
    }];
    doc
}

fn route(
    from: (DeviceRef, &str),
    to: (DeviceRef, &str),
    side: SideName,
    start: i64,
    end: i64,
) -> RouteView {
    RouteView {
        from: MonitorRef(from.0, from.1.into()),
        to: MonitorRef(to.0, to.1.into()),
        side,
        start,
        end,
    }
}

fn routes() -> Vec<RouteView> {
    let me = DeviceRef::SelfDevice;
    let win = DeviceRef::Peer(WIN);
    vec![
        route((me, "mac-utama"), (win, "win-1"), SideName::Right, 0, 1080),
        route((win, "win-1"), (me, "mac-utama"), SideName::Left, 0, 1080),
    ]
}

fn conflicts() -> Vec<ConflictView> {
    vec![ConflictView::MonitorUnplaced {
        monitor: MonitorRef(DeviceRef::Peer(WIN), "win-3".into()),
    }]
}

fn detected() -> Vec<DetectedMonitors> {
    vec![
        DetectedMonitors {
            device: DeviceRef::SelfDevice,
            monitors: vec![monitor("mac-utama", 0, 1728, 1117, 2000, true)],
        },
        DetectedMonitors {
            device: DeviceRef::Peer(WIN),
            monitors: vec![
                monitor("win-1", 0, 1920, 1080, 1250, true),
                monitor("win-2", 1920, 1280, 1024, 1000, false),
                monitor("win-3", 3200, 1280, 720, 1000, false),
            ],
        },
    ]
}

fn settings() -> Settings {
    let mut s = Settings::secure_defaults(
        "MacBook Ahmad",
        DEFAULT_PORT,
        PathBuf::from("/Users/ahmad/Tetituts"),
    );
    s.controller = true;
    s.integrations.ble = true;
    s
}

fn transfers() -> Vec<TransferView> {
    vec![
        TransferView {
            preparation: None,
            destination_progress: None,
            saving: None,
            review: None,
            offer: OFFER_A,
            peer: WIN,
            counterparty: None,
            direction: TransferDirection::Send,
            label: "report.pdf and 2 other files".into(),
            done: 52_428_800,
            total: 157_286_400,
            state: TransferState::Running,
            origin: None,
            relay: false,
            partial: None,
            answer_in_ms: None,
            answer_deadline: None,
            saved_dir: None,
            can_reveal: false,
            can_drag: false,
        },
        TransferView {
            preparation: None,
            destination_progress: None,
            saving: None,
            review: None,
            offer: OFFER_B,
            peer: MAC,
            counterparty: None,
            direction: TransferDirection::Receive,
            label: "photos".into(),
            done: 0,
            total: 4_096_000,
            state: TransferState::Conflict {
                entries: vec!["photos/a.jpg".into()],
            },
            origin: None,
            relay: false,
            partial: None,
            answer_in_ms: None,
            answer_deadline: None,
            saved_dir: None,
            can_reveal: false,
            can_drag: false,
        },
    ]
}

fn app_state() -> AppState {
    let me = MeView {
        name: "MacBook Ahmad".into(),
        id: ME,
        listening: true,
        port: DEFAULT_PORT,
        controller: true,
        addresses: vec!["192.168.1.10".into(), "fe80::1c2b:3d4e:5f60:7182".into()],
        tailscale: TailscaleView {
            state: TailscaleState::Running,
            addresses: vec!["100.101.102.103".into()],
            detail: None,
        },
    };
    let mut st = AppState::new(me, os_permissions(), settings());
    st.peers = vec![
        PeerView {
            session: None,
            edge_session: None,
            id: WIN,
            name: "Office PC".into(),
            online: true,
            pending_pair: false,
            route: Some(PeerRoute {
                rtt_ms: None,
                direct: None,
                kind: RouteKind::Lan,
                class: RouteClass::Fast,
            }),
            standby_routes: vec![],
            addresses: vec!["192.168.1.20:24832".into()],
            my_perms: perms(true, true, true),
            their_perms: perms(false, true, true),
            options: PeerOptions {
                files: Default::default(),
                auto_connect: true,
                swap_ctrl_cmd: true,
            },
            caps: Caps::CONTROL_TARGET
                | Caps::POINTER_ABSOLUTE
                | Caps::CLIP_TEXT
                | Caps::FILE_RECEIVE
                | Caps::FILE_SEND,
            monitors: vec![
                monitor("win-1", 0, 1920, 1080, 1250, true),
                monitor("win-2", 1920, 1280, 1024, 1000, false),
            ],
            receive_label: "Downloads".into(),
            last_error: None,
            os: Some(tetituts::proto::Os::Windows),
            connecting: false,
        },
        PeerView {
            session: None,
            edge_session: None,
            id: MAC,
            name: "Mac Mini".into(),
            online: false,
            pending_pair: false,
            route: None,
            standby_routes: vec![],
            addresses: vec!["100.64.0.9:24832".into()],
            my_perms: perms(true, false, false),
            their_perms: perms(false, false, false),
            options: PeerOptions {
                files: Default::default(),
                auto_connect: false,
                swap_ctrl_cmd: false,
            },
            caps: Caps::empty(),
            monitors: vec![],
            receive_label: String::new(),
            last_error: Some("connection refused".into()),
            os: None,
            connecting: false,
        },
    ];
    st.roster = vec![RosterView {
        via: None,
        id: MAC,
        name: "Mac Mini".into(),
        files_receive: true,
        receive_label: "Tetituts".into(),
    }];
    st.candidates = vec![
        CandidateView {
            name: "Linux Laptop".into(),
            addresses: vec!["192.168.1.31:24832".into()],
            source: CandidateSource::Lan,
            paired_hint: false,
            ble_id: None,
            rssi: None,
        },
        CandidateView {
            name: "Phone".into(),
            addresses: vec![],
            source: CandidateSource::Ble,
            paired_hint: true,
            ble_id: Some("AA:BB:CC:DD:EE:FF".into()),
            rssi: None,
        },
    ];
    st.focus = FocusState {
        mode: FocusMode::Broadcast,
        peer: None,
        members: Some(vec![
            BroadcastMember {
                peer: WIN,
                monitor: 0,
            },
            BroadcastMember {
                peer: MAC,
                monitor: 1,
            },
        ]),
        broadcast_mode: Some(BroadcastModeView::Both),
        evicted: vec![],
    };
    st.controlled_by = Some(ControlledBy {
        peer: MAC,
        broadcast: false,
    });
    st.transfers = transfers();
    st.clipboard = ClipboardView {
        paused: false,
        status: ClipboardStatus::Applied,
        origin: None,
        recipient: None,
    };
    st.layout = LayoutView {
        profile: None,
        doc: layout_doc(),
        detected: detected(),
        routes: routes(),
        conflicts: conflicts(),
    };
    st.pairing = PairingView {
        open_until: Some(1_795_950_000_000),
        attempts_left: 2,
        closed_reason: None,
        awaiting_decision: false,
        incoming_attempt: None,
        preferred_attempt: None,
        outgoing_status: None,
        incoming_result: None,
        incoming_review: None,
        outgoing_review: None,
    };
    st.support = vec![
        SupportCell {
            os: "macos".into(),
            role: "controller".into(),
            feature: "capture".into(),
            route: "lan".into(),
            status: "pending-validation".into(),
        },
        SupportCell {
            os: "linux".into(),
            role: "target".into(),
            feature: "inject".into(),
            route: "ble".into(),
            status: "pending-validation".into(),
        },
    ];
    st
}

/// Varian `app_state` dengan bidang aditif batas G2→G3 terisi (mengunci bentuknya).
fn app_state_g3() -> AppState {
    let mut st = app_state();
    st.me.tailscale = TailscaleView {
        state: TailscaleState::Stopped,
        addresses: vec![],
        detail: Some("NeedsLogin".into()),
    };
    let mac = PeerName {
        device: MAC,
        name: "Mac Mini".into(),
    };
    st.transfers[1].origin = Some(mac.clone());
    st.transfers[1].relay = true;
    st.clipboard.origin = Some(mac);
    st.clipboard.recipient = Some(PeerName {
        device: WIN,
        name: "Office PC".into(),
    });
    st.focus.evicted = vec![MAC];
    st
}

fn events() -> Vec<(&'static str, EngineEvent)> {
    vec![
        ("state", EngineEvent::State(app_state())),
        (
            "pairing_prompt",
            EngineEvent::PairingPrompt {
                attempt: 3,
                name: "Office PC".into(),
                code: "482913".into(),
                fingerprint: "ab12cd34ef567890".repeat(4),
                initiator: false,
                supports_requests: false,
            },
        ),
        (
            "pairing_review",
            EngineEvent::PairingReview {
                attempt: 3,
                request: Some(PairingRequest {
                    control: true,
                    clipboard: true,
                    files: true,
                    shared_pointer: false,
                    clipboard_return: false,
                    files_return: true,
                }),
            },
        ),
        (
            "pairing_result",
            EngineEvent::PairingResult {
                attempt: 3,
                ok: true,
                peer: Some(WIN),
                why: None,
            },
        ),
        (
            "layout_preview",
            EngineEvent::LayoutPreview {
                req: 12,
                routes: routes(),
                conflicts: conflicts(),
            },
        ),
        (
            "transfer",
            EngineEvent::Transfer {
                offer: OFFER_A,
                done: 157_286_400,
                total: 157_286_400,
                state: TransferState::Done {
                    entries: vec![
                        EntryResult {
                            entry: "report.pdf".into(),
                            outcome: EntryOutcome::Published {
                                renamed: Some("report (2).pdf".into()),
                            }
                            .into(),
                        },
                        EntryResult {
                            entry: "notes.txt".into(),
                            outcome: EntryOutcome::Skipped.into(),
                        },
                        EntryResult {
                            entry: "large.iso".into(),
                            outcome: EntryOutcome::Failed.into(),
                        },
                    ],
                },
            },
        ),
        (
            "diagnosis",
            EngineEvent::Diagnosis {
                endpoint: "192.168.1.20:24832".into(),
                request_id: None,
                steps: vec![
                    DiagStep::new("tcp", DiagStatus::Ok, "connected", 3),
                    DiagStep::new("tls", DiagStatus::Failed, "unknown certificate", 41),
                    DiagStep::new("trust", DiagStatus::Skipped, "", 0),
                ],
            },
        ),
        (
            "notice",
            EngineEvent::Notice {
                code: "file_terlalu_besar_rute_lambat",
                message: "The files exceed 5 MiB. Use an IP route instead.".into(),
            },
        ),
    ]
}

/// Nama tag tiap varian; `match` lengkap memaksa pembaruan saat varian baru.
fn event_tag(e: &EngineEvent) -> &'static str {
    match e {
        EngineEvent::State(_) => "state",
        EngineEvent::PairingPrompt { .. } => "pairing_prompt",
        EngineEvent::PairingReview { .. } => "pairing_review",
        EngineEvent::PairingResult { .. } => "pairing_result",
        EngineEvent::LayoutPreview { .. } => "layout_preview",
        EngineEvent::Transfer { .. } => "transfer",
        EngineEvent::Diagnosis { .. } => "diagnosis",
        EngineEvent::Notice { .. } => "notice",
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap()
}

// ---------------------------------------------------------------- snapshot

#[test]
fn adaptive_profile_summary_is_optional_and_separate_from_the_layout_document() {
    let mut state = app_state();
    let legacy = to_json(&state);
    assert!(legacy["layout"].get("profile").is_none());
    state.layout.profile = Some(LayoutProfileView {
        count: 3,
        remembered: true,
        restored: true,
    });
    let value = to_json(&state);
    assert_eq!(value["layout"]["doc"], legacy["layout"]["doc"]);
    assert_eq!(
        value["layout"]["profile"],
        serde_json::json!({
            "count": 3, "remembered": true, "restored": true
        })
    );
    assert_eq!(
        serde_json::from_value::<AppState>(value).unwrap().layout,
        state.layout
    );
}

#[test]
fn snapshot_app_state() {
    check_snapshot("app_state.json", &render(&app_state()));
}

#[test]
fn clipboard_timeouts_distinguish_an_incomplete_fetch_from_an_unconfirmed_send() {
    for (status, label) in [
        (ClipboardStatus::Unconfirmed, "unconfirmed"),
        (ClipboardStatus::TimedOut, "timed_out"),
    ] {
        let mut state = app_state();
        state.clipboard.status = status;
        let snapshot = to_json(&state);
        assert_eq!(snapshot["clipboard"]["status"], label);
        let parsed: AppState = serde_json::from_value(snapshot).unwrap();
        assert_eq!(parsed.clipboard.status, status);
    }
}

#[test]
fn save_counts_are_local_and_optional() {
    let mut view = transfers().remove(1);
    let legacy = to_json(&view);
    assert!(legacy.get("saving").is_none());
    let decoded: TransferView = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.saving, None);

    view.state = TransferState::Verified;
    view.partial = None;
    view.saving = Some(SaveProgress {
        processed: 3,
        total: 8,
    });
    let snapshot = to_json(&view);
    assert_eq!(
        snapshot["saving"],
        serde_json::json!({ "processed": 3, "total": 8 })
    );
    let decoded: TransferView = serde_json::from_value(snapshot).unwrap();
    assert_eq!(decoded.saving, view.saving);
}

#[test]
fn transfer_phases_and_partial_receipts_preserve_the_private_destination() {
    use std::time::{Duration, Instant};
    assert_eq!(to_json(&TransferState::Queued)["type"], "queued");
    assert_eq!(to_json(&TransferState::Preparing)["type"], "preparing");
    let mut state = app_state();
    let now = Instant::now();
    let received = &mut state.transfers[1];
    assert!(to_json(received).get("partial").is_none());
    received.saved_dir = Some(PathBuf::from("/private/destination"));
    received.answer_deadline = Some(now + Duration::from_secs(300));
    received.partial = Some(PartialTransfer {
        total: 2,
        unfinished: Vec::new(),
        entries: vec![EntryResult {
            entry: "a.txt".into(),
            outcome: EntryOutcomeView::Published {
                renamed: Some("a2.txt".into()),
            },
        }],
    });
    state.refresh_answer_times(now + Duration::from_secs(3));
    let v = to_json(&state.transfers[1]);
    assert_eq!(v["answer_in_ms"], 297_000);
    assert!(v.get("answer_deadline").is_none());
    assert!(v.get("saved_dir").is_none());
    assert_eq!(v["partial"]["total"], 2);
    assert!(v["partial"].get("unfinished").is_none());
    assert_eq!(v["partial"]["entries"][0]["outcome"]["renamed"], "a2.txt");
    let mut back: TransferView = serde_json::from_value(v).unwrap();
    assert_eq!(back.partial, state.transfers[1].partial);
    back.state = TransferState::Cancelled;
    back.partial
        .as_mut()
        .unwrap()
        .unfinished
        .push("b.txt".into());
    let stopped = to_json(&back);
    assert_eq!(stopped["partial"]["unfinished"][0], "b.txt");
    assert!(stopped.get("saved_dir").is_none());
    assert_eq!(back.received_results().unwrap().len(), 1);
    assert_eq!(back.received_results().unwrap()[0].entry, "a.txt");
    back.direction = TransferDirection::Send;
    assert_eq!(back.received_results(), None);
}

#[test]
fn snapshot_app_state_g3() {
    let st = app_state_g3();
    check_snapshot("app_state_g3.json", &render(&st));
    let v = to_json(&st);
    let peer_name = |n: &Value, id: DeviceId| {
        assert_eq!(n["device"], hexid::encode(&id), "{n}");
        assert!(n["name"].is_string());
    };
    assert_eq!(v["me"]["tailscale"]["detail"], "NeedsLogin");
    peer_name(&v["transfers"][1]["origin"], MAC);
    assert_eq!(v["transfers"][1]["relay"], true);
    peer_name(&v["clipboard"]["origin"], MAC);
    peer_name(&v["clipboard"]["recipient"], WIN);
    assert!(is_lower_hex(v["focus"]["evicted"][0].as_str().unwrap(), 64));
    let back: AppState = serde_json::from_value(v).unwrap();
    assert_eq!(back, st);
}

/// Bidang aditif G2→G3 bernilai bawaan tidak muncul di JSON, dan JSON lama
/// (tanpa bidang itu) terurai ke bawaan.
#[test]
fn transfer_counterparty_is_optional_and_uses_the_full_device_id() {
    let mut view = transfers().remove(0);
    assert!(to_json(&view).get("counterparty").is_none());
    assert!(serde_json::from_value::<TransferView>(to_json(&view))
        .unwrap()
        .counterparty
        .is_none());
    view.counterparty = Some(MAC);
    let json = to_json(&view);
    assert_eq!(json["counterparty"], hexid::encode(&MAC));
    assert_eq!(json["peer"], hexid::encode(&WIN));
    assert_eq!(
        serde_json::from_value::<TransferView>(json)
            .unwrap()
            .counterparty,
        Some(MAC)
    );
}

#[test]
fn g3_fields_absent_by_default() {
    let v = to_json(&app_state());
    assert!(v["me"]["tailscale"].get("detail").is_none());
    assert!(v["transfers"][0].get("origin").is_none());
    assert!(v["transfers"][0].get("relay").is_none());
    assert!(v["clipboard"].get("origin").is_none());
    assert!(v["clipboard"].get("recipient").is_none());
    assert!(v["focus"].get("evicted").is_none());
    let text = std::fs::read_to_string(dir().join("app_state.json")).unwrap();
    let st: AppState = serde_json::from_str(&text).unwrap();
    assert!(st.me.tailscale.detail.is_none());
    assert!(st.transfers.iter().all(|t| t.origin.is_none() && !t.relay));
    assert!(st.clipboard.origin.is_none() && st.clipboard.recipient.is_none());
    assert!(st.focus.evicted.is_empty());
    assert_eq!(
        serde_json::from_str::<EngineError>(r#"{"code":"alamat_manual_penuh","message":"x"}"#)
            .unwrap()
            .code,
        codes::MANUAL_FULL
    );
}

#[test]
fn snapshot_every_event_variant() {
    let evs = events();
    for (name, ev) in &evs {
        assert_eq!(*name, event_tag(ev));
        check_snapshot(&format!("event_{name}.json"), &render(ev));
    }
    assert_eq!(evs.len(), 8, "satu snapshot per varian EngineEvent");
}

#[test]
fn tagged_diagnosis_adds_only_the_request_id() {
    let (_, mut event) = events()
        .into_iter()
        .find(|(name, _)| *name == "diagnosis")
        .unwrap();
    let mut expected = to_json(&event);
    assert!(expected.get("request_id").is_none());
    let EngineEvent::Diagnosis { request_id, .. } = &mut event else {
        unreachable!();
    };
    *request_id = Some(9_007_199_254_740_991);
    expected["request_id"] = Value::from(9_007_199_254_740_991_u64);
    assert_eq!(to_json(&event), expected);
}

#[test]
fn snapshot_diagnosis_failure_and_legacy_steps() {
    use tetituts::netdiag::{classify, Step};

    let error = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
    let failure = classify(Step::Tcp, &error, Some("192.168.1.20".parse().unwrap())).into_step(
        "tcp",
        "Could not connect: 192.168.1.20:24832: failed (The target machine actively refused it. (os error 10061))".into(),
        7,
    );
    check_snapshot("diagnosis_failed.json", &render(&failure));
    assert_eq!(failure.code, Some(DiagCode::Refused));
    let back: DiagStep = serde_json::from_value(to_json(&failure)).unwrap();
    assert_eq!(back, failure);

    let old: Value =
        serde_json::from_str(include_str!("../fixtures/ipc/event_diagnosis.json")).unwrap();
    for value in old["steps"].as_array().unwrap() {
        let step: DiagStep = serde_json::from_value(value.clone()).unwrap();
        assert!(step.code.is_none() && step.message.is_none() && step.advice.is_none());
        assert_eq!(to_json(&step), *value);
    }
}

#[test]
fn snapshot_settings() {
    check_snapshot("settings.json", &render(&settings()));
    check_snapshot(
        "settings_default.json",
        &render(&Settings::secure_defaults(
            "New Device",
            DEFAULT_PORT,
            PathBuf::from("/Users/ahmad/Tetituts"),
        )),
    );
}

#[test]
fn snapshot_replies_and_error() {
    check_snapshot(
        "reply_attempt.json",
        &render(&Reply::Attempt { attempt: 5 }),
    );
    check_snapshot(
        "reply_offer.json",
        &render(&Reply::Offer { offer: OFFER_A }),
    );
    check_snapshot(
        "reply_layout.json",
        &render(&Reply::Layout {
            profile: None,
            doc: layout_doc(),
            detected: detected(),
            routes: routes(),
            conflicts: conflicts(),
        }),
    );
    check_snapshot(
        "error.json",
        &render(&EngineError::new(
            codes::NOT_CONTROLLER,
            "This computer is not set to control other computers.",
        )),
    );
}

#[test]
fn snapshot_resolve_action_arg() {
    let a = ResolveAction {
        entry: "docs/report.txt".into(),
        action: EntryAction::Rename("report (2).txt".into()),
    };
    check_snapshot("arg_resolve_action.json", &render(&a));
    let back: ResolveAction = serde_json::from_value(to_json(&a)).unwrap();
    assert_eq!(back, a);
    assert_eq!(
        to_json(&a),
        serde_json::json!({
            "entry": "docs/report.txt",
            "action": { "type": "rename", "name": "report (2).txt" }
        })
    );
    let pair: (String, EntryAction) = a.clone().into();
    assert_eq!(pair, ("docs/report.txt".into(), a.action.clone()));
    assert_eq!(ResolveAction::from(pair), a);
    let skip: ResolveAction =
        serde_json::from_str(r#"{"entry":"x","action":{"type":"skip"}}"#).unwrap();
    assert_eq!(skip.into_pair(), ("x".to_string(), EntryAction::Skip));
}

#[test]
fn snapshot_state_round_trips() {
    let st = app_state();
    let back: AppState = serde_json::from_value(to_json(&st)).unwrap();
    assert_eq!(back, st);
    let s = settings();
    assert_eq!(serde_json::from_value::<Settings>(to_json(&s)).unwrap(), s);
}

#[test]
fn runtime_backends_are_additive_and_do_not_expose_a_saved_path() {
    let mut st = app_state();
    let original = to_json(&st);
    assert!(original.get("backends").is_none());
    assert!(original["candidates"][1].get("rssi").is_none());
    assert!(original["transfers"][0].get("can_drag").is_none());
    st.backends = Some(BackendView {
        named_profile: false,
        desktop: DesktopBackend {
            session: DesktopSession::Wayland,
            wayland: true,
            ble: true,
        },
        caps: Caps::CONTROL_SOURCE | Caps::CLIP_TEXT,
        radio: Some(BleView {
            scan: BleStatus::Active,
            scan_id: 7,
            advertising: BleStatus::PermissionDenied,
        }),
    });
    st.candidates[1].rssi = Some(-52);
    st.transfers[0].can_drag = true;
    st.transfers[0].saved_dir = Some(PathBuf::from("private-receive-directory"));
    let json = to_json(&st);
    assert_eq!(
        json["backends"],
        serde_json::json!({
            "session": "wayland", "wayland": true, "ble": true,
            "caps": ["control_source", "clip_text"],
            "radio": { "scan": "active", "scan_id": 7, "advertising": "permission_denied" },
        })
    );
    assert_eq!(json["candidates"][1]["rssi"], -52);
    assert_eq!(json["transfers"][0]["can_drag"], true);
    assert!(json["transfers"][0].get("saved_dir").is_none());
    assert!(!json.to_string().contains("private-receive-directory"));
    st.transfers[0].saved_dir = None;
    assert_eq!(serde_json::from_value::<AppState>(json).unwrap(), st);
}

#[test]
fn committed_snapshots_parse() {
    let text = std::fs::read_to_string(dir().join("app_state.json")).unwrap();
    let st: AppState = serde_json::from_str(&text).unwrap();
    assert_eq!(st, app_state());
}

// ---------------------------------------------------------------- aturan K-5

fn all_documents() -> Vec<(String, Value)> {
    let mut out = vec![
        ("app_state".to_string(), to_json(&app_state())),
        ("app_state_g3".to_string(), to_json(&app_state_g3())),
        ("settings".to_string(), to_json(&settings())),
        (
            "reply_offer".to_string(),
            to_json(&Reply::Offer { offer: OFFER_A }),
        ),
        (
            "reply_layout".to_string(),
            to_json(&Reply::Layout {
                profile: None,
                doc: layout_doc(),
                detected: detected(),
                routes: routes(),
                conflicts: conflicts(),
            }),
        ),
    ];
    for (name, ev) in events() {
        out.push((format!("event_{name}"), to_json(&ev)));
    }
    out
}

fn is_snake(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn walk(path: &str, v: &Value, f: &mut dyn FnMut(&str, &Value)) {
    f(path, v);
    match v {
        Value::Object(m) => {
            for (k, c) in m {
                walk(&format!("{path}.{k}"), c, f);
            }
        }
        Value::Array(a) => {
            for (i, c) in a.iter().enumerate() {
                walk(&format!("{path}[{i}]"), c, f);
            }
        }
        _ => {}
    }
}

#[test]
fn k5_field_names_are_snake_case() {
    for (doc, v) in all_documents() {
        walk(&doc, &v, &mut |path, node| {
            if let Value::Object(m) = node {
                for k in m.keys() {
                    // kunci peta berupa data (mis. id hex) tidak ada di dokumen ini
                    assert!(is_snake(k), "{path}: kunci bukan snake_case: {k}");
                }
            }
        });
    }
}

#[test]
fn k5_ids_are_lowercase_hex_of_right_length() {
    let mut checked = 0;
    for (doc, v) in all_documents() {
        walk(&doc, &v, &mut |path, node| {
            let Value::Object(m) = node else { return };
            for (k, c) in m {
                let Value::String(s) = c else { continue };
                let len = match k.as_str() {
                    "offer" => 32,
                    "peer" | "self_id" => 64,
                    // `id` milik monitor adalah string bebas
                    "id" if !path.contains("monitors") => 64,
                    _ => continue,
                };
                assert!(is_lower_hex(s, len), "{path}.{k}: {s}");
                checked += 1;
            }
        });
    }
    assert!(checked >= 10, "hanya {checked} id diperiksa");
    // DeviceRef dan daftar id
    let doc = to_json(&layout_doc());
    assert_eq!(doc["devices"][0]["device"], "self");
    assert!(is_lower_hex(
        doc["devices"][1]["device"].as_str().unwrap(),
        64
    ));
    assert!(is_lower_hex(doc["unplaced"][0].as_str().unwrap(), 64));
    let ev = to_json(&EngineEvent::PairingResult {
        attempt: 1,
        ok: true,
        peer: Some(WIN),
        why: None,
    });
    assert!(is_lower_hex(ev["peer"].as_str().unwrap(), 64));
}

#[test]
fn k5_tagged_enums_have_type_field() {
    // Setiap varian EngineEvent.
    for (name, ev) in events() {
        let v = to_json(&ev);
        assert_eq!(v["type"], name, "event {name}");
    }
    // Enum bertanda di dalam dokumen.
    let st = to_json(&app_state());
    for t in st["transfers"].as_array().unwrap() {
        assert!(is_snake(
            t["state"]["type"]
                .as_str()
                .expect("TransferState punya type")
        ));
    }
    for c in st["layout"]["conflicts"].as_array().unwrap() {
        assert!(c["type"].is_string(), "Conflict punya type");
    }
    // Semua varian TransferState.
    let states = [
        TransferState::Offered,
        TransferState::Accepted,
        TransferState::Running,
        TransferState::Suspended,
        TransferState::Verified,
        TransferState::Conflict {
            entries: vec!["a".into()],
        },
        TransferState::Done {
            entries: vec![
                EntryResult {
                    entry: "a".into(),
                    outcome: EntryOutcome::Published { renamed: None }.into(),
                },
                EntryResult {
                    entry: "b".into(),
                    outcome: EntryOutcome::Skipped.into(),
                },
                EntryResult {
                    entry: "c".into(),
                    outcome: EntryOutcome::Failed.into(),
                },
            ],
        },
        TransferState::Failed { why: "x".into() },
        TransferState::Cancelled,
        TransferState::Declined,
    ];
    for s in &states {
        let v = to_json(s);
        assert!(is_snake(v["type"].as_str().unwrap()), "{v}");
        assert_eq!(&serde_json::from_value::<TransferState>(v).unwrap(), s);
    }
    let done = to_json(&states[6]);
    assert_eq!(done["entries"][0]["outcome"]["type"], "published");
    // Semua varian Reply.
    for r in [
        Reply::Done,
        Reply::EdgeAttempts { attempts: vec![] },
        Reply::Attempt { attempt: 1 },
        Reply::Offer { offer: OFFER_B },
        Reply::Count { count: 2 },
        Reply::Layout {
            profile: None,
            doc: LayoutDoc::empty(),
            detected: vec![],
            routes: vec![],
            conflicts: vec![],
        },
    ] {
        let v = to_json(&r);
        assert!(v["type"].is_string(), "{v}");
        assert_eq!(serde_json::from_value::<Reply>(v).unwrap(), r);
    }
    // Argumen perintah bertanda.
    assert_eq!(to_json(&Endpoint::Ble("x".into()))["type"], "ble");
    assert_eq!(to_json(&EntryAction::Retry)["type"], "retry");
    assert_eq!(to_json(&FocusTarget::Local)["type"], "local");
}

#[test]
fn k5_no_number_exceeds_2_pow_53() {
    let limit: u64 = 1 << 53;
    let mut numbers = 0;
    for (doc, v) in all_documents() {
        walk(&doc, &v, &mut |path, node| {
            if let Value::Number(n) = node {
                numbers += 1;
                if let Some(u) = n.as_u64() {
                    assert!(u < limit, "{path}: {u} >= 2^53");
                } else if let Some(i) = n.as_i64() {
                    assert!(i.unsigned_abs() < limit, "{path}: {i}");
                } else {
                    panic!("{path}: bilangan non-integer {n}");
                }
            }
        });
    }
    assert!(numbers > 20);
}

#[test]
fn k5_caps_and_enums_are_lowercase_names() {
    let st = to_json(&app_state());
    assert_eq!(st["peers"][0]["caps"][0], "control_target");
    assert_eq!(st["peers"][0]["os"], "windows");
    assert_eq!(st["focus"]["mode"], "broadcast");
    assert_eq!(st["focus"]["broadcast_mode"], "both");
    assert_eq!(st["candidates"][1]["source"], "ble");
    assert_eq!(st["peers"][0]["route"]["class"], "fast");
}
