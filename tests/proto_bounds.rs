//! Bukti "batas sebelum alokasi" (K-2, F-18): decoder menolak prefiks jumlah/panjang
//! palsu SEBELUM memori dipesan. Diukur dengan pengalokasi penghitung per-thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use tetituts::proto::*;

struct Counting;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCATED.try_with(|c| c.set(c.get() + l.size()));
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCATED.try_with(|c| c.set(c.get() + l.size()));
        System.alloc_zeroed(l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let _ = ALLOCATED.try_with(|c| c.set(c.get() + new));
        System.realloc(p, l, new)
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Byte teralokasi (kumulatif) oleh `f` di thread ini.
fn measure<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let before = ALLOCATED.with(|c| c.get());
    let r = f();
    (r, ALLOCATED.with(|c| c.get()) - before)
}

/// Ambang: jauh di bawah prealokasi serde (sampai 1 MiB); cukup untuk objek galat.
const THRESHOLD: usize = 4096;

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

/// `prefix` (indeks varian + bidang sebelumnya), prefiks jumlah `n`, lalu `pad` byte nol.
fn forged(prefix: &[u8], n: u64, pad: usize) -> Vec<u8> {
    let mut b = prefix.to_vec();
    varint(n, &mut b);
    b.resize(b.len() + pad, 0);
    b
}

fn assert_rejected_cheaply(label: &str, bytes: &[u8]) {
    // pemanasan agar alokasi malas (thread-local, dsb.) tidak terhitung
    let _ = decode(bytes);
    let (r, used) = measure(|| decode(bytes));
    assert!(r.is_err(), "{label}: must be rejected");
    assert!(
        used < THRESHOLD,
        "{label}: allocated {used} bytes (limit {THRESHOLD}) len={} err={:?}",
        bytes.len(),
        r
    );
}

/// Galat yang dihasilkan pemeriksaan batas `proto::bounded` (`de::Error::invalid_length`).
/// postcard 1.2.0 (terkunci di Cargo.lock) memetakan setiap galat serde kustom ke
/// `Error::SerdeDeCustom` dan membuang teksnya ("... at most N"), sehingga yang tersisa
/// hanya teks tampilan varian itu. Byte sisa ("trailing bytes") dan data terpotong
/// ("Hit the end of buffer") menghasilkan teks lain.
const LIMIT_ERR: &str = "decode: Serde Deserialization Error";

/// Seperti `assert_rejected_cheaply`, tetapi galat HARUS berasal dari pemeriksaan batas
/// `proto::bounded`, bukan dari EOF/byte sisa. Pad (nol atau 'a') terdekode sah sebagai
/// elemen/teks, jadi tanpa `bounded` decode berjalan sampai habis lalu ditolak karena byte
/// sisa (dibuktikan oleh kasus kontrol `assert_rejected_by_trailing` tepat di batas), dan
/// asersi ini gagal.
fn assert_rejected_by_limit(label: &str, bytes: &[u8]) {
    assert_rejected_cheaply(label, bytes);
    let err = decode(bytes).unwrap_err().to_string();
    assert_eq!(
        err, LIMIT_ERR,
        "{label}: rejected for the wrong reason (expected length-limit error)"
    );
}

/// Kontrol: jumlah TEPAT di batas dengan pad yang sama lolos pemeriksaan batas dan baru
/// ditolak karena byte sisa. Membuktikan bahwa pad terdekode sah, sehingga pada kasus
/// batas+1 satu-satunya pembeda adalah pemeriksaan `bounded`.
fn assert_rejected_by_trailing(label: &str, bytes: &[u8]) {
    let err = decode(bytes).unwrap_err().to_string();
    assert!(
        err.ends_with("trailing bytes"),
        "{label}: control case should fail only on trailing bytes: {err}"
    );
}

const PAD: usize = 1_000_000; // sisa byte cukup untuk memicu prealokasi serde

#[test]
fn roster_count_just_over_limit_no_alloc() {
    // Roster = varian 3
    assert_rejected_by_limit("roster 65", &forged(&[3], MAX_ROSTER as u64 + 1, PAD));
    assert_rejected_by_limit("roster 1000", &forged(&[3], 1000, PAD));
    assert_rejected_by_trailing("roster 64", &forged(&[3], MAX_ROSTER as u64, PAD));
}

#[test]
fn hello_monitors_over_limit_no_alloc() {
    // Hello: varian 0, version(2), name "" (0), os(0), caps(0), controller(0), lalu monitors
    assert_rejected_by_limit(
        "monitors 33",
        &forged(&[0, 2, 0, 0, 0, 0], MAX_MONITORS as u64 + 1, PAD),
    );
    assert_rejected_by_limit("monitors 20000", &forged(&[0, 2, 0, 0, 0, 0], 20_000, PAD));
    assert_rejected_by_trailing(
        "monitors 32",
        &forged(&[0, 2, 0, 0, 0, 0], MAX_MONITORS as u64, PAD),
    );
}

#[test]
fn identify_labels_over_limit_no_alloc() {
    // Identify = varian 10, secs
    assert_rejected_by_limit("identify 33", &forged(&[10, 1], 33, PAD));
    // Jumlah besar dengan sisa byte >= jumlah terklaim: tanpa batas, serde memprealokasi
    // min(n, 1 MiB / 4 B) elemen (~1 MiB) jauh di atas THRESHOLD, jadi kasus ini gagal
    // bila `bounded::identify_labels` dihapus. (33 saja tak cukup: ~132 B.)
    assert_rejected_by_limit("identify 300000", &forged(&[10, 1], 300_000, PAD));
    assert_rejected_by_limit("identify 20000", &forged(&[10, 1], 20_000, PAD));
    assert_rejected_by_trailing("identify 32", &forged(&[10, 1], 32, PAD));
}

#[test]
fn transfer_offer_collections_over_limit_no_alloc() {
    // TransferOffer = 17: offer(16) origin.id(32) origin.name(len 0) dest(32) purpose(0)
    let mut prefix = vec![17u8];
    prefix.extend_from_slice(&[0; 16]);
    prefix.extend_from_slice(&[0; 32]);
    prefix.push(0);
    prefix.extend_from_slice(&[0; 32]);
    prefix.push(0);
    assert_rejected_by_limit(
        "entries 10001",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64 + 1, PAD),
    );
    // entries = 0, lalu hashes 10001 dengan 400 KB sisa
    let mut p2 = prefix.clone();
    p2.push(0);
    assert_rejected_by_limit(
        "hashes 10001",
        &forged(&p2, MAX_TRANSFER_ENTRIES as u64 + 1, PAD),
    );
    assert_rejected_by_trailing(
        "entries 10000",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64, PAD),
    );
    assert_rejected_by_trailing(
        "hashes 10000",
        &forged(&p2, MAX_TRANSFER_ENTRIES as u64, PAD),
    );
}

#[test]
fn transfer_done_over_limit_no_alloc() {
    // TransferDone = 21: offer(16)
    let mut prefix = vec![21u8];
    prefix.extend_from_slice(&[0; 16]);
    assert_rejected_by_limit(
        "done 10001",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64 + 1, PAD),
    );
    assert_rejected_by_trailing(
        "done 10000",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64, PAD),
    );
}

#[test]
fn layout_sync_over_limit_no_alloc() {
    // LayoutSync = 24: revision(0), updated_at_ms(0), origin(32), auto(0)
    let mut prefix = vec![24u8, 0, 0];
    prefix.extend_from_slice(&[0; 32]);
    prefix.push(0);
    assert_rejected_by_limit(
        "layout devices +1",
        &forged(&prefix, MAX_LAYOUT_DEVICES as u64 + 1, PAD),
    );
    assert_rejected_by_trailing(
        "layout devices max",
        &forged(&prefix, MAX_LAYOUT_DEVICES as u64, PAD),
    );
    // devices=0, unplaced=0, lalu unplaced_monitors
    let mut p_um = prefix.clone();
    p_um.push(0);
    p_um.push(0);
    assert_rejected_by_limit(
        "layout unplaced_monitors +1",
        &forged(&p_um, MAX_LAYOUT_UNPLACED_MONITORS as u64 + 1, PAD),
    );
    assert_rejected_by_trailing(
        "layout unplaced_monitors max",
        &forged(&p_um, MAX_LAYOUT_UNPLACED_MONITORS as u64, PAD),
    );
}

#[test]
fn huge_fake_counts_no_alloc() {
    for n in [u32::MAX as u64, u64::MAX >> 1, 1 << 40] {
        assert_rejected_cheaply("roster huge", &forged(&[3], n, PAD));
        assert_rejected_cheaply("roster huge, no pad", &forged(&[3], n, 0));
        let mut prefix = vec![21u8];
        prefix.extend_from_slice(&[0; 16]);
        assert_rejected_cheaply("done huge", &forged(&prefix, n, PAD));
    }
}

#[test]
fn string_lengths_over_limit_no_alloc() {
    // ClipData = 13: version(0), teks len 1 MiB + 1 dengan sisa byte cukup
    let b = {
        let mut b = vec![13u8, 0];
        varint(MAX_CLIP_TEXT_BYTES as u64 + 1, &mut b);
        b.resize(b.len() + MAX_CLIP_TEXT_BYTES + 1, b'a');
        b
    };
    assert_rejected_by_limit("clip text +1", &b);
    // Hello.name 64 lalu nol: tanpa batas, nama terdekode dan bidang berikutnya (os, caps,
    // ...) terdekode sah dari nol sampai byte sisa; pad 'a' akan memicu galat varian kustom.
    let name = |n: usize| {
        let mut b = vec![0u8, 2];
        varint(n as u64, &mut b);
        b.resize(b.len() + n, b'a');
        b.resize(b.len() + 100_000, 0);
        b
    };
    assert_rejected_by_limit("name 64", &name(64));
    assert_rejected_by_trailing("name 63", &name(63));
    // panjang string palsu u32::MAX
    assert_rejected_cheaply("name huge", &forged(&[0, 2], u32::MAX as u64, 100));
}

#[test]
fn part_reader_does_not_allocate_claimed_total() {
    let mut r = PartReader::new();
    let mut f = Vec::new();
    f.extend_from_slice(&1u32.to_be_bytes());
    f.extend_from_slice(&0u32.to_be_bytes());
    f.extend_from_slice(&(MAX_MSG_BYTES as u32).to_be_bytes());
    f.extend_from_slice(b"x");
    let (res, used) = measure(|| r.push(&f));
    assert!(res.unwrap().is_none());
    assert!(used < THRESHOLD, "allocated {used}");
    // total di atas batas ditolak tanpa alokasi
    let mut bad = f.clone();
    bad[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    bad[0..4].copy_from_slice(&2u32.to_be_bytes());
    let (res, used) = measure(|| r.push(&bad));
    assert!(res.is_err());
    assert!(used < THRESHOLD, "allocated {used}");
}

#[test]
fn control_valid_decode_allocates_proportionally() {
    // Kontrol: pengukur memang bekerja (decode valid besar > ambang).
    let m = Message::Roster {
        peers: (0..MAX_ROSTER)
            .map(|i| RosterEntry {
                id: [i as u8; 32],
                name: "x".repeat(60),
                files_receive: true,
                receive_label: "y".repeat(60),
            })
            .collect(),
    };
    let bytes = encode(&m);
    let (r, used) = measure(|| decode(&bytes));
    assert_eq!(r.unwrap(), m);
    assert!(used > THRESHOLD);
}

// ------------------------------------------------ Message::validate (K-D2, M-5)

use std::io::ErrorKind;

fn mon(id_len: usize) -> MonitorInfo {
    MonitorInfo {
        id: "m".repeat(id_len),
        x: 0,
        y: 0,
        w: 1,
        h: 1,
        scale_milli: 1000,
        primary: false,
    }
}

fn origin(name_len: usize) -> Origin {
    Origin {
        id: [1; 32],
        name: "o".repeat(name_len),
    }
}

fn hello(name: usize, monitors: usize, mon_id: usize, label: usize) -> Message {
    Message::Hello {
        version: PROTO_VERSION,
        name: "n".repeat(name),
        os: Os::Linux,
        caps: Caps::empty(),
        controller: false,
        monitors: (0..monitors).map(|_| mon(mon_id)).collect(),
        perms: Perms::default(),
        receive_label: "l".repeat(label),
    }
}

fn roster_entry(name: usize, label: usize) -> RosterEntry {
    RosterEntry {
        id: [2; 32],
        name: "a".repeat(name),
        files_receive: false,
        receive_label: "b".repeat(label),
    }
}

fn entry(path: usize) -> EntryWire {
    EntryWire {
        path: "p".repeat(path),
        kind: EntryKindWire::File,
        size: 1,
    }
}

fn offer(name: usize, entries: usize, path: usize, hashes: usize) -> Message {
    Message::TransferOffer {
        offer: [3; 16],
        origin: origin(name),
        destination: [4; 32],
        purpose: Purpose::Drop,
        entries: (0..entries).map(|_| entry(path)).collect(),
        hashes: vec![[0u8; 32]; hashes],
    }
}

fn done(n: usize, renamed: usize) -> Message {
    Message::TransferDone {
        offer: [5; 16],
        entries: (0..n)
            .map(|i| {
                (
                    i as u32,
                    EntryOutcome::Published {
                        renamed: Some("r".repeat(renamed)),
                    },
                )
            })
            .collect(),
    }
}

/// (nama bidang, pembangun(d)): d = 0 tepat di batas, d = 1 batas + 1.
type Case = (&'static str, Box<dyn Fn(usize) -> Message>);

fn cases() -> Vec<Case> {
    let c = |l: &'static str, f: Box<dyn Fn(usize) -> Message>| (l, f);
    vec![
        c(
            "Hello.name",
            Box::new(|d| hello(MAX_NAME_BYTES + d, 0, 1, 1)),
        ),
        c(
            "Hello.receive_label",
            Box::new(|d| hello(1, 0, 1, MAX_LABEL_BYTES + d)),
        ),
        c(
            "Hello.monitors",
            Box::new(|d| hello(1, MAX_MONITORS + d, 1, 1)),
        ),
        c(
            "Hello.monitors.id",
            Box::new(|d| hello(1, 1, MAX_MONITOR_ID_BYTES + d, 1)),
        ),
        c(
            "MonitorsChanged.monitors",
            Box::new(|d| Message::MonitorsChanged {
                monitors: (0..MAX_MONITORS + d).map(|_| mon(1)).collect(),
            }),
        ),
        c(
            "MonitorsChanged.monitors.id",
            Box::new(|d| Message::MonitorsChanged {
                monitors: vec![mon(MAX_MONITOR_ID_BYTES + d)],
            }),
        ),
        c(
            "Roster.peers",
            Box::new(|d| Message::Roster {
                peers: (0..MAX_ROSTER + d).map(|_| roster_entry(1, 1)).collect(),
            }),
        ),
        c(
            "Roster.peers.name",
            Box::new(|d| Message::Roster {
                peers: vec![roster_entry(MAX_NAME_BYTES + d, 1)],
            }),
        ),
        c(
            "Roster.peers.receive_label",
            Box::new(|d| Message::Roster {
                peers: vec![roster_entry(1, MAX_LABEL_BYTES + d)],
            }),
        ),
        c(
            "Identify.labels",
            Box::new(|d| Message::Identify {
                secs: 1,
                labels: vec![(0, 1); MAX_IDENTIFY_LABELS + d],
            }),
        ),
        c(
            "ClipData.text",
            Box::new(|d| Message::ClipData {
                version: 1,
                text: "t".repeat(MAX_CLIP_TEXT_BYTES + d),
            }),
        ),
        c(
            "ClipOffer.origin.name",
            Box::new(|d| Message::ClipOffer {
                version: 1,
                origin: origin(MAX_NAME_BYTES + d),
                explicit: false,
                payload: ClipPayload::Files { offer: [0; 16] },
            }),
        ),
        c(
            "ClipOffer.payload.text",
            Box::new(|d| Message::ClipOffer {
                version: 1,
                origin: origin(1),
                explicit: false,
                payload: ClipPayload::Text("t".repeat(MAX_CLIP_TEXT_BYTES + d)),
            }),
        ),
        c(
            "TransferOffer.origin.name",
            Box::new(|d| offer(MAX_NAME_BYTES + d, 0, 1, 0)),
        ),
        c(
            "TransferOffer.entries",
            Box::new(|d| offer(1, MAX_TRANSFER_ENTRIES + d, 1, 0)),
        ),
        c(
            "TransferOffer.entries.path",
            Box::new(|d| offer(1, 1, MAX_ENTRY_PATH_BYTES + d, 0)),
        ),
        c(
            "TransferOffer.hashes",
            Box::new(|d| offer(1, 0, 1, MAX_TRANSFER_ENTRIES + d)),
        ),
        c(
            "TransferDone.entries",
            Box::new(|d| done(MAX_TRANSFER_ENTRIES + d, 0)),
        ),
        c(
            "TransferDone.entries.renamed",
            Box::new(|d| done(1, MAX_RENAMED_BYTES + d)),
        ),
        c(
            "LayoutSync.devices",
            Box::new(|d| Message::LayoutSync {
                revision: 1,
                updated_at_ms: 1,
                origin: [1; 32],
                auto: false,
                devices: (0..MAX_LAYOUT_DEVICES + d)
                    .map(|_| LayoutDeviceWire {
                        device: [1; 32],
                        x: 0,
                        y: 0,
                        monitors: Vec::new(),
                    })
                    .collect(),
                unplaced: Vec::new(),
                unplaced_monitors: Vec::new(),
            }),
        ),
        c(
            "LayoutSync.devices.monitors",
            Box::new(|d| Message::LayoutSync {
                revision: 1,
                updated_at_ms: 1,
                origin: [1; 32],
                auto: false,
                devices: vec![LayoutDeviceWire {
                    device: [1; 32],
                    x: 0,
                    y: 0,
                    monitors: (0..MAX_MONITORS + d)
                        .map(|_| LayoutMonitorWire {
                            id: "m".into(),
                            x: 0,
                            y: 0,
                            w: 1,
                            h: 1,
                        })
                        .collect(),
                }],
                unplaced: Vec::new(),
                unplaced_monitors: Vec::new(),
            }),
        ),
        c(
            "LayoutSync.devices.monitors.id",
            Box::new(|d| Message::LayoutSync {
                revision: 1,
                updated_at_ms: 1,
                origin: [1; 32],
                auto: false,
                devices: vec![LayoutDeviceWire {
                    device: [1; 32],
                    x: 0,
                    y: 0,
                    monitors: vec![LayoutMonitorWire {
                        id: "m".repeat(MAX_MONITOR_ID_BYTES + d),
                        x: 0,
                        y: 0,
                        w: 1,
                        h: 1,
                    }],
                }],
                unplaced: Vec::new(),
                unplaced_monitors: Vec::new(),
            }),
        ),
        c(
            "LayoutSync.unplaced",
            Box::new(|d| Message::LayoutSync {
                revision: 1,
                updated_at_ms: 1,
                origin: [1; 32],
                auto: false,
                devices: Vec::new(),
                unplaced: vec![[2; 32]; MAX_LAYOUT_DEVICES + d],
                unplaced_monitors: Vec::new(),
            }),
        ),
        c(
            "LayoutSync.unplaced_monitors",
            Box::new(|d| Message::LayoutSync {
                revision: 1,
                updated_at_ms: 1,
                origin: [1; 32],
                auto: false,
                devices: Vec::new(),
                unplaced: Vec::new(),
                unplaced_monitors: (0..MAX_LAYOUT_UNPLACED_MONITORS + d)
                    .map(|_| UnplacedMonitorWire {
                        device: [2; 32],
                        id: "u".into(),
                    })
                    .collect(),
            }),
        ),
        c(
            "LayoutSync.unplaced_monitors.id",
            Box::new(|d| Message::LayoutSync {
                revision: 1,
                updated_at_ms: 1,
                origin: [1; 32],
                auto: false,
                devices: Vec::new(),
                unplaced: Vec::new(),
                unplaced_monitors: vec![UnplacedMonitorWire {
                    device: [2; 32],
                    id: "u".repeat(MAX_MONITOR_ID_BYTES + d),
                }],
            }),
        ),
    ]
}

/// Konsistensi validate <-> decoder untuk tiap bidang berbatas: tepat di batas
/// lolos validate DAN decode(encode); batas + 1 ditolak validate (`InvalidInput`)
/// DAN decoder.
#[test]
fn validate_matches_decoder_for_every_bounded_field() {
    for (label, build) in cases() {
        let at = build(0);
        at.validate()
            .unwrap_or_else(|e| panic!("{label}: at-limit rejected by validate: {e}"));
        assert_eq!(
            decode(&encode(&at)).unwrap(),
            at,
            "{label}: at-limit decode"
        );

        let over = build(1);
        let e = over
            .validate()
            .expect_err(&format!("{label}: over-limit accepted by validate"));
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{label}");
        assert!(
            decode(&encode(&over)).is_err(),
            "{label}: decoder accepted what validate rejects"
        );
    }
}

#[test]
fn encoders_reject_over_limit_before_sending() {
    // Hello dengan nama > batas: encode_msg_frame menolak (InvalidInput).
    let bad = hello(MAX_NAME_BYTES + 1, 0, 1, 1);
    let e = encode_msg_frame(&bad).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // tepat di batas: diterima, lolos decode_msg_frame
    let ok = hello(
        MAX_NAME_BYTES,
        MAX_MONITORS,
        MAX_MONITOR_ID_BYTES,
        MAX_LABEL_BYTES,
    );
    // 32 monitor x 64 byte id melebihi 16 KiB? tidak: ~2.5 KiB.
    let frame = encode_msg_frame(&ok).unwrap();
    assert_eq!(decode_msg_frame(&frame).unwrap(), ok);

    // PartWriter: varian Part dengan bidang berlebih ditolak (InvalidInput).
    for m in [
        Message::ClipData {
            version: 1,
            text: "t".repeat(MAX_CLIP_TEXT_BYTES + 1),
        },
        offer(1, 1, MAX_ENTRY_PATH_BYTES + 1, 0),
        offer(1, 0, 1, MAX_TRANSFER_ENTRIES + 1),
        done(1, MAX_RENAMED_BYTES + 1),
        Message::Roster {
            peers: vec![roster_entry(MAX_NAME_BYTES + 1, 1)],
        },
    ] {
        let e = PartWriter::new(1, &m).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{e}");
    }
    let good = Message::ClipData {
        version: 1,
        text: "t".repeat(MAX_CLIP_TEXT_BYTES),
    };
    assert!(PartWriter::with_chunk(1, &good, MAX_PART_BYTES).is_ok());
    // Clip* pada encode_msg_frame
    let clip = Message::ClipOffer {
        version: 1,
        origin: origin(MAX_NAME_BYTES + 1),
        explicit: false,
        payload: ClipPayload::Files { offer: [0; 16] },
    };
    assert_eq!(
        encode_msg_frame(&clip).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

// ------------------------------------------------ transfer_done_bounded (K-D1)

fn entries_with(n: usize, renamed: usize) -> Vec<(u32, EntryOutcome)> {
    match done(n, renamed) {
        Message::TransferDone { entries, .. } => entries,
        _ => unreachable!(),
    }
}

#[test]
fn transfer_done_bounded_small_case_unchanged() {
    for entries in [
        vec![],
        entries_with(3, 10),
        vec![
            (0, EntryOutcome::Skipped),
            (1, EntryOutcome::Failed),
            (u32::MAX, EntryOutcome::Published { renamed: None }),
        ],
    ] {
        let m = transfer_done_bounded([7; 16], entries.clone());
        assert_eq!(
            m,
            Message::TransferDone {
                offer: [7; 16],
                entries
            }
        );
    }
}

#[test]
fn transfer_done_bounded_worst_case_fits_everywhere() {
    let entries: Vec<_> = (0..MAX_TRANSFER_ENTRIES)
        .map(|_| {
            (
                u32::MAX,
                EntryOutcome::Published {
                    renamed: Some("r".repeat(MAX_RENAMED_BYTES)),
                },
            )
        })
        .collect();
    let raw = Message::TransferDone {
        offer: [9; 16],
        entries: entries.clone(),
    };
    assert!(
        encode(&raw).len() > MAX_MSG_BYTES,
        "premis: mentah melebihi batas"
    );

    let m = transfer_done_bounded([9; 16], entries);
    let bytes = encode(&m);
    assert!(bytes.len() <= MAX_MSG_BYTES);
    m.validate().unwrap();
    // terlalu besar untuk frame Msg inline (16 KiB), sah lewat Part
    assert!(encode_msg_frame(&m).is_err());
    let frames: Vec<_> = PartWriter::new(1, &m).unwrap().collect();
    let mut r = PartReader::new();
    let mut got = None;
    for f in &frames {
        got = r.push(f).unwrap();
    }
    assert_eq!(got.unwrap(), m);
    assert_eq!(decode(&bytes).unwrap(), m);

    // entri awal mempertahankan renamed, belakang dibuang; yang dibuang minimal
    // (menambah kembali satu renamed pada entri tepat sebelum batas melampaui).
    let Message::TransferDone { entries: out, .. } = &m else {
        unreachable!()
    };
    assert_eq!(out.len(), MAX_TRANSFER_ENTRIES);
    let first_none = out
        .iter()
        .position(|(_, o)| matches!(o, EntryOutcome::Published { renamed: None }))
        .expect("sebagian renamed harus dibuang");
    assert!(first_none > 0, "entri awal mempertahankan renamed");
    assert!(out[..first_none]
        .iter()
        .all(|(_, o)| matches!(o, EntryOutcome::Published { renamed: Some(_) })));
    assert!(out[first_none..]
        .iter()
        .all(|(_, o)| matches!(o, EntryOutcome::Published { renamed: None })));
    // minimal: mengembalikan renamed entri first_none-1+1 (yang terakhir dibuang)
    // membuat pesan melebihi batas.
    let mut again = out.clone();
    again[first_none] = (
        u32::MAX,
        EntryOutcome::Published {
            renamed: Some("r".repeat(MAX_RENAMED_BYTES)),
        },
    );
    assert!(
        encode(&Message::TransferDone {
            offer: [9; 16],
            entries: again
        })
        .len()
            > MAX_MSG_BYTES
    );
}

#[test]
fn transfer_done_bounded_only_strips_when_needed_and_keeps_other_variants() {
    // Campuran dengan Skipped/Failed di belakang: renamed dibuang dari Published
    // terakhir yang punya renamed; Skipped/Failed tetap.
    let mut entries = entries_with(MAX_TRANSFER_ENTRIES - 2, MAX_RENAMED_BYTES);
    entries.push((1, EntryOutcome::Skipped));
    entries.push((2, EntryOutcome::Failed));
    let m = transfer_done_bounded([1; 16], entries);
    assert!(encode(&m).len() <= MAX_MSG_BYTES);
    let Message::TransferDone { entries: out, .. } = m else {
        unreachable!()
    };
    assert_eq!(out[out.len() - 2].1, EntryOutcome::Skipped);
    assert_eq!(out[out.len() - 1].1, EntryOutcome::Failed);
}
