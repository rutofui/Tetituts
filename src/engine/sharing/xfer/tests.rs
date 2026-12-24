use super::channel::bytes_before;
use super::jobs::{classify_receive, Job};
use super::recovery::{read_book, sweep_batch, valid_rel};
use super::test_support::*;
use super::workers::{build_nfc, check_free_space};
use super::*;
use crate::engine::api::HookCtx;
use crate::proto::{EntryKindWire, RejectReason};
use crate::testkit::net::tcp_connection_pair;
use crate::testkit::TempDir;
use crate::transfer_manifest::{self, EntryKind, ManifestEntry};
use crate::transfer_storage::{prepare_receive_dir, PublishOutcome};
use sha2::{Digest, Sha256};
use std::any::Any;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;

const ME: DeviceId = [1; 32];
const P: DeviceId = [2; 32];
const Q: DeviceId = [3; 32];

/// cek ruang disk sebelum menerima -> `StorageFull` (dipetakan ke `no_space`).
#[test]
fn ws4_k2_cancelled_worker_keeps_slot_until_return() {
    let dir = TempDir::new("k2-worker-slot");
    let file = dir.path().join("item");
    std::fs::write(&file, b"item").unwrap();
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    h.inline = false;
    let mut x = part(dir.path());
    x.limits.max_concurrent_transfers = 1;
    up(&mut x, &mut h, P);
    let first = [15; 16];
    let next = [16; 16];
    assert!(x.send_via(
        &mut HookCtx::new(&mut h),
        P,
        first,
        P,
        vec![file.clone()],
        Purpose::Clipboard
    ));
    x.cancel_clip(&mut HookCtx::new(&mut h), first);
    assert!(x.send_via(
        &mut HookCtx::new(&mut h),
        P,
        next,
        P,
        vec![file],
        Purpose::Clipboard
    ));
    assert_eq!(h.held.len(), 1);
    assert_eq!(x.manifest_queue.len(), 1);
    let tx = JobTx::new(h.jobs_tx.clone(), Arc::new(|| {}));
    let (_, old) = h.held.remove(0);
    old(tx.clone());
    pump(&mut x, &mut h);
    assert_eq!(h.held.len(), 1);
    let (_, new) = h.held.remove(0);
    new(tx);
    pump(&mut x, &mut h);
    assert!(x.workers.is_empty());
    assert!(h
        .sent
        .iter()
        .any(|(_, m)| matches!(m,Message::TransferOffer {offer,..} if *offer==next)));
    assert!(!h
        .sent
        .iter()
        .any(|(_, m)| matches!(m,Message::TransferOffer {offer,..} if *offer==first)));
}

#[test]
fn reservations_follow_the_volume_when_the_receive_folder_changes() {
    use super::workers::volume_need;
    let root = tempfile::tempdir().unwrap();
    let other = root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let volume = crate::transfer_storage::receive_volume(root.path()).unwrap();
    assert_eq!(
        crate::transfer_storage::receive_volume(&other).unwrap(),
        volume
    );
    assert_eq!(volume_need(root.path(), 10, &[(other, 20)]), 30);
    let missing = root.path().join("removed");
    assert_eq!(
        volume_need(root.path(), 1, &[(missing, u64::MAX)]),
        u64::MAX
    );
    assert_eq!(volume_need(root.path(), 10, &[]), 10);
}

#[test]
fn free_space_check_rejects_offers_larger_than_the_disk() {
    let dir = TempDir::new("ruang");
    check_free_space(dir.path(), 1).expect("1 byte muat");
    let err = check_free_space(dir.path(), u64::MAX).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::StorageFull);
    // ENOSPC saat menulis juga `no_space`, bukan `io`.
    assert!(matches!(
        classify_receive(&err),
        DataFailure::Fatal(w) if w == "no_space"
    ));
}

fn part(dir: &std::path::Path) -> XferPart {
    let settings = Settings::secure_defaults("saya", 1, dir.to_path_buf());
    let cfg = EngineConfig::new("saya", 1, "uji", dir.to_path_buf(), dir.join("cache"));
    XferPart::new(ME, &cfg, &settings)
}

fn perms_for(h: &MockHost, p: DeviceId) -> Perms {
    h.peers[&p].perms
}

fn up(x: &mut XferPart, h: &mut MockHost, p: DeviceId) {
    let gen = h.peers[&p].gen;
    let perms = perms_for(h, p);
    let mut cx = HookCtx::new(h);
    x.session(&mut cx, p, gen, perms, false);
}

fn pump(x: &mut XferPart, h: &mut MockHost) {
    for job in h.drain_jobs() {
        let mut cx = HookCtx::new(h);
        assert!(x.on_job(&mut cx, job).is_ok());
    }
}

/// Tawaran keluar ke `P` sampai `TransferOffer` terkirim (fase Offered).
fn offered(dir: &std::path::Path) -> (XferPart, MockHost, OfferId, PathBuf) {
    let file = dir.join("data.bin");
    std::fs::write(&file, vec![9u8; 4096]).unwrap();
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(dir);
    up(&mut x, &mut h, P);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_command(
            &mut cx,
            &EngineCommand::SendFiles {
                peer: P,
                paths: vec![file.clone()],
            },
        );
    }
    pump(&mut x, &mut h);
    let offer = h
        .sent
        .iter()
        .find_map(|(_, m)| match m {
            Message::TransferOffer { offer, .. } => Some(*offer),
            _ => None,
        })
        .expect("TransferOffer terkirim");
    (x, h, offer, file)
}

#[test]
fn cancelled_drag_releases_only_an_unsent_placement_on_its_original_session() {
    let tmp = TempDir::new("drag-cancel");
    let file = tmp.path().join("file.txt");
    std::fs::write(&file, b"draft").unwrap();
    for (sent, reconnected) in [(false, false), (true, false), (false, true)] {
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = [7; 16];
        assert!(x.send_via(
            &mut HookCtx::new(&mut h),
            P,
            offer,
            P,
            vec![file.clone()],
            Purpose::Drag,
        ));
        if sent {
            pump(&mut x, &mut h);
            assert!(h.sent.iter().any(|(_, msg)| matches!(
                msg,
                Message::TransferOffer { offer: id, .. } if *id == offer
            )));
        }
        if reconnected {
            h.reconnect(P, 2);
        }
        x.on_command(
            &mut HookCtx::new(&mut h),
            &EngineCommand::CancelTransfer { offer },
        );
        pump(&mut x, &mut h);
        let released = h
            .sent
            .iter()
            .filter(|(peer, msg)| {
                *peer == P
                    && matches!(
                        msg,
                        Message::FolderDrag {
                            offer: id,
                            event: crate::proto::FolderGesture::Cancel,
                        } if *id == offer
                    )
            })
            .count();
        assert_eq!(released, usize::from(!sent && !reconnected));
    }
}

#[test]
fn an_unsent_offer_never_announces_waiting_for_the_recipient() {
    let tmp = TempDir::new("xfer-offer-rejected");
    let file = tmp.path().join("file.txt");
    std::fs::write(&file, b"data").unwrap();
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = x
        .send_files(&mut HookCtx::new(&mut h), P, vec![file])
        .unwrap();
    assert_eq!(state_of(&x, offer), TransferState::Preparing);
    // The link closes after manifest creation but before its offer can be enqueued.
    h.peers.remove(&P);
    pump(&mut x, &mut h);
    assert!(h.sent.is_empty());
    assert_eq!(
        state_of(&x, offer),
        TransferState::Failed {
            why: "offer_not_sent".into()
        }
    );
    assert!(!h.emitted.iter().any(|ev| matches!(
        ev,
        EngineEvent::Transfer {
            state: TransferState::Offered,
            ..
        }
    )));
    assert_eq!(x.mgr.active_count(), 0);
    assert!(!x.run.contains_key(&offer));
}

fn data_conn() -> Connection {
    // Koneksi apa pun cukup: validasi M-2 terjadi sebelum bind dan `conn` dijatuhkan
    // pada penolakan.
    tcp_connection_pair().unwrap().0
}

#[test]
fn reject_unknown_owner_reused_direction() {
    let tmp = TempDir::new("xfer-m2");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.add_peer(Q, 1, false);
    h.inline = false;

    // unknown
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, [0xEE; 16], data_conn());
    }
    assert!(x.events.contains(&"reject_unknown"));
    assert!(h.held.is_empty());

    // owner: peer ketiga mencoba tawaran milik P
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, Q, offer, data_conn());
    }
    assert!(x.events.contains(&"reject_owner"));
    assert!(h.held.is_empty());

    // direction: sisi ini pembuka untuk P (punya dialer)
    h.peers.get_mut(&P).unwrap().dialer = true;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert!(x.events.contains(&"reject_direction"));
    assert!(h.held.is_empty());
    h.peers.get_mut(&P).unwrap().dialer = false;

    // diterima sekali, kedua ditolak (sekali pakai)
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert_eq!(h.held.len(), 1);
    assert_eq!(x.binds, 1);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert!(x.events.contains(&"reject_reused"));
    assert_eq!(h.held.len(), 1);
}

#[test]
fn bind_full_menutup_tanpa_menandai_tawaran_terpakai() {
    let tmp = TempDir::new("xfer-bindfull");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.inline = false;
    x.binds = MAX_BINDS; // 8 bind serentak sedang berjalan
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert!(x.events.contains(&"bind_full"));
    assert!(h.held.is_empty(), "bind ke-9 tidak boleh membuat pekerja");
    assert_eq!(x.binds, MAX_BINDS);
    // Tawaran tidak terpakai: setelah satu bind selesai, koneksi berikutnya sah.
    x.binds = MAX_BINDS - 1;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert_eq!(h.held.len(), 1);
    assert!(!x.events.contains(&"reject_reused"));
}

#[test]
fn hasil_job_generasi_lama_ditolak() {
    let tmp = TempDir::new("xfer-stale");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    // Jawaban diterima: StartSend, pembuka (dialer) men-dial -> hasil ditahan.
    h.peers.get_mut(&P).unwrap().dialer = true;
    h.inline = false;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(
            &mut cx,
            P,
            &Message::TransferAnswer {
                offer,
                accept: true,
                resume: Some((0, 0)),
                why: None,
            },
            false,
        );
    }
    assert!(h.held.iter().any(|(n, _)| n == "xfer-dial"));
    let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
    // Sesi tersambung ulang (generasi 2); hasil dial generasi 1 tiba terlambat.
    h.reconnect(P, 2);
    up(&mut x, &mut h, P);
    let conn = data_conn();
    let mut cx = HookCtx::new(&mut h);
    let job: Box<dyn Any + Send> = Box::new(Job::Dialed {
        offer,
        peer: P,
        gen: 1,
        attempt,
        res: Ok(conn),
    });
    assert!(x.on_job(&mut cx, job).is_ok());
    assert!(x.events.contains(&"stale_dialed"));
    assert!(x.run[&offer].legs[0].conn.is_none());
}

#[test]
fn nfc_nama_beraksen() {
    assert_eq!(nfc("e\u{301}"), "\u{e9}");
    assert_eq!(nfc("Cafe\u{301}.txt"), "Caf\u{e9}.txt");
    assert_eq!(nfc("n\u{303}o\u{308}"), "\u{f1}\u{f6}");
    assert_eq!(nfc("polos"), "polos");
    // tanda tanpa huruf dasar yang dikenal dibiarkan
    assert_eq!(nfc("x\u{301}"), "x\u{301}");
    // sudah NFC tidak berubah
    assert_eq!(nfc("\u{e9}"), "\u{e9}");
}

#[test]
fn nfc_covers_non_latin_names_and_canonical_order_without_compatibility_folding() {
    for (decomposed, expected) in [
        ("Ho\u{302}\u{300} so\u{31b}", "Hồ sơ"),
        ("a\u{302}\u{323}", "ậ"),
        ("\u{1112}\u{1161}\u{11ab}.txt", "한.txt"),
        ("カ\u{3099}ラス", "ガラス"),
        ("ω\u{301}", "ώ"),
        ("и\u{306}", "й"),
        ("① ㍍ ﬁ 🧑‍💻", "① ㍍ ﬁ 🧑‍💻"),
    ] {
        assert_eq!(nfc(decomposed), expected);
        assert_eq!(nfc(expected), expected);
    }
}

#[test]
fn equivalent_top_level_names_are_rejected_before_reading_file_content() {
    let tmp = TempDir::new("xfer-normalized-collision");
    let a = tmp.path().join("left").join("カ\u{3099}.txt");
    let b = tmp.path().join("right").join("ガ.txt");
    for path in [&a, &b] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"one").unwrap();
    }
    let mut bytes = 0;
    let result = super::workers::build_nfc_checked(
        &[a, b],
        &mut |_, n| {
            bytes += n;
            Ok(())
        },
        |_| panic!("names must be checked before hashing"),
    );
    assert_eq!(
        result.err().unwrap().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(bytes, 0);
}

#[test]
fn over_limit_batch_stops_before_hashing_even_the_small_first_file() {
    use crate::proto::RouteClass;
    use crate::transfer_mgr::FileLimitError;
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("small");
    let folder = tmp.path().join("folder");
    std::fs::write(&first, b"tiny").unwrap();
    std::fs::create_dir(&folder).unwrap();
    let file = std::fs::File::create(folder.join("large.txt")).unwrap();
    let limit = 5 * 1024 * 1024;
    file.set_len(limit + 1).unwrap();
    drop(file);
    let mut hashed = 0;
    let result = super::workers::build_nfc_checked(
        &[first, folder],
        &mut |_, bytes| {
            hashed += bytes;
            Ok(())
        },
        |manifest| {
            FileLimitError::check(manifest, RouteClass::Slow, limit + 1).unwrap();
            FileLimitError::check(manifest, RouteClass::Slow, limit)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::FileTooLarge, e))
        },
    );
    let error = result.err().unwrap();
    assert!(error.get_ref().unwrap().is::<FileLimitError>());
    assert!(error.to_string().contains("5 MiB per file"));
    assert!(error.to_string().contains("large.txt"));
    assert!(!error.to_string().contains(&*tmp.path().to_string_lossy()));
    assert_eq!(hashed, 0);
}

#[test]
fn manifest_pengirim_ternormalisasi_nfc_dan_sumber_tetap_terbuka() {
    let tmp = TempDir::new("xfer-nfc");
    let nfd = tmp.path().join("re\u{301}sume\u{301}.txt");
    std::fs::write(&nfd, b"isi").unwrap();
    let (manifest, hashes, source) = build_nfc(&[nfd]).unwrap();
    assert_eq!(manifest.entries()[0].path, "r\u{e9}sum\u{e9}.txt");
    assert_eq!(hashes.len(), 1);
    let mut buf = String::new();
    std::io::Read::read_to_string(&mut source.open(0).unwrap(), &mut buf).unwrap();
    assert_eq!(buf, "isi");
}

#[test]
fn why_selalu_kode_tabel() {
    assert_eq!(why_code("peer_gone"), "peer_gone");
    assert_eq!(why_code("Permission denied (os error 13)"), "io");
    // A standalone core checkout may omit the desktop. If it is present, the
    // status table must exist and cover exactly the codes exposed by the engine.
    let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("desktop/ui");
    if ui.is_dir() {
        let js = std::fs::read_to_string(ui.join("lib/transfer-status.js"))
            .expect("modul status transfer desktop");
        let body = js
            .split("const WHY = {")
            .nth(1)
            .and_then(|r| r.split("};").next())
            .expect("tabel WHY");
        let mut keys: Vec<&str> = body
            .lines()
            .filter_map(|l| l.trim().split_once(':').map(|(k, _)| k.trim()))
            .collect();
        let mut mine: Vec<&str> = WHY_CODES.to_vec();
        keys.sort_unstable();
        mine.sort_unstable();
        assert_eq!(keys, mine);
    }
    // Event Failed dari mgr dengan kode tak dikenal tidak bocor mentah.
    let ev = sanitize(EngineEvent::Transfer {
        offer: [0; 16],
        done: 0,
        total: 0,
        state: TransferState::Failed {
            why: "teks bebas".into(),
        },
    });
    assert!(matches!(
        ev,
        EngineEvent::Transfer { state: TransferState::Failed { why }, .. } if why == "io"
    ));
}

#[test]
fn hub_relay_meneruskan_tawaran_men_dial_dua_kaki_dan_gagal_bersih() {
    let tmp = TempDir::new("xfer-relay");
    let (b, c) = (P, Q);
    let mut h = MockHost::new();
    h.controller = true;
    h.add_peer(b, 1, true);
    h.add_peer(c, 1, true);
    h.peers.get_mut(&c).unwrap().perms.control = true;
    h.inline = false;
    let mut x = part(tmp.path());
    up(&mut x, &mut h, b);
    up(&mut x, &mut h, c);
    let offer = [0x77; 16];
    let offer_msg = Message::TransferOffer {
        offer,
        origin: Origin {
            id: b,
            name: "B".into(),
        },
        destination: c,
        purpose: Purpose::Drop,
        entries: vec![EntryWire {
            path: "r.bin".into(),
            kind: EntryKindWire::File,
            size: 10,
        }],
        hashes: vec![[1; 32]],
    };
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, b, &offer_msg, false);
    }
    assert!(
        h.sent
            .iter()
            .any(|(to, m)| *to == c && matches!(m, Message::TransferOffer { .. })),
        "hub harus meneruskan tawaran ke C"
    );
    let v = x.views();
    // B-2: origin relay di hub = asal sebenarnya (B), bukan None walau peer == B.
    assert!(v[0].relay && v[0].peer == b);
    assert_eq!(
        v[0].origin,
        Some(PeerName {
            device: b,
            name: "B".into()
        })
    );
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(
            &mut cx,
            c,
            &Message::TransferAnswer {
                offer,
                accept: true,
                resume: Some((0, 0)),
                why: None,
            },
            false,
        );
    }
    // Jawaban C diteruskan ke B dan kedua kaki di-dial (hub = pembuka untuk keduanya).
    assert!(h
        .sent
        .iter()
        .any(|(to, m)| *to == b && matches!(m, Message::TransferAnswer { accept: true, .. })));
    assert_eq!(h.held.iter().filter(|(n, _)| n == "xfer-dial").count(), 2);
    // Satu kaki gagal di-dial: relay gagal bersih (tanpa resume).
    let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
    let mut cx = HookCtx::new(&mut h);
    let job: Box<dyn Any + Send> = Box::new(Job::Dialed {
        offer,
        peer: b,
        gen: 1,
        attempt,
        res: Err(io::ErrorKind::NotConnected.into()),
    });
    assert!(x.on_job(&mut cx, job).is_ok());
    assert!(matches!(
        &x.views()[0].state,
        TransferState::Failed { why } if why == "relay_broken"
    ));
}

#[test]
fn izin_dicabut_saat_tertangguh_membatalkan_pada_sinkron_ulang() {
    let tmp = TempDir::new("xfer-revoke");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    {
        let mut cx = HookCtx::new(&mut h);
        x.peer_gone(&mut cx, P);
    }
    assert_eq!(
        x.views().iter().find(|v| v.offer == offer).unwrap().state,
        TransferState::Suspended
    );
    // Tersambung ulang dengan izin kirim dicabut: tawaran dibatalkan (`revoked`).
    h.reconnect(P, 2);
    h.peers.get_mut(&P).unwrap().perms.files_send = false;
    up(&mut x, &mut h, P);
    assert!(matches!(
        &x.views().iter().find(|v| v.offer == offer).unwrap().state,
        TransferState::Failed { why } if why == "revoked"
    ));
    assert!(!x.run.contains_key(&offer));
}

/// T5: `SetPerms` untuk peer TERPUTUS (Suspended) membatalkan seketika, tanpa
/// menunggu peer tersambung lagi.
#[test]
fn setperms_peer_terputus_membatalkan_yang_tertangguh() {
    let tmp = TempDir::new("xfer-revoke-off");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    let mut perms = perms_for(&h, P);
    {
        let mut cx = HookCtx::new(&mut h);
        x.peer_gone(&mut cx, P);
    }
    perms.files_send = false;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_command(&mut cx, &EngineCommand::SetPerms { peer: P, perms });
    }
    assert!(matches!(
        &x.views().iter().find(|v| v.offer == offer).unwrap().state,
        TransferState::Failed { why } if why == "revoked"
    ));
    assert!(!x.run.contains_key(&offer));
}

fn inbound_offer(offer: OfferId) -> Message {
    Message::TransferOffer {
        offer,
        origin: Origin {
            id: P,
            name: "P".into(),
        },
        destination: ME,
        purpose: Purpose::Drop,
        entries: vec![EntryWire {
            path: "f.bin".into(),
            kind: EntryKindWire::File,
            size: 10,
        }],
        hashes: vec![[3; 32]],
    }
}

#[test]
fn clipboard_approval_applies_only_to_the_expected_offer() {
    let tmp = TempDir::new("xfer-approval");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    h.inline = false;
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);

    let clip = [1; 16];
    let mut msg = inbound_offer(clip);
    if let Message::TransferOffer { purpose, .. } = &mut msg {
        *purpose = Purpose::Clipboard;
    }
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    assert!(matches!(
        h.sent.as_slice(),
        [(
            P,
            Message::TransferAnswer {
                accept: false,
                why: Some(RejectReason::Declined),
                ..
            }
        )]
    ));
    assert!(x.views().is_empty() && h.held.is_empty());

    x.on_message(&mut HookCtx::new(&mut h), P, &msg, true);
    assert_eq!(state_of(&x, clip), TransferState::Accepted);
    assert!(matches!(x.take_bridges().as_slice(), [Bridge::Manifest(id)] if *id == clip));
    let file = [2; 16];
    x.on_message(&mut HookCtx::new(&mut h), P, &inbound_offer(file), false);
    assert_eq!(state_of(&x, file), TransferState::Offered);
    assert!(x
        .views()
        .iter()
        .any(|v| v.offer == file && v.review.is_some()));
    assert_eq!(h.held.len(), 1);
}

#[test]
fn cancellation_between_atomic_save_and_worker_reply_keeps_local_results() {
    let tmp = TempDir::new("xfer-late-save");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = [0x68; 16];
    let mut msg = inbound_offer(offer);
    if let Message::TransferOffer {
        entries, hashes, ..
    } = &mut msg
    {
        entries[0].size = 1;
        entries.push(EntryWire {
            path: "other.txt".into(),
            kind: EntryKindWire::File,
            size: 1,
        });
        *hashes = vec![Sha256::digest(b"x").into(); 2];
    }
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    x.on_command(
        &mut HookCtx::new(&mut h),
        &EngineCommand::AnswerTransfer {
            token: x
                .views()
                .into_iter()
                .find(|v| v.offer == offer)
                .unwrap()
                .review
                .unwrap()
                .token,
            offer,
            accept: true,
        },
    );
    pump(&mut x, &mut h);
    let dir = x.meta[&offer].saved_dir.clone().unwrap();
    std::fs::write(dir.join("other.txt"), b"original").unwrap();
    let run = x.run.get_mut(&offer).unwrap();
    let attempt = run.start.as_ref().unwrap().attempt;
    let mut receiver = run.receiver.take().unwrap();
    for _ in 0..2 {
        receiver
            .write_chunk(receiver.position().unwrap(), b"x")
            .unwrap();
    }
    let received = Job::Received {
        offer,
        peer: P,
        gen: 1,
        attempt,
        receiver,
        res: Ok(()),
    };
    assert!(x
        .on_job(&mut HookCtx::new(&mut h), Box::new(received))
        .is_ok());
    // The mock worker ran inline, but Published is still queued.
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"x");
    x.on_command(
        &mut HookCtx::new(&mut h),
        &EngineCommand::CancelTransfer { offer },
    );
    pump(&mut x, &mut h);
    let result = x.views().into_iter().find(|v| v.offer == offer).unwrap();
    assert_eq!(result.state, TransferState::Cancelled);
    assert_eq!(result.partial.as_ref().unwrap().total, 2);
    assert_eq!(
        serde_json::to_value(&result.partial).unwrap()["unfinished"],
        serde_json::json!(["other.txt"])
    );
    assert_eq!(result.received_results().unwrap()[0].entry, "f.bin");
    assert_eq!(std::fs::read(dir.join("other.txt")).unwrap(), b"original");
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"x");
    assert!(!std::fs::read_dir(&dir).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".tetituts-")));
}

#[test]
fn ws4_generic_drag_declined_before_storage_and_relay() {
    for auto in [false, true] {
        let tmp = TempDir::new("xfer-drag");
        let mut h = MockHost::new();
        h.controller = true;
        let mut x = part(tmp.path());
        for peer in [P, Q] {
            h.add_peer(peer, 1, false);
            up(&mut x, &mut h, peer);
        }
        x.mgr.set_auto_accept(auto);
        for dst in [ME, Q] {
            let offer = [0x44; 16];
            let mut msg = inbound_offer(offer);
            if let Message::TransferOffer {
                destination,
                purpose,
                hashes,
                ..
            } = &mut msg
            {
                *destination = dst;
                *purpose = Purpose::Drag;
                hashes[0] = Sha256::digest(b"0123456789").into();
            }
            msg.validate().unwrap();
            h.sent.clear();
            x.on_message(&mut HookCtx::new(&mut h), P, &msg, true);
            assert!(matches!(h.sent.as_slice(), [(P, Message::TransferAnswer {
                offer: o, accept: false, .. })] if *o == offer));
            assert!(x.views().is_empty() && x.meta.is_empty() && x.run.is_empty());
            assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        }
        for (id, kind) in [(1, Purpose::Drop), (2, Purpose::Clipboard)] {
            let mut msg = inbound_offer([id; 16]);
            if let Message::TransferOffer { purpose, .. } = &mut msg {
                *purpose = kind;
            }
            x.on_message(&mut HookCtx::new(&mut h), P, &msg, true);
            assert!(x.meta.contains_key(&[id; 16]));
        }
    }
}

#[test]
fn accepted_drag_resumes_only_its_staged_file_and_replays_the_saved_result() {
    let tmp = TempDir::new("xfer-drag-resume");
    let mut x = part(tmp.path());
    let mut h = MockHost::new();
    let dest = tmp.path().join("selected");
    std::fs::create_dir(&dest).unwrap();
    let offer = [0x62; 16];
    h.drop_folder = Some((P, offer, dest.clone()));
    for p in [P, Q] {
        h.add_peer(p, 1, false);
        up(&mut x, &mut h, p);
    }
    x.mgr.set_auto_accept(true);
    let mut msg = inbound_offer(offer);
    if let Message::TransferOffer {
        purpose, hashes, ..
    } = &mut msg
    {
        *purpose = Purpose::Drag;
        hashes[0] = Sha256::digest(b"0123456789").into();
    }
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    pump(&mut x, &mut h);
    assert!(h.drop_folder.is_none());
    assert_eq!(answers(&h), 1);
    let receiver = x.run.get_mut(&offer).unwrap().receiver.as_mut().unwrap();
    receiver
        .write_chunk(receiver.position().unwrap(), b"0123")
        .unwrap();
    x.peer_gone(&mut HookCtx::new(&mut h), P);
    h.reconnect(P, 2);
    up(&mut x, &mut h, P);

    // Neither another peer nor a manual send can claim a staged drag.
    let mut other = msg.clone();
    if let Message::TransferOffer { origin, .. } = &mut other {
        origin.id = Q;
    }
    x.on_message(&mut HookCtx::new(&mut h), Q, &other, false);
    let mut manual = msg.clone();
    if let Message::TransferOffer { purpose, .. } = &mut manual {
        *purpose = Purpose::Drop;
    }
    x.on_message(&mut HookCtx::new(&mut h), P, &manual, false);
    assert_eq!(state_of(&x, offer), TransferState::Suspended);
    assert_eq!(answers(&h), 1);
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    assert!(matches!(
        h.sent.last(),
        Some((
            P,
            Message::TransferAnswer {
                accept: true,
                resume: Some((0, 4)),
                ..
            }
        ))
    ));
    let run = x.run.get_mut(&offer).unwrap();
    let mut receiver = run.receiver.take().unwrap();
    receiver
        .write_chunk(receiver.position().unwrap(), b"456789")
        .unwrap();
    let received = Job::Received {
        offer,
        peer: P,
        gen: 2,
        attempt: run.start.as_ref().unwrap().attempt,
        receiver,
        res: Ok(()),
    };
    x.on_job(&mut HookCtx::new(&mut h), Box::new(received))
        .unwrap();
    pump(&mut x, &mut h);
    assert_eq!(std::fs::read(dest.join("f.bin")).unwrap(), b"0123456789");
    assert!(!tmp.path().join("f.bin").exists());
    assert!(matches!(state_of(&x, offer), TransferState::Done { .. }));
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    assert!(matches!(
        h.sent.last(),
        Some((P, Message::TransferDone { .. }))
    ));
    h.now += Duration::from_secs(x.limits.suspend_retain_secs);
    x.mgr.tick(h.now);
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    assert!(matches!(
        h.sent.last(),
        Some((P, Message::TransferAnswer { accept: false, .. }))
    ));
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 1);
    assert!(x.run.is_empty());
}

/// ID tawaran dipakai ulang setelah transfer sebelumnya berakhir: metadata lama
/// (purpose, folder terbit) tidak terbawa ke tawaran baru.
#[test]
fn id_dipakai_ulang_setelah_berakhir_memulai_metadata_baru() {
    let tmp = TempDir::new("xfer-reuse");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = [0x5a; 16];
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
        x.on_command(
            &mut cx,
            &EngineCommand::AnswerTransfer {
                token: x
                    .views()
                    .into_iter()
                    .find(|v| v.offer == offer)
                    .unwrap()
                    .review
                    .unwrap()
                    .token,
                offer,
                accept: false,
            },
        );
    }
    assert_eq!(state_of(&x, offer), TransferState::Declined);
    x.meta.get_mut(&offer).unwrap().saved_dir = Some(tmp.path().to_path_buf());
    x.meta.get_mut(&offer).unwrap().origin = Some(PeerName {
        device: [0x77; 32],
        name: "asal lama".into(),
    });
    // Tawaran yang sama dikirim ulang selagi catatan berakhir ditahan: mgr menjawab
    // dari catatan itu (tetap berakhir), jadi metadata (folder terbit) dipertahankan.
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
    }
    assert_eq!(state_of(&x, offer), TransferState::Declined);
    assert_eq!(
        x.meta.get(&offer).unwrap().saved_dir.as_deref(),
        Some(tmp.path()),
        "pengulangan hasil berakhir tidak menghapus metadata"
    );
    // Sesudah masa tahan (tanpa tick: metadata lama belum dipangkas prune), ID boleh
    // dipakai tawaran baru dan metadata lama harus diganti saat mgr membuatnya.
    h.now += std::time::Duration::from_secs(130);
    let _ = x.mgr.tick(h.now); // hanya mgr: metadata XferPart sengaja belum dipangkas
    assert!(
        x.meta.contains_key(&offer),
        "metadata lama masih ada sebelum tawaran baru"
    );
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
    }
    assert_eq!(
        state_of(&x, offer),
        TransferState::Offered,
        "tawaran baru diterima mgr"
    );
    let m = x.meta.get(&offer).expect("metadata tawaran baru");
    assert_eq!(m.saved_dir, None, "folder terbit lama tidak terbawa");
    assert_eq!(m.origin, None, "asal lama tidak terbawa");
    assert!(!x.views().iter().any(|v| v.offer == offer && v.can_reveal));
}

#[test]
fn destination_setup_does_not_spend_the_data_connection_window() {
    let tmp = TempDir::new("xfer-prep-window");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = [0x56; 16];
    x.on_message(&mut HookCtx::new(&mut h), P, &inbound_offer(offer), false);
    let token = x.views()[0].review.as_ref().unwrap().token.clone();
    x.on_command(
        &mut HookCtx::new(&mut h),
        &EngineCommand::AnswerTransfer {
            offer,
            token,
            accept: true,
        },
    );
    assert_eq!(answers(&h), 0);
    h.now += DATA_WAIT + Duration::from_secs(1);
    pump(&mut x, &mut h);
    assert_eq!(answers(&h), 1);
    let ready = h.now;
    h.now += DATA_WAIT - Duration::from_millis(1);
    let now = h.now;
    x.tick(&mut HookCtx::new(&mut h), now);
    assert_eq!(state_of(&x, offer), TransferState::Accepted);
    h.now = ready + DATA_WAIT;
    let now = h.now;
    x.tick(&mut HookCtx::new(&mut h), now);
    assert_eq!(state_of(&x, offer), TransferState::Suspended);
}

#[test]
fn destination_setup_after_late_acceptance_reaches_both_peers() {
    let source = TempDir::new("xfer-prep-source");
    let target = TempDir::new("xfer-prep-target");
    let (mut sender, mut a, offer, _) = offered(source.path());
    let mut b = MockHost::new();
    b.add_peer(ME, 1, false);
    let caps = Caps::TRANSFER_PREPARATION;
    a.peers.get_mut(&P).unwrap().caps |= caps;
    b.peers.get_mut(&ME).unwrap().caps |= caps;
    let settings = Settings::secure_defaults("target", 1, target.path().to_path_buf());
    let cfg = EngineConfig::new(
        "target",
        1,
        "test",
        target.path().to_path_buf(),
        target.path().join("cache"),
    );
    let mut target = XferPart::new(P, &cfg, &settings);
    b.now = a.now;
    up(&mut target, &mut b, ME);
    let message = a
        .sent
        .iter()
        .find(|(_, m)| matches!(m, Message::TransferOffer { .. }))
        .unwrap()
        .1
        .clone();
    target.on_message(&mut HookCtx::new(&mut b), ME, &message, false);
    a.now += Duration::from_secs(59);
    b.now = a.now;
    let token = target.views()[0].review.as_ref().unwrap().token.clone();
    target.on_command(
        &mut HookCtx::new(&mut b),
        &EngineCommand::AnswerTransfer {
            offer,
            token,
            accept: true,
        },
    );
    assert_eq!(answers(&b), 0);
    for (_, m) in b.sent.drain(..) {
        sender.on_message(&mut HookCtx::new(&mut a), P, &m, false);
    }
    a.now += Duration::from_secs(25);
    b.now = a.now;
    let now = a.now;
    sender.tick(&mut HookCtx::new(&mut a), now);
    assert_eq!(state_of(&sender, offer), TransferState::Accepted);
    assert!(!sender.run.get(&offer).is_some_and(|r| r.answered));
    pump(&mut target, &mut b);
    assert_eq!(answers(&b), 1);
    for (_, m) in b.sent.drain(..) {
        sender.on_message(&mut HookCtx::new(&mut a), P, &m, false);
    }
    assert!(sender.run[&offer].answered);
    assert_eq!(state_of(&target, offer), TransferState::Accepted);
}

#[test]
fn destination_setup_negotiates_each_relay_leg_independently() {
    let dir = TempDir::new("xfer-prep-relay");
    let offer = [0x69; 16];
    let ack = Message::TransferPreparing { offer, prepared: 0 };
    for upstream in [false, true] {
        for downstream in [false, true] {
            let (mut x, mut h, source, target) = relay_hub(dir.path(), offer);
            for (peer, enabled) in [(source, upstream), (target, downstream)] {
                h.peers
                    .get_mut(&peer)
                    .unwrap()
                    .caps
                    .set(Caps::TRANSFER_PREPARATION, enabled);
            }
            h.sent.clear();
            x.on_message(&mut HookCtx::new(&mut h), source, &ack, false);
            assert!(h.sent.is_empty());
            assert_eq!(state_of(&x, offer), TransferState::Offered);
            x.on_message(&mut HookCtx::new(&mut h), target, &ack, false);
            assert_eq!(x.views()[0].destination_progress.is_some(), downstream);
            assert_eq!(
                h.sent.contains(&(source, ack.clone())),
                upstream && downstream
            );
            assert!(!x.run.contains_key(&offer));
            x.on_message(&mut HookCtx::new(&mut h), target, &answer_yes(offer), false);
            assert!(h.sent.contains(&(source, answer_yes(offer))));
            assert!(x.views()[0].destination_progress.is_none());
            assert!(x.run[&offer].answered);
        }
    }
}

#[test]
fn destination_setup_ignores_stale_sessions_and_worker_reports() {
    let dir = TempDir::new("xfer-prep-stale");
    let (mut sender, mut h, id, _) = offered(dir.path());
    h.peers.get_mut(&P).unwrap().caps |= Caps::TRANSFER_PREPARATION;
    h.reconnect(P, 2);
    sender.on_message(
        &mut HookCtx::new(&mut h),
        P,
        &Message::TransferPreparing {
            offer: id,
            prepared: 0,
        },
        false,
    );
    assert_eq!(state_of(&sender, id), TransferState::Offered);
    let mut receiver = part(dir.path());
    let offer = [0x76; 16];
    h.inline = false;
    h.sent.clear();
    up(&mut receiver, &mut h, P);
    receiver.mgr.set_auto_accept(true);
    receiver.on_message(&mut HookCtx::new(&mut h), P, &inbound_offer(offer), false);
    assert_eq!(
        h.sent,
        vec![(P, Message::TransferPreparing { offer, prepared: 0 })]
    );
    let attempt = receiver.run[&offer].start.as_ref().unwrap().attempt;
    h.now += Duration::from_secs(1);
    for (gen, num, expected) in [(1, attempt, 0), (2, attempt + 1, 0), (2, attempt, 1)] {
        let job = Box::new(Job::Preparing {
            offer,
            peer: P,
            gen,
            attempt: num,
            prepared: 1,
        });
        assert!(receiver.on_job(&mut HookCtx::new(&mut h), job).is_ok());
        assert_eq!(
            receiver.views()[0].destination_progress.unwrap().prepared,
            expected
        );
    }
    assert_eq!(answers(&h), 0);
    receiver.on_command(
        &mut HookCtx::new(&mut h),
        &EngineCommand::CancelTransfer { offer },
    );
    let tx = JobTx::new(h.jobs_tx.clone(), Arc::new(|| {}));
    for (_, worker) in std::mem::take(&mut h.held) {
        worker(tx.clone());
    }
    pump(&mut receiver, &mut h);
    assert_eq!(answers(&h), 0);
    assert_eq!(state_of(&receiver, offer), TransferState::Cancelled);
    assert!(receiver.views()[0].destination_progress.is_none());
    assert!(!receiver.run.contains_key(&offer));
}

fn answers(h: &MockHost) -> usize {
    h.sent
        .iter()
        .filter(|(_, m)| matches!(m, Message::TransferAnswer { accept: true, .. }))
        .count()
}

/// Regresi balapan resume: pekerja terima lama kembali (sesi mati) SEBELUM
/// `StartReceive{resume}` tiba; resume tetap harus menjawab (bukan menunggu
/// pekerja yang sudah kembali).
#[test]
fn resume_terima_setelah_pekerja_lama_kembali_lebih_dulu_tetap_menjawab() {
    let tmp = TempDir::new("xfer-resume");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = [0x55; 16];
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
        x.on_command(
            &mut cx,
            &EngineCommand::AnswerTransfer {
                token: x
                    .views()
                    .into_iter()
                    .find(|v| v.offer == offer)
                    .unwrap()
                    .review
                    .unwrap()
                    .token,
                offer,
                accept: true,
            },
        );
    }
    pump(&mut x, &mut h);
    assert_eq!(answers(&h), 1);
    // Pekerja terima "berjalan" memegang Receiver, lalu sesi putus.
    let (receiver, attempt) = {
        let run = x.run.get_mut(&offer).unwrap();
        run.worker = true;
        (
            run.receiver.take().unwrap(),
            run.start.as_ref().unwrap().attempt,
        )
    };
    {
        let mut cx = HookCtx::new(&mut h);
        x.peer_gone(&mut cx, P);
    }
    h.reconnect(P, 2);
    up(&mut x, &mut h, P);
    {
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Received {
            offer,
            peer: P,
            gen: 1,
            attempt,
            receiver,
            res: Err(io::ErrorKind::BrokenPipe.into()),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
        // Pengirim mengirim ulang tawaran di sesi baru.
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
    }
    assert_eq!(answers(&h), 2, "resume harus menjawab TransferAnswer lagi");
    assert!(!x.run[&offer].worker);
}

fn park_conn(x: &mut XferPart, h: &mut MockHost, offer: OfferId, peer: DeviceId) {
    let cx = HookCtx::new(h);
    x.park(&cx, offer, peer, data_conn());
}

#[test]
fn peer_gone_hanya_membuang_parkir_milik_peer_itu() {
    let tmp = TempDir::new("xfer-k07a");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.add_peer(Q, 1, false);
    up(&mut x, &mut h, Q);
    park_conn(&mut x, &mut h, offer, P);
    park_conn(&mut x, &mut h, [0x31; 16], Q);
    assert_eq!(x.parked.len(), 2);
    {
        let mut cx = HookCtx::new(&mut h);
        x.peer_gone(&mut cx, P);
    }
    assert_eq!(x.parked.len(), 1);
    assert_eq!(
        x.parked[0].peer, Q,
        "parkir peer lain tidak boleh terganggu"
    );
}

#[test]
fn jawaban_menolak_menjatuhkan_koneksi_terparkir() {
    let tmp = TempDir::new("xfer-k07b");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    park_conn(&mut x, &mut h, offer, P);
    park_conn(&mut x, &mut h, [0x32; 16], P);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(
            &mut cx,
            P,
            &Message::TransferAnswer {
                offer,
                accept: false,
                resume: None,
                why: Some(RejectReason::Declined),
            },
            false,
        );
    }
    assert!(x.events.contains(&"park_declined_dropped"));
    assert_eq!(x.parked.len(), 1);
    assert_eq!(x.parked[0].offer, [0x32; 16]);
}

fn stage_with_file(dir: &Path, ledger: &Ledger, owner: DeviceId) -> Receiver {
    let manifest = transfer_manifest::validate(vec![ManifestEntry {
        path: "payload".into(),
        kind: EntryKind::File,
        size: 4,
    }])
    .unwrap();
    let dest = prepare_receive_dir(dir).unwrap();
    Receiver::begin_recorded(
        &dest,
        manifest,
        vec![Sha256::digest(b"data").into()],
        4,
        |name, id| ledger.note(dir, owner, &dest, name, id()?),
    )
    .unwrap()
}

// Re-enter this exact test in a subprocess so exit bypasses Rust destructors
// and the OS releases all open handles, including Windows directory pins.
#[test]
fn stage_crash_child() {
    let Some(root) = std::env::var_os("TETITUTS_W2_CRASH_DIR") else {
        return;
    };
    let dir = Path::new(&root);
    let dest = prepare_receive_dir(dir).unwrap();
    let ledger = Ledger::for_cache(&PathBuf::from(
        std::env::var_os("TETITUTS_W2_CACHE").unwrap(),
    ));
    let phase = std::env::var("TETITUTS_W2_PHASE").unwrap();
    ledger.open(dir, ME).unwrap();
    let manifest = transfer_manifest::validate(vec![ManifestEntry {
        path: "tree/payload".into(),
        kind: EntryKind::File,
        size: 4,
    }])
    .unwrap();
    let mut r = Receiver::begin_recorded(
        &dest,
        manifest,
        vec![Sha256::digest(b"data").into()],
        4,
        |name, id| {
            assert_eq!(std::fs::read_dir(dest.join(name))?.count(), 0);
            if phase == "before" {
                std::process::exit(31);
            }
            ledger.note(dir, ME, &dest, name, id()?)?;
            if phase == "commit" {
                std::process::exit(31);
            }
            Ok(())
        },
    )
    .unwrap();
    r.write_chunk(r.position().unwrap(), b"da").unwrap();
    std::process::exit(31);
}

fn crash_stage(dir: &Path, cache: &Path, phase: &str) -> PathBuf {
    let before = staging_of(dir);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "engine::sharing::xfer::tests::stage_crash_child",
            "--test-threads=1",
        ])
        .env("TETITUTS_W2_CRASH_DIR", dir)
        .env("TETITUTS_W2_CACHE", cache)
        .env("TETITUTS_W2_PHASE", phase)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(31));
    let names: Vec<_> = staging_of(dir)
        .into_iter()
        .filter(|n| !before.contains(n))
        .collect();
    assert_eq!(names.len(), 1);
    prepare_receive_dir(dir).unwrap().join(&names[0])
}

#[test]
fn crash_before_commit_leaves_only_an_empty_unowned_directory() {
    let tmp = TempDir::new("book-crash-empty");
    let dir = tmp.path().canonicalize().unwrap();
    let cache = dir.join("profile");
    let empty = crash_stage(&dir, &cache, "before");
    let recorded = crash_stage(&dir, &cache, "commit");
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&recorded).unwrap().count(), 0);
    let batch = Ledger::for_cache(&cache)
        .open(&dir, ME)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(sweep_batch(&dir, &batch).unwrap(), 1);
    assert!(empty.exists() && !recorded.exists());
}

fn publish_checked(dir: &Path, mut receiver: Receiver, name: &str) {
    receiver
        .write_chunk(receiver.position().unwrap(), b"data")
        .unwrap();
    receiver.publish(name).unwrap();
    assert_eq!(
        Sha256::digest(std::fs::read(dir.join(name).join("payload")).unwrap()),
        Sha256::digest(b"data")
    );
}

#[test]
fn interleaved_profile_begins_record_only_their_pinned_stage() {
    let tmp = TempDir::new("book-interleave");
    let dir = tmp.path().canonicalize().unwrap();
    let dest = prepare_receive_dir(&dir).unwrap();
    let a = Ledger::for_cache(&dir.join("a"));
    let b = Ledger::for_cache(&dir.join("b"));
    a.open(&dir, ME).unwrap();
    b.open(&dir, Q).unwrap();
    let mut receiver_b = None;
    let manifest = transfer_manifest::validate(vec![ManifestEntry {
        path: "payload".into(),
        kind: EntryKind::File,
        size: 4,
    }])
    .unwrap();
    let receiver_a = Receiver::begin_recorded(
        &dest,
        manifest,
        vec![Sha256::digest(b"data").into()],
        4,
        |name, identity| {
            // B completes registration between A's mkdir/pin and A's commit.
            receiver_b = Some(stage_with_file(&dir, &b, Q));
            a.note(&dir, ME, &dest, name, identity()?)
        },
    )
    .unwrap();
    let a_entries = read_book(&a.path(&dir, ME)).unwrap();
    let b_entries = read_book(&b.path(&dir, Q)).unwrap();
    assert_eq!((a_entries.len(), b_entries.len()), (1, 1));
    assert_ne!(a_entries[0].rel, b_entries[0].rel);
    receiver_a.cancel().unwrap();
    publish_checked(&dest, receiver_b.unwrap(), "b-verified");
}

#[test]
fn sealed_batches_survive_two_restarts_and_a_delayed_sweep() {
    let tmp = TempDir::new("book-generations");
    let dir = tmp.path().canonicalize().unwrap();
    let dest = prepare_receive_dir(&dir).unwrap();
    let cache = dir.join("profile-a");
    let ledger = Ledger::for_cache(&cache);
    assert!(ledger.open(&dir, ME).unwrap().is_empty());
    let foreign = Ledger::for_cache(&dir.join("profile-b"));
    foreign.open(&dir, Q).unwrap();
    let other = stage_with_file(&dir, &foreign, Q);
    let a = crash_stage(&dir, &cache, "partial");
    let second = Ledger::for_cache(&cache);
    let first_batches = second.open(&dir, ME).unwrap();
    assert_eq!(first_batches.len(), 1);
    let b = crash_stage(&dir, &cache, "partial");
    let third = Ledger::for_cache(&cache);
    let batches = third.open(&dir, ME).unwrap();
    assert_eq!(batches.len(), 2);
    assert!(batches.contains(&first_batches[0]));
    let current = stage_with_file(&dir, &third, ME);
    // Switching away and back during an active transfer cannot seal it.
    let alternate = dir.join("alternate");
    std::fs::create_dir(&alternate).unwrap();
    third.activate(&alternate, ME).unwrap();
    assert!(third.open(&dir, ME).unwrap().is_empty());
    for batch in batches {
        assert_eq!(sweep_batch(&dir, &batch).unwrap(), 1);
    }
    assert!(!a.exists() && !b.exists());
    publish_checked(&dest, current, "current");
    publish_checked(&dest, other, "foreign");
}

#[test]
fn delayed_startup_and_folder_change_workers_only_touch_their_sealed_batch() {
    for startup in [true, false] {
        let tmp = TempDir::new("sweep-trigger");
        let root = tmp.path().canonicalize().unwrap();
        let next = root.join("receive");
        std::fs::create_dir(&next).unwrap();
        let orphan = crash_stage(&next, &root.join("cache"), "partial");
        let initial = if startup { &next } else { &root };
        let cfg = EngineConfig::new("me", 1, "profile", initial.clone(), root.join("cache"));
        let mut settings = Settings::secure_defaults("me", 1, initial.clone());
        let mut part = XferPart::new(ME, &cfg, &settings);
        let mut host = MockHost::new();
        host.inline = false;
        if startup {
            let now = host.now;
            part.tick(&mut HookCtx::new(&mut host), now);
        } else {
            settings.receive_dir = next.clone();
            part.on_command(
                &mut HookCtx::new(&mut host),
                &EngineCommand::UpdateSettings(settings),
            );
        }
        let current = stage_with_file(&next, &part.ledger, ME);
        assert!(orphan.exists());
        let idx = host
            .held
            .iter()
            .position(|(name, _)| name == "xfer-sweep-staging")
            .unwrap();
        let (_, job) = host.held.remove(idx);
        job(JobTx::new(host.jobs_tx.clone(), Arc::new(|| {})));
        assert!(!orphan.exists());
        publish_checked(&prepare_receive_dir(&next).unwrap(), current, "complete");
    }
}

#[test]
fn a_failed_book_commit_aborts_before_materializing_the_manifest() {
    let tmp = TempDir::new("book-write-failure");
    let dir = tmp.path().canonicalize().unwrap();
    let dest = prepare_receive_dir(&dir).unwrap();
    let ledger = Ledger::for_cache(&dir.join("profile"));
    ledger.open(&dir, ME).unwrap();
    std::fs::create_dir_all(ledger.path(&dir, ME).parent().unwrap()).unwrap();
    std::fs::write(ledger.path(&dir, ME), b"unsupported or torn book").unwrap();
    let m = transfer_manifest::validate(vec![ManifestEntry {
        path: "top/payload".into(),
        kind: EntryKind::File,
        size: 1,
    }])
    .unwrap();
    let e = Receiver::begin_recorded(&dest, m, vec![[0; 32]], 1, |name, identity| {
        assert_eq!(std::fs::read_dir(dest.join(name))?.count(), 0);
        ledger.note(&dir, ME, &dest, name, identity()?)
    })
    .err()
    .unwrap();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    assert!(staging_of(&dir).is_empty());
    assert_eq!(
        std::fs::read(ledger.path(&dir, ME)).unwrap(),
        b"unsupported or torn book"
    );
}

#[test]
fn failed_cleanup_retries_and_legacy_books_are_quarantined() {
    let tmp = TempDir::new("book-retry");
    let dir = tmp.path().canonicalize().unwrap();
    let cache = dir.join("profile");
    let old = cache.join("staging-ledger");
    std::fs::create_dir_all(&old).unwrap();
    let legacy_stage = ".tetituts-0123456789abcdef0123456789abcdef";
    std::fs::create_dir(dir.join(legacy_stage)).unwrap();
    for book in ["active", "old.sweeping"] {
        std::fs::write(old.join(book), legacy_stage).unwrap();
    }
    let one = Ledger::for_cache(&cache);
    one.open(&dir, ME).unwrap();
    assert!(!old.exists());
    let quarantine = std::fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("staging-ledger.quarantine-")
        })
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(quarantine.join("old.sweeping")).unwrap(),
        legacy_stage
    );
    let st = crash_stage(&dir, &cache, "partial");
    let name = st.file_name().unwrap().to_str().unwrap();
    assert!(!name
        .strip_prefix(".tetituts-")
        .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())));
    let moved = dir.join("original");
    std::fs::rename(&st, &moved).unwrap();
    std::fs::create_dir(&st).unwrap();
    std::fs::write(st.join("sentinel"), b"sentinel").unwrap();
    let two = Ledger::for_cache(&cache);
    let batch = two.open(&dir, ME).unwrap().pop().unwrap();
    assert_eq!(sweep_batch(&dir, &batch).unwrap(), 0);
    assert_eq!(read_book(&batch).unwrap().len(), 1);
    assert_eq!(std::fs::read(st.join("sentinel")).unwrap(), b"sentinel");
    std::fs::rename(&st, dir.join("replacement")).unwrap();
    std::fs::rename(&moved, &st).unwrap();
    let three = Ledger::for_cache(&cache);
    assert_eq!(
        three.open(&dir, ME).unwrap().as_slice(),
        std::slice::from_ref(&batch)
    );
    assert_eq!(sweep_batch(&dir, &batch).unwrap(), 1);
    assert!(dir.join(legacy_stage).exists());
}

#[test]
fn copied_book_cannot_claim_another_profile_or_location() {
    let tmp = TempDir::new("book-key");
    let dir = tmp.path().canonicalize().unwrap();
    let cache = dir.join("profile");
    let original = crash_stage(&dir, &cache, "partial");
    let ledger = Ledger::for_cache(&cache);
    let book = ledger.path(&dir, ME);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    for forged in [ledger.path(&dir, Q), ledger.path(&elsewhere, ME)] {
        std::fs::copy(&book, &forged).unwrap();
        assert_eq!(
            sweep_batch(&dir, &forged).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(original.join("tree/payload").is_file());
    }
}

#[cfg(unix)]
#[test]
fn ledger_and_subfolder_symlinks_preserve_targets() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new("book-symlink");
    let dir = tmp.path().canonicalize().unwrap();
    let ledger = Ledger::for_cache(&dir.join("profile"));
    ledger.open(&dir, ME).unwrap();
    let sub = dir.join("Tetituts");
    std::fs::create_dir(&sub).unwrap();
    let mut id = None;
    let manifest = transfer_manifest::validate(vec![ManifestEntry {
        path: "file".into(),
        kind: EntryKind::File,
        size: 1,
    }])
    .unwrap();
    let receiver = Receiver::begin_recorded(&sub, manifest, vec![[0; 32]], 1, |name, identity| {
        let identity = identity()?;
        ledger.note(&dir, ME, &sub, name, identity)?;
        id = Some((name.to_owned(), identity));
        Ok(())
    })
    .unwrap();
    let (name, identity) = id.unwrap();
    let victim = dir.join("victim");
    std::fs::rename(&sub, &victim).unwrap();
    symlink(&victim, &sub).unwrap();
    let next = Ledger::for_cache(&dir.join("profile"));
    let batch = next.open(&dir, ME).unwrap().pop().unwrap();
    assert_eq!(sweep_batch(&dir, &batch).unwrap(), 0);
    assert!(victim.join(&name).exists() && batch.exists());
    drop(receiver);
    let forged = dir.join("forged");
    std::fs::write(&forged, b"sentinel").unwrap();
    symlink(&forged, next.path(&dir, ME)).unwrap();
    assert!(next.note(&dir, ME, &dir, &name, identity).is_err());
    assert_eq!(std::fs::read(forged).unwrap(), b"sentinel");
}

#[test]
fn verified_sender_timeout_is_not_a_user_cancellation() {
    let tmp = TempDir::new("xfer-k32");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &answer_yes(offer), false);
        x.on_message(&mut cx, P, &Message::TransferVerified { offer }, false);
    }
    let state = |x: &XferPart| {
        x.views()
            .iter()
            .find(|v| v.offer == offer)
            .unwrap()
            .state
            .clone()
    };
    assert_eq!(state(&x), TransferState::Verified);
    let t0 = h.now;
    {
        let mut cx = HookCtx::new(&mut h);
        x.tick(&mut cx, t0);
    }
    {
        let mut cx = HookCtx::new(&mut h);
        let last_save = t0 + PUBLISH_LIMIT + crate::transfer_mgr::CONFLICT_TIMEOUT + PUBLISH_LIMIT;
        x.tick(&mut cx, last_save);
        assert_eq!(state(&x), TransferState::Verified);
        x.tick(&mut cx, t0 + VERIFIED_TIMEOUT - Duration::from_secs(1));
    }
    assert_eq!(state(&x), TransferState::Verified, "belum waktunya");
    h.now = t0 + VERIFIED_TIMEOUT;
    {
        let mut cx = HookCtx::new(&mut h);
        x.tick(&mut cx, t0 + VERIFIED_TIMEOUT);
    }
    assert_eq!(
        state(&x),
        TransferState::Failed {
            why: "expired".into()
        }
    );
    assert!(h.sent.contains(&(
        P,
        Message::TransferCancel {
            offer,
            why: crate::proto::CancelReason::Timeout,
        }
    )));
    assert!(x.events.contains(&"phase_timeout"));
}

#[test]
fn verified_manual_cancel_still_reports_the_user_decision() {
    let tmp = TempDir::new("xfer-save-cancel");
    let (mut x, mut h, offer, _file) = offered(tmp.path());
    let mut cx = HookCtx::new(&mut h);
    x.on_message(&mut cx, P, &answer_yes(offer), false);
    x.on_message(&mut cx, P, &Message::TransferVerified { offer }, false);
    x.on_command(&mut cx, &EngineCommand::CancelTransfer { offer });
    assert_eq!(state_of(&x, offer), TransferState::Cancelled);
    assert!(h.sent.contains(&(
        P,
        Message::TransferCancel {
            offer,
            why: crate::proto::CancelReason::User,
        }
    )));
}

#[test]
fn save_activity_extends_only_the_idle_deadline_and_only_for_the_receiver() {
    use TransferDirection::{Receive, Send};
    let start = Instant::now();
    let mut active = VerificationWatch::new(Receive, start);
    let mut idle = VerificationWatch::new(Receive, start);
    let mut sender = VerificationWatch::new(Send, start);
    let just_before = Duration::from_millis(1);
    let last_change = start + PUBLISH_TIMEOUT - just_before;
    assert!(!active.expired(last_change, 5));
    assert!(!active.expired(start + PUBLISH_TIMEOUT, 6));
    assert!(!active.expired(start + PUBLISH_LIMIT - just_before, 7));
    assert!(active.expired(start + PUBLISH_LIMIT, 8));
    assert!(!idle.expired(last_change, 1));
    assert!(!idle.expired(last_change + PUBLISH_TIMEOUT - just_before, 1));
    assert!(idle.expired(last_change + PUBLISH_TIMEOUT, 1));
    assert!(!sender.expired(start + VERIFIED_TIMEOUT - just_before, 1));
    assert!(sender.expired(start + VERIFIED_TIMEOUT, 2));
}

#[test]
fn saving_counts_each_decision_and_stays_local_across_conflicts_and_disconnects() {
    use crate::engine::api::EntryAction;
    let tmp = TempDir::new("save-progress");
    let mut h = MockHost::new();
    let mut x = part(tmp.path());
    h.add_peer(P, 1, false);
    up(&mut x, &mut h, P);
    x.mgr.set_auto_accept(true);
    let offer = [0x47; 16];
    let mut msg = inbound_offer(offer);
    if let Message::TransferOffer {
        entries, hashes, ..
    } = &mut msg
    {
        entries[0].size = 0;
        entries.push(EntryWire {
            path: "second.bin".into(),
            kind: EntryKindWire::File,
            size: 0,
        });
        *hashes = vec![Sha256::digest(b"").into(); 2];
    }
    x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
    pump(&mut x, &mut h);
    let dir = x.meta[&offer].saved_dir.clone().unwrap();
    std::fs::write(dir.join("f.bin"), b"original").unwrap();
    h.inline = false;
    let run = x.run.get_mut(&offer).unwrap();
    let received = Job::Received {
        offer,
        peer: P,
        gen: 1,
        attempt: run.start.as_ref().unwrap().attempt,
        receiver: run.receiver.take().unwrap(),
        res: Ok(()),
    };
    x.on_job(&mut HookCtx::new(&mut h), Box::new(received))
        .unwrap();
    let snapshot = |x: &XferPart| x.views().into_iter().find(|v| v.offer == offer).unwrap();
    let initial = snapshot(&x);
    assert_eq!(initial.state, TransferState::Verified);
    assert_eq!(
        initial.saving,
        Some(SaveProgress {
            processed: 0,
            total: 2
        })
    );
    assert_eq!(initial.done, 0);
    let (_, worker) = h.held.remove(0);
    worker(JobTx::new(h.jobs_tx.clone(), Arc::new(|| {})));
    assert_eq!(
        snapshot(&x).saving,
        Some(SaveProgress {
            processed: 2,
            total: 2
        })
    );
    pump(&mut x, &mut h);
    assert!(matches!(snapshot(&x).state, TransferState::Conflict { .. }));
    assert!(snapshot(&x).saving.is_none());
    assert!(dir.join("second.bin").is_file());

    x.on_command(
        &mut HookCtx::new(&mut h),
        &EngineCommand::ResolveTransfer {
            offer,
            actions: vec![("f.bin".into(), EntryAction::Skip)],
        },
    );
    x.peer_gone(&mut HookCtx::new(&mut h), P);
    assert_eq!(
        snapshot(&x).saving,
        Some(SaveProgress {
            processed: 0,
            total: 1
        })
    );
    let (_, worker) = h.held.remove(0);
    worker(JobTx::new(h.jobs_tx.clone(), Arc::new(|| {})));
    assert_eq!(
        snapshot(&x).saving,
        Some(SaveProgress {
            processed: 1,
            total: 1
        })
    );
    pump(&mut x, &mut h);
    assert!(matches!(snapshot(&x).state, TransferState::Done { .. }));
    assert!(snapshot(&x).saving.is_none());
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"original");
}

#[test]
fn publishing_times_out_before_waiting_for_remote_completion() {
    let tmp = TempDir::new("xfer-publish-timeout");
    let (mut x, mut h, outgoing, _file) = offered(tmp.path());
    let now = h.now;
    let mut cx = HookCtx::new(&mut h);
    x.on_message(&mut cx, P, &answer_yes(outgoing), false);
    x.on_message(
        &mut cx,
        P,
        &Message::TransferVerified { offer: outgoing },
        false,
    );

    // Simulate a receiver whose publication worker has not returned.
    let incoming = [0x22; 16];
    x.mgr.set_auto_accept(true);
    let effects = x.mgr.on_message(now, P, &inbound_offer(incoming));
    let attempt = effects
        .iter()
        .find_map(|e| match e {
            Effect::StartReceive { flags, .. } => Some(flags.attempt),
            _ => None,
        })
        .unwrap();
    x.mgr.receiver_ready(now, incoming, attempt, Ok(None));
    x.mgr.receive_complete(now, incoming, attempt);
    x.watch_phases(&mut cx, now);
    x.watch_phases(&mut cx, now + PUBLISH_TIMEOUT - Duration::from_millis(1));
    assert_eq!(state_of(&x, incoming), TransferState::Verified);
    x.watch_phases(&mut cx, now + PUBLISH_TIMEOUT);
    assert_eq!(
        state_of(&x, incoming),
        TransferState::Failed {
            why: "expired".into()
        }
    );
    assert_eq!(state_of(&x, outgoing), TransferState::Verified);
    assert_eq!(x.watch.len(), 1);
    assert!(h.sent.contains(&(
        P,
        Message::TransferCancel {
            offer: incoming,
            why: crate::proto::CancelReason::Timeout,
        }
    )));
}

#[test]
fn progres_mulai_dari_offset_resume() {
    let m = transfer_manifest::validate(vec![
        ManifestEntry {
            path: "a".into(),
            kind: EntryKind::File,
            size: 10,
        },
        ManifestEntry {
            path: "b".into(),
            kind: EntryKind::File,
            size: 0,
        },
        ManifestEntry {
            path: "c".into(),
            kind: EntryKind::File,
            size: 5,
        },
    ])
    .unwrap();
    assert_eq!(bytes_before(&m, Some((0, 3))), 3);
    assert_eq!(bytes_before(&m, Some((2, 2))), 12);
    assert_eq!(bytes_before(&m, None), 15);
}

// ---------------------------------------------------------------- PERBAIKAN 1

fn staging_of(dir: &std::path::Path) -> Vec<String> {
    [dir.to_owned(), dir.join("Tetituts")]
        .into_iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_rel(n))
        .collect()
}

fn state_of(x: &XferPart, offer: OfferId) -> TransferState {
    x.views()
        .iter()
        .find(|v| v.offer == offer)
        .expect("tampilan ada")
        .state
        .clone()
}

fn relay_hub(dir: &std::path::Path, offer: OfferId) -> (XferPart, MockHost, DeviceId, DeviceId) {
    let (b, c) = (P, Q);
    let mut h = MockHost::new();
    h.controller = true;
    h.add_peer(b, 1, true);
    h.add_peer(c, 1, true);
    h.peers.get_mut(&c).unwrap().perms.control = true;
    h.inline = false;
    let mut x = part(dir);
    up(&mut x, &mut h, b);
    up(&mut x, &mut h, c);
    let offer_msg = Message::TransferOffer {
        offer,
        origin: Origin {
            id: b,
            name: "B".into(),
        },
        destination: c,
        purpose: Purpose::Drop,
        entries: vec![EntryWire {
            path: "r.bin".into(),
            kind: EntryKindWire::File,
            size: 10,
        }],
        hashes: vec![[1; 32]],
    };
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, b, &offer_msg, false);
    }
    (x, h, b, c)
}

#[test]
fn transfer_error_negotiation_is_independent_on_each_relay_leg() {
    use crate::proto::{CancelReason, Caps};
    for reason in [CancelReason::NoSpace, CancelReason::SourceChanged] {
        for (send, receive) in [(true, true), (true, false), (false, true), (false, false)] {
            let tmp = TempDir::new("transfer-error-negotiation");
            let offer = [0x72; 16];
            let (mut x, mut h, source, destination) = relay_hub(tmp.path(), offer);
            let (from, to) = if reason == CancelReason::NoSpace {
                (destination, source)
            } else {
                (source, destination)
            };
            for (peer, enabled) in [(from, send), (to, receive)] {
                h.peers
                    .get_mut(&peer)
                    .unwrap()
                    .caps
                    .set(Caps::TRANSFER_ERRORS, enabled);
            }
            x.on_message(
                &mut HookCtx::new(&mut h),
                destination,
                &answer_yes(offer),
                false,
            );
            h.sent.clear();
            x.on_message(
                &mut HookCtx::new(&mut h),
                from,
                &Message::TransferCancel { offer, why: reason },
                false,
            );
            let why = if send && receive {
                reason
            } else {
                CancelReason::Error
            };
            assert_eq!(h.sent, vec![(to, Message::TransferCancel { offer, why })]);
        }
    }
}

fn answer_yes(offer: OfferId) -> Message {
    Message::TransferAnswer {
        offer,
        accept: true,
        resume: Some((0, 0)),
        why: None,
    }
}

/// B-1: relay yang pekerjanya sudah selesai tidak dibunuh `DATA_WAIT` (30 s).
#[test]
fn relay_selesai_tidak_dibunuh_data_wait() {
    let tmp = TempDir::new("xfer-relay-wait");
    let offer = [0x78; 16];
    let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, c, &answer_yes(offer), false);
    }
    let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
    // Pekerja relay berjalan lalu selesai sukses (semua byte + ACK lewat).
    x.run.get_mut(&offer).unwrap().worker = true;
    {
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Relayed {
            offer,
            peer: b,
            gen: 1,
            attempt,
            res: Ok(10),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
        // C memverifikasi (lalu, misalnya, menampilkan konflik nama ke pengguna).
        x.on_message(&mut cx, c, &Message::TransferVerified { offer }, false);
    }
    assert_eq!(x.views()[0].state, TransferState::Verified);
    // 31 s kemudian (pengguna C masih memilih nama): relay tidak boleh gagal.
    h.now += Duration::from_secs(31);
    let t = h.now;
    {
        let mut cx = HookCtx::new(&mut h);
        x.tick(&mut cx, t);
    }
    assert_eq!(
        x.views()[0].state,
        TransferState::Verified,
        "relay dibunuh DATA_WAIT; events={:?}",
        x.events
    );
    assert!(!x.events.contains(&"data_wait_timeout"));
}

/// B-1: pengirim langsung yang sudah `Sent` ok tidak menawarkan ulang karena
/// `DATA_WAIT` (celah antara `Sent` dan `TransferVerified`).
#[test]
fn pengirim_sent_ok_lalu_tick_31s_tidak_mengulang() {
    let tmp = TempDir::new("xfer-out-wait");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.inline = false;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &answer_yes(offer), false);
    }
    let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
    x.run.get_mut(&offer).unwrap().worker = true;
    h.now += Duration::from_secs(31);
    {
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Sent {
            offer,
            peer: P,
            gen: 1,
            attempt,
            res: Ok(()),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
    }
    let n_before = h.sent.len();
    let t = h.now;
    {
        let mut cx = HookCtx::new(&mut h);
        x.tick(&mut cx, t);
    }
    let attempt2 = x
        .run
        .get(&offer)
        .and_then(|r| r.start.as_ref())
        .map(|s| s.attempt);
    assert!(
        !x.events.contains(&"data_wait_timeout") && attempt2 == Some(attempt),
        "pengirim yang sudah Sent ok diulang: events={:?} pesan baru={:?}",
        x.events,
        &h.sent[n_before..]
    );
    assert_eq!(h.sent.len(), n_before, "tidak boleh ada TransferOffer baru");
    // The data ACK is not a publication result. If the verification message
    // never arrives, release the slot without starting a second transfer.
    // Even if TransferVerified was lost, allow a full conflict and two saves.
    let deadline = t + VERIFIED_TIMEOUT;
    h.now = deadline - Duration::from_secs(1);
    let before = h.now;
    x.tick(&mut HookCtx::new(&mut h), before);
    assert_eq!(state_of(&x, offer), TransferState::Accepted);
    h.now = deadline;
    x.tick(&mut HookCtx::new(&mut h), deadline);
    assert_eq!(
        state_of(&x, offer),
        TransferState::Failed {
            why: "expired".into()
        }
    );
    assert!(!x.run.contains_key(&offer));
    assert!(matches!(
        h.sent.last(),
        Some((
            P,
            Message::TransferCancel {
                why: crate::proto::CancelReason::Timeout,
                ..
            }
        ))
    ));
}

/// B-3(a): Forget pada peer tersambung membatalkan penerimaan yang berjalan:
/// bukan `Suspended`, staging hilang, peer diberi `TransferCancel{Revoked}`.
#[test]
fn forget_membatalkan_penerimaan_berjalan_dan_membersihkan_staging() {
    let tmp = TempDir::new("xfer-forget-in");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = [0x56; 16];
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
        x.on_command(
            &mut cx,
            &EngineCommand::AnswerTransfer {
                token: x
                    .views()
                    .into_iter()
                    .find(|v| v.offer == offer)
                    .unwrap()
                    .review
                    .unwrap()
                    .token,
                offer,
                accept: true,
            },
        );
    }
    pump(&mut x, &mut h);
    assert_eq!(answers(&h), 1);
    assert_eq!(staging_of(tmp.path()).len(), 1, "staging dibuat penerima");
    // Satu koneksi terparkir milik P ikut dibuang.
    park_conn(&mut x, &mut h, [0x99; 16], P);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_command(&mut cx, &EngineCommand::Forget { peer: P });
    }
    pump(&mut x, &mut h);
    assert!(matches!(
        state_of(&x, offer),
        TransferState::Failed { ref why } if why == "revoked"
    ));
    assert!(
        staging_of(tmp.path()).is_empty(),
        "staging harus dibersihkan"
    );
    assert!(x.parked.is_empty());
    assert!(!x.run.contains_key(&offer));
    assert!(h.sent.iter().any(|(to, m)| *to == P
        && matches!(
            m,
            Message::TransferCancel {
                why: crate::proto::CancelReason::Revoked,
                ..
            }
        )));
}

/// B-3(a'): tawaran keluar yang menunggu jawaban ikut dicabut, dan tawaran peer
/// lain tidak tersentuh.
#[test]
fn forget_hanya_membatalkan_tawaran_peer_itu() {
    let tmp = TempDir::new("xfer-forget-out");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.add_peer(Q, 1, false);
    up(&mut x, &mut h, Q);
    let other = [0x57; 16];
    let mut cx = HookCtx::new(&mut h);
    let mut im = inbound_offer(other);
    if let Message::TransferOffer { origin, .. } = &mut im {
        origin.id = Q;
    }
    x.on_message(&mut cx, Q, &im, false);
    x.on_command(&mut cx, &EngineCommand::Forget { peer: P });
    assert!(matches!(
        state_of(&x, offer),
        TransferState::Failed { ref why } if why == "revoked"
    ));
    assert!(
        !matches!(state_of(&x, other), TransferState::Failed { .. }),
        "tawaran Q tidak boleh ikut dicabut"
    );
}

/// B-3(b): Forget pada salah satu ujung relay membatalkan kedua kaki.
/// Manifest relay di `Meta` dilepas saat cleanup dan diisi lagi bila tawaran ber-id
/// sama datang ulang dari peer yang sama.
#[test]
fn relay_entries_dilepas_saat_cleanup_dan_diisi_ulang() {
    let tmp = TempDir::new("xfer-relay-entries");
    let offer = [0x7a; 16];
    let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
    assert!(x.meta[&offer].entries.is_some());
    let cancel = Message::TransferCancel {
        offer,
        why: crate::proto::CancelReason::User,
    };
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, b, &cancel, false);
    }
    assert!(x.meta[&offer].entries.is_none(), "events={:?}", x.events);
    let again = Message::TransferOffer {
        offer,
        origin: Origin {
            id: b,
            name: "B".into(),
        },
        destination: c,
        purpose: Purpose::Drop,
        entries: vec![EntryWire {
            path: "r.bin".into(),
            kind: EntryKindWire::File,
            size: 10,
        }],
        hashes: vec![[1; 32]],
    };
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, b, &again, false);
    }
    assert_eq!(x.meta[&offer].entries.as_ref().map(Vec::len), Some(1));
}

#[test]
fn forget_relay_membatalkan_kedua_kaki() {
    let tmp = TempDir::new("xfer-forget-relay");
    let offer = [0x79; 16];
    let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, c, &answer_yes(offer), false);
    }
    park_conn(&mut x, &mut h, offer, c);
    let n = h.sent.len();
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_command(&mut cx, &EngineCommand::Forget { peer: c });
    }
    assert!(matches!(
        state_of(&x, offer),
        TransferState::Failed { ref why } if why == "revoked"
    ));
    let cancelled: Vec<DeviceId> = h.sent[n..]
        .iter()
        .filter(|(_, m)| matches!(m, Message::TransferCancel { .. }))
        .map(|(p, _)| *p)
        .collect();
    assert!(
        cancelled.contains(&b) && cancelled.contains(&c),
        "kedua kaki diberi TransferCancel: {cancelled:?}"
    );
    assert!(!x.run.contains_key(&offer));
    assert!(x.parked.is_empty());
    // Manifest relay dilepas saat cleanup walau tampilannya masih ada.
    assert!(x.meta[&offer].entries.is_none());
}

/// sesi gen 1, percobaan dimulai, lalu sesi gen 2 SEBELUM tawaran
/// dikonfirmasi ulang di sesi itu: koneksi data gen 2 ditolak `reject_stale`.
/// Koneksi yang diikat di sesi gen 1 dan baru selesai setelah reconnect juga
/// ditolak (`stale_bound`), tidak dipasang ke percobaan mana pun.
#[test]
fn koneksi_data_sesudah_reconnect_untuk_percobaan_lama_ditolak() {
    let tmp = TempDir::new("xfer-s1a");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.inline = false;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &answer_yes(offer), false);
    }
    assert!(x.run[&offer].start.is_some());
    assert_eq!(x.meta[&offer].gen, [1, 0]);
    h.reconnect(P, 2); // sesi baru, tawaran belum dikirim ulang (`m.gen` = 1)
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert!(x.events.contains(&"reject_stale"), "events={:?}", x.events);
    assert!(h.held.is_empty(), "tidak boleh ada bind");
    assert_eq!(x.binds, 0);
    // Ikatan dari generasi lama yang selesai sesudah reconnect: dibuang.
    x.binds = 1;
    {
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Bound {
            offer,
            peer: P,
            gen: 1,
            res: Ok(data_conn()),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
    }
    assert!(x.events.contains(&"stale_bound"), "events={:?}", x.events);
    assert!(x.parked.is_empty());
    assert!(x.run[&offer].legs[0].conn.is_none());
    assert_eq!(x.binds, 0);
}

/// R-2 (regresi rv_reoffer_gen2_conn_before_answer): setelah reconnect mgr
/// mengirim ulang tawaran di gen 2; koneksi gen 2 yang tiba SEBELUM
/// `TransferAnswer` baru sah: diikat, diparkir (bukan dipasang ke percobaan
/// gen 1), lalu dipakai `StartSend` percobaan gen 2.
#[test]
fn rv_reoffer_gen2_conn_before_answer() {
    let tmp = TempDir::new("xfer-rv1");
    let (mut x, mut h, offer, _f) = offered(tmp.path());
    h.inline = false;
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &answer_yes(offer), false);
    }
    h.reconnect(P, 2);
    let n = h.sent.len();
    up(&mut x, &mut h, P);
    assert!(
        h.sent[n..]
            .iter()
            .any(|(p, m)| *p == P
                && matches!(m, Message::TransferOffer { offer: o, .. } if *o == offer)),
        "tawaran dikirim ulang di gen 2"
    );
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert!(!x.events.contains(&"reject_stale"), "events={:?}", x.events);
    assert!(x.events.contains(&"bind_start"), "events={:?}", x.events);
    assert!(h.held.iter().any(|(n, _)| n == "xfer-bind"));
    // Pekerja bind selesai (disimulasikan): diparkir, bukan dipasang ke gen 1.
    {
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Bound {
            offer,
            peer: P,
            gen: 2,
            res: Ok(data_conn()),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
    }
    assert!(x.events.contains(&"parked"), "events={:?}", x.events);
    assert_eq!(x.parked.len(), 1);
    assert!(x.run[&offer].legs[0].conn.is_none());
    // Jawaban di gen 2 -> StartSend percobaan baru memakai koneksi terparkir.
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &answer_yes(offer), false);
    }
    assert!(x.run[&offer].start.is_some());
    assert_eq!(x.meta[&offer].gen, [2, 0]);
    assert!(x.events.contains(&"unparked"), "events={:?}", x.events);
    assert!(x.parked.is_empty());
}

/// tawaran masuk belum dikonfirmasi ulang di sesi gen 2 -> koneksi gen 2
/// ditolak; setelah tawaran dikirim ulang di sesi itu, cek generasi lolos.
#[test]
fn koneksi_data_untuk_tawaran_belum_dilanjutkan_di_sesi_baru_ditolak() {
    let tmp = TempDir::new("xfer-s1b");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    h.inline = false;
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    let offer = [0x58; 16];
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
    }
    h.reconnect(P, 2);
    up(&mut x, &mut h, P);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    let stale = |x: &XferPart| x.events.iter().filter(|e| **e == "reject_stale").count();
    assert_eq!(stale(&x), 1, "events={:?}", x.events);
    assert!(h.held.is_empty() && x.binds == 0);
    // Pengirim mengirim ulang tawaran di sesi gen 2: tidak lagi basi.
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer(offer), false);
        x.on_data_connection(&mut cx, P, offer, data_conn());
    }
    assert_eq!(stale(&x), 1, "events={:?}", x.events);
}

/// S-2 (3), M7: dua koneksi terparkir untuk offer relay yang SAMA dari peer
/// berbeda; `drive` memasang masing-masing ke kakinya (`(offer, peer)`).
#[test]
fn lepas_parkir_relay_mencocokkan_offer_dan_peer() {
    let tmp = TempDir::new("xfer-m7");
    let offer = [0x7a; 16];
    let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
    // Hub bukan pembuka: kedua kaki datang sebagai koneksi masuk (diparkir).
    h.peers.get_mut(&b).unwrap().dialer = false;
    h.peers.get_mut(&c).unwrap().dialer = false;
    park_conn(&mut x, &mut h, offer, c); // urutan sengaja terbalik: C dulu
    park_conn(&mut x, &mut h, offer, b);
    // Pemilihan: tiap kaki mendapat koneksi peer-nya sendiri.
    let kb = x.take_parked(offer, b).expect("parkir B");
    assert_eq!(kb.peer, b);
    assert_eq!(x.parked.len(), 1);
    assert_eq!(x.parked[0].peer, c);
    x.parked.push(kb);
    // drive: kedua kaki terpasang, parkir kosong, pekerja relay mulai.
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, c, &answer_yes(offer), false);
    }
    assert!(x.parked.is_empty());
    assert!(h.held.iter().any(|(n, _)| n == "xfer-relay"));
    assert!(x.events.iter().filter(|e| **e == "unparked").count() == 2);
}

/// tawaran yang ditolak mgr (tanpa izin terima) tidak menambah `meta`.
#[test]
fn tawaran_ditolak_mgr_tidak_menambah_meta() {
    let tmp = TempDir::new("xfer-k1");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    h.peers.get_mut(&P).unwrap().perms.files_receive = false;
    let mut x = part(tmp.path());
    up(&mut x, &mut h, P);
    {
        let mut cx = HookCtx::new(&mut h);
        for i in 0..5u8 {
            x.on_message(&mut cx, P, &inbound_offer([0x60 + i; 16]), false);
        }
    }
    assert!(x.views().is_empty(), "mgr tidak menyimpan tawaran");
    assert!(x.meta.is_empty(), "meta tawaran ditolak: {}", x.meta.len());
    // Bandingan: dengan izin, tawaran tersimpan dan meta dicatat.
    h.peers.get_mut(&P).unwrap().perms.files_receive = true;
    up(&mut x, &mut h, P);
    {
        let mut cx = HookCtx::new(&mut h);
        x.on_message(&mut cx, P, &inbound_offer([0x70; 16]), false);
    }
    assert_eq!(x.views().len(), 1);
    assert_eq!(x.meta.len(), 1);
}

#[test]
fn ws4_k2_busy_publication_cancel_then_cache_pinned_to_os_token() {
    use crate::engine::api::SharingHooks;
    use crate::engine::sharing::Sharing;
    use crate::proto::{CancelReason, ClipPayload};
    let tmp = TempDir::new("k2-publish-pin");
    let mut h = MockHost::new();
    h.add_peer(P, 3, false);
    h.peers.get_mut(&P).unwrap().perms.control = true;
    let (backend, handle) = crate::testkit::MemoryClipboard::pair();
    let busy = Arc::new(AtomicBool::new(true));
    h.clip_override = Some(Box::new(BusyClipboard(backend, busy.clone())));
    let settings = Settings::secure_defaults("me", 1, tmp.path().into());
    let cfg = EngineConfig::new("me", 1, "test", tmp.path().into(), tmp.path().join("cache"));
    let mut s = Sharing::new(ME, &cfg, &settings);
    *s.xfer.cache.lock().unwrap() = Some(Cache::open(&tmp.path().join("published"), 100).unwrap());
    for n in 1..=2 {
        let offer = [n; 16];
        let clip = Message::ClipOffer {
            version: n.into(),
            origin: Origin {
                id: P,
                name: "A".into(),
            },
            explicit: true,
            payload: ClipPayload::Files { offer },
        };
        s.on_message(&mut HookCtx::new(&mut h), P, &clip);
        let dest = s
            .xfer
            .cache
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .reserve(offer, 20, h.now)
            .unwrap();
        std::fs::write(dest.join("item"), b"verified").unwrap();
        s.xfer.bridges.push(Bridge::Manifest(offer));
        s.xfer.clip_result(
            offer,
            P,
            &[(0, "item".into())],
            Some(dest.clone()),
            &[(0, PublishOutcome::Published { renamed: None })],
        );
        s.xfer.bridges.push(Bridge::Done(offer));
        let mut cx = HookCtx::new(&mut h);
        s.pump(&mut cx, vec![]);
        s.publish(&mut cx);
        assert!(s.clip.publication_pending(offer));
        assert!(s.files.contains_key(&offer));
        assert!(s.xfer.published_cache.contains(&offer));
        if n == 1 {
            s.on_message(
                &mut cx,
                P,
                &Message::TransferCancel {
                    offer,
                    why: CancelReason::User,
                },
            );
            assert!(!s.clip.publication_pending(offer));
            assert!(!s.files.contains_key(&offer));
            assert!(!s.xfer.published_cache.contains(&offer));
        } else {
            busy.store(false, Ordering::Release);
            let now = h.now + Duration::from_secs(1);
            h.now = now;
            s.tick(&mut HookCtx::new(&mut h), now);
            assert!(!s.clip.publication_pending(offer));
            assert!(!s.files.contains_key(&offer));
            assert_eq!(
                handle.writes(),
                vec![crate::ports::ClipContent::Files(vec![dest.join("item")])]
            );
            assert!(s.xfer.published_cache.contains(&offer));
            handle.external_set_text("replacement");
            let now = h.now + Duration::from_secs(1);
            h.now = now;
            s.tick(&mut HookCtx::new(&mut h), now);
            assert!(!s.xfer.published_cache.contains(&offer));
        }
    }
}
/// kunci cache dipegang pekerja saat `clip_result`: pelepasan dicatat dan
/// dilakukan pada `tick` berikut.
#[test]
fn pelepasan_cache_tertunda_dilakukan_pada_tick_berikut() {
    let tmp = TempDir::new("xfer-k3");
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    let mut x = part(tmp.path());
    let (offer, other) = ([0x5a; 16], [0x5b; 16]);
    let dest = {
        let mut c = Cache::open(&tmp.path().join("kc"), 100).unwrap();
        let d = c.reserve(offer, 80, h.now).unwrap();
        *x.cache.lock().unwrap() = Some(c);
        d
    };
    let tops = vec![(0u32, "f.txt".to_owned())];
    let results = vec![(0u32, PublishOutcome::Published { renamed: None })];
    let held = x.cache.clone();
    let guard = held.lock().unwrap(); // pekerja memegang kunci
    x.clip_result(offer, P, &tops, Some(dest), &results);
    x.release_unused_cache(h.now, |_| false);
    assert_eq!(x.published_cache, vec![offer]);
    drop(guard);
    x.release_unused_cache(h.now, |_| true);
    let later = h.now + Duration::from_secs(11 * 60);
    assert!(x
        .cache
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .reserve(other, 80, later)
        .is_err());
    x.release_unused_cache(h.now, |_| false);
    assert!(x.published_cache.is_empty());
    // Terlepas: kuota penuh (80/100) tetap bisa digusur setelah tenggang.
    let later = h.now + Duration::from_secs(11 * 60);
    let ok = x
        .cache
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .reserve(other, 80, later)
        .is_ok();
    assert!(ok, "entri yang dilepas harus bisa digusur");
}

#[test]
fn local_preparation_reports_checked_bytes_separately_from_sent_bytes() {
    let dir = TempDir::new("prepare-progress");
    let file = dir.path().join("large.bin");
    let size = 150_000;
    std::fs::write(&file, vec![1; size]).unwrap();
    let mut h = MockHost::new();
    h.add_peer(P, 1, false);
    h.inline = false;
    let mut x = part(dir.path());
    up(&mut x, &mut h, P);
    let offer = [48; 16];
    assert!(x.send_via(
        &mut HookCtx::new(&mut h),
        P,
        offer,
        P,
        vec![file],
        Purpose::Drop
    ));
    let snapshot = |x: &XferPart| x.views().into_iter().find(|v| v.offer == offer).unwrap();
    assert_eq!(
        snapshot(&x).preparation,
        Some(PreparationProgress::default())
    );
    let (_, worker) = h.held.remove(0);
    worker(JobTx::new(h.jobs_tx.clone(), Arc::new(|| {})));
    let view = snapshot(&x);
    assert_eq!(
        view.preparation,
        Some(PreparationProgress {
            entries: 1,
            checked: size as u64,
            total: Some(size as u64)
        })
    );
    assert_eq!(view.done, 0);
    assert!(matches!(view.state, TransferState::Preparing));
    pump(&mut x, &mut h);
    let view = snapshot(&x);
    assert!(view.preparation.is_none());
    assert_eq!(view.total, size as u64);
    assert_eq!(view.done, 0);
}
