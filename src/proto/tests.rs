use super::*;

fn mon(i: usize) -> MonitorInfo {
    MonitorInfo {
        id: format!("mon-{i}"),
        x: -1920 + i as i32,
        y: 0,
        w: 1920,
        h: 1080,
        scale_milli: 2000,
        primary: i == 0,
    }
}

fn origin() -> Origin {
    Origin {
        id: [3; 32],
        name: "meja".into(),
    }
}

/// One example for each `Message` variant in declaration order.
pub(crate) fn samples() -> Vec<Message> {
    vec![
        Message::Hello {
            version: PROTO_VERSION,
            name: "n".repeat(MAX_NAME_BYTES),
            os: Os::Linux,
            caps: Caps::CONTROL_TARGET | Caps::CLIP_TEXT | Caps::DRAG_TARGET,
            controller: true,
            monitors: (0..MAX_MONITORS).map(mon).collect(),
            perms: Perms {
                control: true,
                files_receive: true,
                ..Perms::default()
            },
            receive_label: "Unduhan".into(),
        },
        Message::MonitorsChanged {
            monitors: vec![mon(0), mon(1)],
        },
        Message::PermsChanged {
            perms: Perms::default(),
        },
        Message::Roster {
            peers: vec![RosterEntry {
                id: [1; 32],
                name: "a".into(),
                files_receive: true,
                receive_label: "b".into(),
            }],
        },
        Message::Ping { n: 1 },
        Message::Pong { n: u32::MAX },
        Message::Bye {
            why: ByeReason::Shutdown,
        },
        Message::LeaseRequest {
            purpose: LeasePurpose::Broadcast { monitor: 7 },
        },
        Message::LeaseDenied {
            why: DenyReason::Unsupported,
        },
        Message::LeaseEnded {
            id: [5; 16],
            why: EndReason::Expired,
        },
        Message::Identify {
            secs: 3,
            labels: vec![(0, 1), (1, 2)],
        },
        Message::ClipAnnounce {
            version: 9,
            kind: ClipKind::Files {
                count: 2,
                total: 1 << 40,
            },
        },
        Message::ClipFetch { version: 10 },
        Message::ClipData {
            version: 11,
            text: "halo \u{1F600}".into(),
        },
        Message::ClipOffer {
            version: 12,
            origin: origin(),
            explicit: true,
            payload: ClipPayload::Text("teks".into()),
        },
        Message::ClipResult {
            version: 13,
            applied: false,
        },
        Message::TransferRequest {
            offer: [1; 16],
            version: 14,
            destination: [2; 32],
        },
        Message::TransferOffer {
            offer: [1; 16],
            origin: origin(),
            destination: [2; 32],
            purpose: Purpose::Clipboard,
            entries: vec![
                EntryWire {
                    path: "a/b.txt".into(),
                    kind: EntryKindWire::File,
                    size: 5,
                },
                EntryWire {
                    path: "a".into(),
                    kind: EntryKindWire::Directory,
                    size: 0,
                },
            ],
            hashes: vec![[8; 32]],
        },
        Message::TransferAnswer {
            offer: [1; 16],
            accept: false,
            resume: Some((3, 99)),
            why: Some(RejectReason::NoSpace),
        },
        Message::TransferCancel {
            offer: [1; 16],
            why: CancelReason::VerifyFailed,
        },
        Message::TransferVerified { offer: [1; 16] },
        Message::TransferDone {
            offer: [1; 16],
            entries: vec![
                (
                    0,
                    EntryOutcome::Published {
                        renamed: Some("x".repeat(MAX_RENAMED_BYTES)),
                    },
                ),
                (1, EntryOutcome::Published { renamed: None }),
                (2, EntryOutcome::Skipped),
                (3, EntryOutcome::Failed),
            ],
        },
        Message::DragBegin { offer: [1; 16] },
        Message::DragEnd {
            offer: [1; 16],
            dropped: true,
        },
        Message::LayoutSync {
            revision: 2,
            updated_at_ms: 1_700_000_000_000,
            origin: [1; 32],
            auto: false,
            devices: vec![LayoutDeviceWire {
                device: [1; 32],
                x: 0,
                y: 0,
                monitors: vec![LayoutMonitorWire {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            }],
            unplaced: vec![[2; 32]],
            unplaced_monitors: vec![UnplacedMonitorWire {
                device: [2; 32],
                id: "ext".into(),
            }],
        },
        Message::ClipPrepareProgress {
            offer: [1; 16],
            entries_seen: 1,
            bytes_hashed: 100,
        },
        Message::Holder {
            holder: Some([4; 32]),
            epoch: u64::MAX,
        },
        Message::PeerMetadata {
            name: "Office".into(),
            receive_label: "Downloads".into(),
        },
        Message::FolderDrag {
            offer: [3; 16],
            event: FolderGesture::Enter {
                monitor: "left".into(),
                count: 2,
                x: 0,
                y: 32768,
            },
        },
        Message::AvailabilityChanged {
            caps: Caps::CONTROL_TARGET | Caps::CLIP_TEXT,
        },
        Message::TransferPreparing {
            offer: [4; 16],
            prepared: MAX_TRANSFER_ENTRIES as u32,
        },
        Message::RouteSwitch(RouteSwitch::Upgrade),
    ]
}

fn big_done(n: usize) -> Message {
    Message::TransferDone {
        offer: [1; 16],
        entries: (0..n as u32)
            .map(|i| (i, EntryOutcome::Published { renamed: None }))
            .collect(),
    }
}

#[test]
fn ws4_k2_wire_legacy_and_progress() {
    let offer = [7; 16];
    let request = Message::TransferRequest {
        offer,
        version: 3,
        destination: [8; 32],
    };
    let old = [vec![16], offer.to_vec(), vec![3], vec![8; 32]].concat();
    assert_eq!(postcard::to_stdvec(&request).unwrap(), old);
    assert_eq!(postcard::from_bytes::<Message>(&old).unwrap(), request);
    let clip = Message::ClipOffer {
        version: 9,
        origin: Origin {
            id: [3; 32],
            name: "a".into(),
        },
        explicit: true,
        payload: ClipPayload::Files { offer },
    };
    let old_clip = [
        vec![14, 9],
        vec![3; 32],
        vec![1, b'a', 1, 1],
        offer.to_vec(),
    ]
    .concat();
    assert_eq!(encode(&clip), old_clip);
    assert_eq!(decode(&old_clip).unwrap(), clip);
    let old_hello = [0, 2, 1, b'a', 2, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let hello = Message::Hello {
        version: 2,
        name: "a".into(),
        os: Os::Linux,
        caps: Caps::CLIP_FILES,
        controller: false,
        monitors: vec![],
        perms: Perms::default(),
        receive_label: String::new(),
    };
    assert_eq!(encode(&hello), old_hello);
    assert_eq!(decode(&old_hello).unwrap(), hello);
    // The legacy decoder reads Caps as a u32 and retains unknown bits.
    let mut hello = samples().remove(0);
    if let Message::Hello { caps, .. } = &mut hello {
        *caps = Caps::from_bits_retain((1 << 31) | Caps::CLIP_FILES.bits());
    }
    assert_eq!(decode(&encode(&hello)).unwrap(), hello);
    let result = Message::ClipResult {
        version: 3,
        applied: false,
    };
    assert_eq!(encode(&result), [15, 3, 0]);
    let cancel = Message::TransferCancel {
        offer,
        why: CancelReason::User,
    };
    assert_eq!(
        encode(&cancel),
        [vec![19], offer.to_vec(), vec![0]].concat()
    );
    let progress = Message::ClipPrepareProgress {
        offer,
        entries_seen: 1,
        bytes_hashed: 10,
    };
    assert_eq!(progress.priority(), Priority::Normal);
}

#[test]
fn transfer_error_codes_are_negotiated_without_renumbering_existing_cancellations() {
    let offer = [0x7a; 16];
    let legacy = Caps::FILE_SEND | Caps::FILE_RECEIVE;
    let current = legacy | Caps::TRANSFER_ERRORS;
    for (id, why) in [
        CancelReason::User,
        CancelReason::PeerGone,
        CancelReason::Revoked,
        CancelReason::Timeout,
        CancelReason::VerifyFailed,
        CancelReason::Error,
        CancelReason::NoSpace,
        CancelReason::SourceChanged,
    ]
    .into_iter()
    .enumerate()
    {
        let msg = Message::TransferCancel { offer, why };
        let bytes = [vec![19], offer.to_vec(), vec![id as u8]].concat();
        assert_eq!(encode(&msg), bytes);
        assert_eq!(decode(&bytes).unwrap(), msg);
        assert_eq!(why.for_session(current), why);
        let fallback = if id <= 5 { why } else { CancelReason::Error };
        assert_eq!(why.for_session(current & legacy), fallback);
        assert_eq!(why.for_session(Caps::empty()), fallback);
    }
}

#[test]
fn metadata_obeys_the_same_limits_as_hello() {
    for (name, receive_label) in [
        ("a".repeat(MAX_NAME_BYTES + 1), String::new()),
        (String::new(), "b".repeat(MAX_LABEL_BYTES + 1)),
    ] {
        let msg = Message::PeerMetadata {
            name,
            receive_label,
        };
        assert!(msg.validate().is_err());
        assert!(decode(&encode(&msg)).is_err());
    }
}

#[test]
fn samples_cover_all_variants() {
    // The first byte is the postcard variant index below 128.
    let idx: Vec<u8> = samples().iter().map(|m| encode(m)[0]).collect();
    assert_eq!(idx, (0..32).collect::<Vec<u8>>());
}

#[test]
fn destination_setup_is_bounded_on_both_sides_of_the_wire() {
    assert_eq!(Caps::TRANSFER_PREPARATION.bits(), 1 << 19);
    for prepared in [
        0,
        MAX_TRANSFER_ENTRIES as u32,
        MAX_TRANSFER_ENTRIES as u32 + 1,
        u32::MAX,
    ] {
        let msg = Message::TransferPreparing {
            offer: [5; 16],
            prepared,
        };
        let encoded = encode(&msg);
        assert_eq!(encoded[0], 30);
        assert!(!msg.allowed_in_part());
        let valid = prepared as usize <= MAX_TRANSFER_ENTRIES;
        assert_eq!(encode_msg_frame(&msg).is_ok(), valid);
        assert_eq!(decode(&encoded).is_ok(), valid);
    }
}

#[test]
fn roundtrip_all_variants() {
    for m in samples() {
        let b = encode(&m);
        assert_eq!(decode(&b).unwrap(), m, "{m:?}");
    }
}

#[test]
fn inline_samples_fit_in_frame() {
    for m in samples() {
        let f = encode_msg_frame(&m).unwrap();
        assert_eq!(decode_msg_frame(&f).unwrap(), m);
    }
}

#[test]
fn every_truncation_rejected_without_panic() {
    for m in samples() {
        let b = encode(&m);
        for n in 0..b.len() {
            assert!(decode(&b[..n]).is_err(), "{m:?} prefix {n}/{}", b.len());
        }
    }
}

#[test]
fn trailing_bytes_rejected() {
    for m in samples() {
        let mut b = encode(&m);
        b.push(0);
        assert!(decode(&b).is_err(), "{m:?}");
    }
}

#[test]
fn unknown_variant_rejected() {
    assert!(decode(&[25]).is_err());
    assert!(decode(&[127]).is_err());
    assert!(decode(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]).is_err());
    assert!(decode(&[]).is_err());
    // Unknown nested variant Bye { why = 99 }.
    assert!(decode(&[6, 99]).is_err());
}

#[test]
fn input_over_max_msg_rejected() {
    assert!(decode(&vec![4u8; MAX_MSG_BYTES + 1]).is_err());
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// Roster (variant 3) with count prefix `n` followed by `pad` zero bytes.
fn roster_with_count(n: u64, pad: usize) -> Vec<u8> {
    let mut b = vec![3u8];
    varint(n, &mut b);
    b.resize(b.len() + pad, 0);
    b
}

#[test]
fn fake_huge_collection_counts_rejected() {
    for n in [
        u32::MAX as u64,
        u64::MAX >> 1,
        1 << 40,
        MAX_ROSTER as u64 + 1,
    ] {
        assert!(decode(&roster_with_count(n, 64)).is_err(), "n={n}");
        assert!(decode(&roster_with_count(n, 0)).is_err(), "n={n}");
    }
    // At the count limit, an invalid or truncated element in the zero padding must fail
    // without panic.
    assert!(decode(&roster_with_count(MAX_ROSTER as u64, 10)).is_err());
}

#[test]
fn collection_just_over_limit_with_enough_bytes_rejected() {
    let mut b = vec![3u8];
    varint(MAX_ROSTER as u64 + 1, &mut b);
    b.resize(b.len() + 1_000_000, 0);
    assert!(decode(&b).is_err());
}

#[test]
fn collection_exactly_at_limit_ok() {
    let peers: Vec<RosterEntry> = (0..MAX_ROSTER)
        .map(|i| RosterEntry {
            id: [i as u8; 32],
            name: "n".into(),
            files_receive: false,
            receive_label: String::new(),
        })
        .collect();
    let m = Message::Roster { peers };
    assert_eq!(decode(&encode(&m)).unwrap(), m);
    let m = Message::Hello {
        version: 2,
        name: String::new(),
        os: Os::Macos,
        caps: Caps::empty(),
        controller: false,
        monitors: (0..MAX_MONITORS + 1).map(mon).collect(),
        perms: Perms::default(),
        receive_label: String::new(),
    };
    assert!(decode(&encode(&m)).is_err());
}

#[test]
fn field_limits_enforced() {
    let hello = |name: String, label: String| Message::Hello {
        version: 2,
        name,
        os: Os::Windows,
        caps: Caps::empty(),
        controller: false,
        monitors: vec![],
        perms: Perms::default(),
        receive_label: label,
    };
    assert!(decode(&encode(&hello("a".repeat(63), "b".repeat(63)))).is_ok());
    assert!(decode(&encode(&hello("a".repeat(64), String::new()))).is_err());
    assert!(decode(&encode(&hello(String::new(), "b".repeat(64)))).is_err());
    // 65-byte monitor ID
    let mut m = mon(0);
    m.id = "i".repeat(65);
    assert!(decode(&encode(&Message::MonitorsChanged { monitors: vec![m] })).is_err());
    // Clipboard text at and above the limit
    let clip = |n: usize| Message::ClipData {
        version: 1,
        text: "t".repeat(n),
    };
    assert!(decode(&encode(&clip(MAX_CLIP_TEXT_BYTES))).is_ok());
    assert!(decode(&encode(&clip(MAX_CLIP_TEXT_BYTES + 1))).is_err());
    // renamed 256
    let done = |r: usize| Message::TransferDone {
        offer: [0; 16],
        entries: vec![(
            0,
            EntryOutcome::Published {
                renamed: Some("r".repeat(r)),
            },
        )],
    };
    assert!(decode(&encode(&done(255))).is_ok());
    assert!(decode(&encode(&done(256))).is_err());
    // path 4097
    let offer = |p: usize| Message::TransferOffer {
        offer: [0; 16],
        origin: origin(),
        destination: [0; 32],
        purpose: Purpose::Drop,
        entries: vec![EntryWire {
            path: "p".repeat(p),
            kind: EntryKindWire::File,
            size: 0,
        }],
        hashes: vec![],
    };
    assert!(decode(&encode(&offer(4096))).is_ok());
    assert!(decode(&encode(&offer(4097))).is_err());
    // origin.name 64
    let m = Message::ClipOffer {
        version: 1,
        origin: Origin {
            id: [0; 32],
            name: "o".repeat(64),
        },
        explicit: false,
        payload: ClipPayload::Files { offer: [0; 16] },
    };
    assert!(decode(&encode(&m)).is_err());
    // identify > 32
    let m = Message::Identify {
        secs: 1,
        labels: (0..33).map(|i| (i, i)).collect(),
    };
    assert!(decode(&encode(&m)).is_err());
    // hashes / entries > 10000
    let m = Message::TransferOffer {
        offer: [0; 16],
        origin: origin(),
        destination: [0; 32],
        purpose: Purpose::Drop,
        entries: vec![],
        hashes: vec![[0; 32]; MAX_TRANSFER_ENTRIES + 1],
    };
    assert!(decode(&encode(&m)).is_err());
    assert!(decode(&encode(&big_done(MAX_TRANSFER_ENTRIES + 1))).is_err());
    assert!(decode(&encode(&big_done(MAX_TRANSFER_ENTRIES))).is_ok());
}

#[test]
fn invalid_utf8_rejected() {
    // ClipData (13): version 0, len 2, bytes 0xFF 0xFE
    assert!(decode(&[13, 0, 2, 0xFF, 0xFE]).is_err());
}

#[test]
fn truncated_element_rejected() {
    // Roster declares two elements but only one is complete.
    let m = Message::Roster {
        peers: vec![
            RosterEntry {
                id: [1; 32],
                name: "a".into(),
                files_receive: true,
                receive_label: "b".into()
            };
            2
        ],
    };
    let b = encode(&m);
    let one = (b.len() - 2) / 2 + 2;
    assert!(decode(&b[..one + 10]).is_err());
}

#[test]
fn caps_unknown_bits_behavior() {
    // Empty Hello [0, ver=2, name len 0, os=0, caps=0, controller, monitors 0, ...]
    let m = Message::Hello {
        version: 2,
        name: String::new(),
        os: Os::Macos,
        caps: Caps::empty(),
        controller: false,
        monitors: vec![],
        perms: Perms::default(),
        receive_label: String::new(),
    };
    let mut b = encode(&m);
    assert_eq!(&b[..5], &[0, 2, 0, 0, 0]);
    let mut caps = Vec::new();
    varint(1 << 31, &mut caps); // Unknown bit
    b.splice(4..5, caps);
    // bitflags 2 preserves unknown bits for forward compatibility.
    match decode(&b).unwrap() {
        Message::Hello { caps, .. } => assert_eq!(caps.bits(), 1 << 31),
        other => panic!("{other:?}"),
    }
}

#[test]
fn live_availability_is_opt_in_and_never_changes_protocol_features() {
    assert_eq!(Caps::BLE_CREDIT_PACING.bits(), 1 << 20);
    let live = Caps::LIVE_AVAILABILITY;
    let fixed = Caps::PEER_METADATA
        | Caps::FILE_RECEIVE
        | Caps::TRANSFER_ERRORS
        | Caps::TRANSFER_CHECKPOINTS
        | Caps::TRANSFER_PREPARATION
        | Caps::BLE_CREDIT_PACING
        | Caps::from_bits_retain(1 << 31);
    let original = fixed | live | Caps::CONTROL_TARGET | Caps::POINTER_ABSOLUTE;
    let update = Caps::CLIP_TEXT | Caps::CONTROL_SOURCE | Caps::LAYOUT_SYNC;
    assert_eq!(
        original.with_availability(live, update),
        Some(fixed | live | update)
    );
    assert_eq!(
        original.with_availability(live, Caps::empty()),
        Some(fixed | live)
    );
    assert_eq!(original.with_availability(fixed, update), None);
    assert_eq!(fixed.with_availability(live, update), None);
    assert_eq!(
        (original | Caps::SHARED_POINTER).with_availability(live, update),
        None
    );
    for bad in [
        Caps::FILE_SEND,
        Caps::TRANSFER_ERRORS,
        Caps::TRANSFER_CHECKPOINTS,
        Caps::TRANSFER_PREPARATION,
        Caps::BLE_CREDIT_PACING,
        Caps::SHARED_POINTER,
        live,
        Caps::FOLDER_DRAG,
        Caps::from_bits_retain(1 << 30),
        Caps::POINTER_ABSOLUTE,
        Caps::CONTROL_TARGET | Caps::BROADCAST_TARGET,
        Caps::LAYOUT_SYNC,
    ] {
        assert_eq!(original.with_availability(live, bad), None);
    }
}

#[test]
fn bounded_works_with_json_too() {
    // JSON lacks size_hint. Accept counts within the limit and reject larger counts.
    let ok = Message::Identify {
        secs: 1,
        labels: (0..32).map(|i| (i, i)).collect(),
    };
    let j = serde_json::to_string(&ok).unwrap();
    assert_eq!(serde_json::from_str::<Message>(&j).unwrap(), ok);
    let bad = Message::Identify {
        secs: 1,
        labels: (0..33).map(|i| (i, i)).collect(),
    };
    let j = serde_json::to_string(&bad).unwrap();
    assert!(serde_json::from_str::<Message>(&j).is_err());
    let long = Message::ClipData {
        version: 1,
        text: "é".repeat(10),
    };
    let j = serde_json::to_string(&long).unwrap();
    assert_eq!(serde_json::from_str::<Message>(&j).unwrap(), long);
    let j = serde_json::to_string(&Message::Roster { peers: vec![] }).unwrap();
    assert!(serde_json::from_str::<Message>(&j).is_ok());
}

#[test]
fn priority_per_variant() {
    use Priority::*;
    let expect = [
        Normal, Normal, Normal, Normal, // Hello, MonitorsChanged, PermsChanged, Roster
        High, High, High, // Ping, Pong, Bye
        High, High, High,   // LeaseRequest, LeaseDenied, LeaseEnded
        Normal, // Identify
        Normal, Normal, Normal, Normal, Normal, // Clip*
        Normal, Normal, Normal, Normal, Normal, Normal, // Transfer*
        Normal, Normal, // Drag*
        Normal, // LayoutSync
        Normal, // ClipPrepareProgress
        High,   // Holder
        Normal, // PeerMetadata
        Normal, // FolderDrag
        Normal, // AvailabilityChanged
        Normal, // TransferPreparing
        Normal, // RouteSwitch
    ];
    let got: Vec<Priority> = samples().iter().map(|m| m.priority()).collect();
    assert_eq!(got, expect);
}

#[test]
fn allowed_in_part_set() {
    let ok: Vec<u8> = samples()
        .iter()
        .filter(|m| m.allowed_in_part())
        .map(|m| encode(m)[0])
        .collect();
    assert_eq!(ok, vec![3, 13, 14, 17, 21, 24]);
}

// ------------------------------------------------------------ Msg / Part frames

#[test]
fn msg_frame_over_16k_rejected() {
    let m = Message::ClipData {
        version: 1,
        text: "x".repeat(MAX_INLINE_MSG_BYTES),
    };
    assert!(encode_msg_frame(&m).is_err());
    let b = encode(&m);
    assert!(b.len() > MAX_INLINE_MSG_BYTES);
    assert!(decode_msg_frame(&b).is_err());
    // Accept the exact limit.
    let mut bytes = encode(&Message::ClipData {
        version: 1,
        text: String::new(),
    });
    assert!(bytes.len() < MAX_INLINE_MSG_BYTES);
    let m = Message::ClipData {
        version: 1,
        text: "x".repeat(MAX_INLINE_MSG_BYTES - 4),
    };
    bytes = encode(&m);
    assert_eq!(bytes.len(), MAX_INLINE_MSG_BYTES);
    assert!(decode_msg_frame(&bytes).is_ok());
}

fn through_parts(m: &Message, chunk: usize) -> Message {
    let w = PartWriter::with_chunk(7, m, chunk).unwrap();
    let mut r = PartReader::new();
    let mut out = None;
    for f in w {
        assert!(f.len() <= PART_HEADER_BYTES + chunk);
        assert!(out.is_none());
        out = r.push(&f).unwrap();
    }
    assert_eq!(r.open_streams(), 0);
    out.expect("complete")
}

#[test]
fn transfer_done_10000_via_parts() {
    let m = big_done(MAX_TRANSFER_ENTRIES);
    assert!(encode(&m).len() > MAX_INLINE_MSG_BYTES);
    for chunk in [MAX_PART_BYTES, MAX_PART_BYTES_SLOW, 1000, 1] {
        if chunk == 1 {
            continue; // Too many frames for a unit test.
        }
        assert_eq!(through_parts(&m, chunk), m);
    }
}

#[test]
fn all_part_kinds_roundtrip() {
    let big_text = Message::ClipData {
        version: 1,
        text: "é".repeat(MAX_CLIP_TEXT_BYTES / 2),
    };
    assert_eq!(through_parts(&big_text, MAX_PART_BYTES), big_text);
    for m in samples().into_iter().filter(|m| m.allowed_in_part()) {
        assert_eq!(through_parts(&m, 5), m);
    }
}

#[test]
fn writer_rejects_bad_input() {
    assert!(PartWriter::new(1, &Message::Ping { n: 1 }).is_err());
    let m = big_done(1);
    assert!(PartWriter::with_chunk(1, &m, 0).is_err());
    assert!(PartWriter::with_chunk(1, &m, MAX_PART_BYTES + 1).is_err());
    // To exceed MAX_MSG_BYTES, use a TransferOffer with 10,000 paths of 4096 bytes each. Field
    // limits rule out using three 1 MiB text values.
    let huge = Message::TransferOffer {
        offer: [0; 16],
        origin: origin(),
        destination: [0; 32],
        purpose: Purpose::Drop,
        entries: vec![
            EntryWire {
                path: "p".repeat(MAX_ENTRY_PATH_BYTES),
                kind: EntryKindWire::File,
                size: 0
            };
            MAX_TRANSFER_ENTRIES
        ],
        hashes: vec![],
    };
    assert!(PartWriter::new(1, &huge).is_err());
    let slow = PartWriter::new_slow(1, &big_done(5000)).unwrap();
    assert!(slow.map(|f| f.len() - PART_HEADER_BYTES).max().unwrap() <= MAX_PART_BYTES_SLOW);
}

#[test]
fn worst_case_transfer_done_exceeds_msg_limit() {
    // 10,000 entries with 255-byte new names exceed MAX_MSG_BYTES. Senders use
    // `transfer_done_bounded` (K-D1, tested in tests/proto_bounds.rs).
    let m = Message::TransferDone {
        offer: [0; 16],
        entries: vec![
            (
                u32::MAX,
                EntryOutcome::Published {
                    renamed: Some("r".repeat(255))
                }
            );
            MAX_TRANSFER_ENTRIES
        ],
    };
    assert!(encode(&m).len() > MAX_MSG_BYTES);
    assert!(PartWriter::new(1, &m).is_err());
    let Message::TransferDone { offer, entries } = m else {
        unreachable!()
    };
    let b = transfer_done_bounded(offer, entries);
    assert!(encode(&b).len() <= MAX_MSG_BYTES);
    assert!(PartWriter::new(1, &b).is_ok());
}

#[test]
fn validate_accepts_all_samples() {
    for m in samples() {
        m.validate().unwrap();
    }
}

fn frame(stream: u32, index: u32, total: u32, chunk: &[u8]) -> Vec<u8> {
    encode_part(stream, index, total, chunk).unwrap()
}

#[test]
fn part_frame_roundtrip_and_malformed() {
    let f = frame(1, 2, 3, b"abc");
    let p = decode_part(&f).unwrap();
    assert_eq!(
        (p.stream, p.index, p.total_len, p.chunk),
        (1, 2, 3, &b"abc"[..])
    );
    assert!(decode_part(&f[..PART_HEADER_BYTES]).is_err());
    assert!(decode_part(&[]).is_err());
    assert!(decode_part(&vec![0u8; PART_HEADER_BYTES + MAX_PART_BYTES + 1]).is_err());
    assert!(encode_part(0, 0, 1, &[]).is_err());
}

fn done_frames(stream: u32, n: usize, chunk: usize) -> Vec<Vec<u8>> {
    PartWriter::with_chunk(stream, &big_done(n), chunk)
        .unwrap()
        .collect()
}

#[test]
fn out_of_order_parts_rejected() {
    let fr = done_frames(1, 2000, 1000);
    assert!(fr.len() > 3);
    // Skipped index
    let mut r = PartReader::new();
    assert!(r.push(&fr[0]).unwrap().is_none());
    assert!(r.push(&fr[2]).is_err());
    // First index above zero
    let mut r = PartReader::new();
    assert!(r.push(&fr[1]).is_err());
    // Duplicate index
    let mut r = PartReader::new();
    r.push(&fr[0]).unwrap();
    assert!(r.push(&fr[0]).is_err());
}

#[test]
fn fifth_concurrent_stream_rejected() {
    let mut r = PartReader::new();
    for s in 0..MAX_PART_STREAMS as u32 {
        assert!(r.push(&done_frames(s, 2000, 1000)[0]).unwrap().is_none());
    }
    assert_eq!(r.open_streams(), MAX_PART_STREAMS);
    assert!(r.push(&done_frames(99, 2000, 1000)[0]).is_err());
    // Existing streams can finish and release their slots.
    let fr = done_frames(0, 2000, 1000);
    let mut got = None;
    for f in &fr[1..] {
        got = r.push(f).unwrap();
    }
    assert_eq!(got, Some(big_done(2000)));
    assert_eq!(r.open_streams(), MAX_PART_STREAMS - 1);
    assert!(r.push(&done_frames(99, 2000, 1000)[0]).unwrap().is_none());
}

#[test]
fn total_length_rules() {
    let mut r = PartReader::new();
    assert!(r
        .push(&frame(1, 0, MAX_MSG_BYTES as u32 + 1, b"x"))
        .is_err());
    assert!(r.push(&frame(1, 0, u32::MAX, b"x")).is_err());
    assert!(r.push(&frame(1, 0, 0, b"x")).is_err());
    assert_eq!(r.open_streams(), 0);
    // Total changes midstream
    let fr = done_frames(1, 2000, 1000);
    let p0 = decode_part(&fr[0]).unwrap();
    r.push(&fr[0]).unwrap();
    assert!(r.push(&frame(1, 1, p0.total_len + 1, &[0u8; 10])).is_err());
    // Data exceeds the declared total
    let mut r = PartReader::new();
    assert!(r.push(&frame(2, 0, 5, b"abcdef")).is_err());
}

#[test]
fn claimed_total_does_not_preallocate() {
    let mut r = PartReader::new();
    r.push(&frame(1, 0, MAX_MSG_BYTES as u32, b"x")).unwrap();
    let st = r.streams.get(&1).unwrap();
    assert!(st.buf.capacity() < 1024, "cap={}", st.buf.capacity());
}

#[test]
fn disallowed_message_via_part_rejected() {
    // Manually assembled Ping in Part frames
    let bytes = encode(&Message::Ping { n: 5 });
    let mut r = PartReader::new();
    assert!(r.push(&frame(1, 0, bytes.len() as u32, &bytes)).is_err());
    assert_eq!(r.open_streams(), 0);
}

#[test]
fn garbage_assembled_message_rejected() {
    let junk = vec![0xFFu8; 100];
    let mut r = PartReader::new();
    assert!(r.push(&frame(1, 0, 100, &junk)).is_err());
    // Valid Roster with trailing bytes
    let mut b = encode(&Message::Roster { peers: vec![] });
    b.push(0);
    assert!(r.push(&frame(2, 0, b.len() as u32, &b)).is_err());
}

#[test]
fn stream_id_reusable_after_completion() {
    let m = Message::Roster { peers: vec![] };
    assert_eq!(through_parts(&m, 1), m);
    let mut r = PartReader::new();
    for _ in 0..3 {
        let mut out = None;
        for f in PartWriter::with_chunk(5, &m, 1).unwrap() {
            out = r.push(&f).unwrap();
        }
        assert_eq!(out, Some(m.clone()));
    }
}

#[test]
fn frame_tag_and_input_kind_roundtrip() {
    for v in 1..=7u8 {
        assert_eq!(FrameTag::try_from(v).unwrap().as_u8(), v);
    }
    assert_eq!(FrameTag::try_from(0), Err(0));
    assert_eq!(FrameTag::try_from(8), Err(8));
    for v in 0..=6u8 {
        assert_eq!(InputKind::try_from(v).unwrap().as_u8(), v);
    }
    assert_eq!(InputKind::try_from(7), Err(7));
    assert_eq!(FrameTag::Msg.as_u8(), 6);
    assert_eq!(InputKind::MoveTo.as_u8(), 6);
}

#[test]
fn route_class_limits_and_lease_defaults() {
    let l = Limits::default();
    assert_eq!(l.max_file_bytes(RouteClass::Fast), 64 * 1024 * 1024 * 1024);
    assert_eq!(l.max_file_bytes(RouteClass::Slow), 5 * 1024 * 1024);
    let ms = Duration::from_millis;
    assert_eq!(LEASE_FAST_DEFAULT, (ms(750), ms(200), ms(500)));
    assert_eq!(LEASE_SLOW_DEFAULT, (ms(1500), ms(400), ms(1500)));
    assert_eq!(
        serde_json::to_string(&RouteClass::Slow).unwrap(),
        "\"slow\""
    );
}

#[test]
fn route_kind_and_focus_types_without_net() {
    assert_eq!(
        serde_json::to_string(&RouteKind::Tailscale).unwrap(),
        "\"tailscale\""
    );
    assert_eq!(
        serde_json::to_value(FocusTarget::Local).unwrap(),
        serde_json::json!({ "type": "local" })
    );
    let id = [0xabu8; 32];
    let v = serde_json::to_value(FocusTarget::Peer(id)).unwrap();
    assert_eq!(v["type"], "peer");
    assert_eq!(v["peer"], "ab".repeat(32));
    assert_eq!(
        serde_json::from_value::<FocusTarget>(v).unwrap(),
        FocusTarget::Peer(id)
    );
    let b = FocusView::Broadcast { members: vec![id] };
    assert_ne!(b, FocusView::Local);
    assert_eq!(FocusView::Peer(id), FocusView::Peer(id));
}
