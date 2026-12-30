//! Tes integrasi berbagi: tiga engine nyata di loopback, A = hub/pengendali,
//! B dan C = tujuan yang HANYA dipasangkan dengan A (lewat `TcpRelay` di depan B dan C).
//! Kait berbagi produksi dipasang lewat `PeerOpts::sharing()`.
//!
//! Aturan mutu: sinkronisasi lewat `wait_*`/`poll_until` (tenggat 10 s); satu-satunya
//! jendela waktu tetap adalah "tidak boleh terjadi" (`never`) dan satu jeda balapan
//! yang diberi nama (`RACE_WINDOW`). Tiap peer punya folder sementara sendiri yang
//! dihapus saat dijatuhkan; tes tidak bergantung urutan. Setelah skenario gagal/batal
//! tidak boleh tersisa entri `.tetituts-*` (`assert_clean`).
//!
//! Tampilan berbagi dibaca lewat `TestPeer::sharing_view`/`wait_sharing`, yang menerima
//! `State` parsial kait (sekarang) maupun `State` engine penuh (setelah TIKET T2).
//!
//! Batas simulasi: loopback selalu rute cepat, jadi "di atas batas kelas lambat" diuji
//! dengan menurunkan `Limits::max_file_bytes_fast` (kode batas yang sama).
#![cfg(feature = "net")]

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tetituts::broadcast::Mode;
use tetituts::engine::api::{
    AppState, ClipboardStatus, EngineCommand as Cmd, EngineEvent, EntryAction, EntryOutcomeView,
    EntryResult, FocusMode, FocusTarget, FocusView, HookCtx, LayoutDoc, Reply, SettingEdit,
    Settings, SettingsPatch, TransferDirection, TransferState, TransferView,
};
use tetituts::identity::Identity;
use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
use tetituts::lease::{Control, Input};
use tetituts::ports::{Captured, ClipContent};
use tetituts::proto::{DeviceId, LeasePurpose, Limits, Message, OfferId, Perms};
use tetituts::testkit::net::*;
use tetituts::transport::Connection;

/// Jendela pendek untuk menegaskan sesuatu TIDAK terjadi.
const QUIET: Duration = Duration::from_millis(900);
/// Jeda balapan bernama: memberi waktu pekerja membuat/mengikat koneksi data setelah
/// koneksi itu terlihat di penerus (tidak ada sinyal engine untuk itu).
const RACE_WINDOW: Duration = Duration::from_millis(400);
const MIB: usize = 1024 * 1024;

fn all_perms() -> Perms {
    Perms {
        control: true,
        broadcast: true,
        clip_read: true,
        clip_write: true,
        files_send: true,
        files_receive: true,
    }
}

fn never(window: Duration, mut cond: impl FnMut() -> bool) -> bool {
    !poll_until(window, &mut cond)
}

// ------------------------------------------------------------------ rig tiga engine

struct Rig {
    a: TestPeer,
    b: TestPeer,
    c: TestPeer,
    rb: TcpRelay,
    _rc: TcpRelay,
    scratch: TempDir,
    hub_identity: Vec<u8>,
}

fn apply_layout(ctrl: &TestPeer, ids: &[DeviceId]) {
    let dev = |x: i32, device: DeviceRef| LayoutDevice {
        device,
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
    let mut devices = vec![dev(0, DeviceRef::SelfDevice)];
    for (i, id) in ids.iter().enumerate() {
        devices.push(dev(1920 * (i as i32 + 1), DeviceRef::Peer(*id)));
    }
    ctrl.call_ok(Cmd::ApplyLayout(LayoutDoc {
        devices,
        ..LayoutDoc::empty()
    }));
}

impl Rig {
    fn new() -> Rig {
        Self::with(|_, o| o)
    }

    /// `tweak(nama, opts)` mengubah `PeerOpts` tiap peer ("hub", "tujuan-b", "tujuan-c").
    fn with(mut tweak: impl FnMut(&str, PeerOpts) -> PeerOpts) -> Rig {
        let hub_id = Identity::generate().expect("identitas hub");
        let hub_identity = hub_id.credential_record().to_vec();
        let a = TestPeer::start(tweak(
            "hub",
            PeerOpts::new("hub").sharing().identity(hub_id),
        ));
        let b = TestPeer::start(tweak("tujuan-b", PeerOpts::new("tujuan-b").sharing()));
        let c = TestPeer::start(tweak("tujuan-c", PeerOpts::new("tujuan-c").sharing()));
        let (rb, rc) = (TcpRelay::in_front_of(&b), TcpRelay::in_front_of(&c));
        for (t, r) in [(&b, &rb), (&c, &rc)] {
            pair_with(
                t,
                &a,
                PairOpts {
                    via: Some(r.endpoint()),
                    host_perms: all_perms(),
                    guest_perms: all_perms(),
                    make_controller: true,
                },
            );
            wait_session(&a, t);
        }
        apply_layout(&a, &[b.id, c.id]);
        for (x, y) in [(&b, &c), (&c, &b)] {
            x.expect_state("roster memuat tujuan lain", |s| {
                s.roster.iter().any(|r| r.id == y.id)
            });
        }
        Rig {
            a,
            b,
            c,
            rb,
            _rc: rc,
            scratch: TempDir::new("berkas"),
            hub_identity,
        }
    }

    fn auto_accept_all(&self) {
        for p in [&self.a, &self.b, &self.c] {
            update_settings(p, |s| s.auto_accept_files = true);
        }
    }

    /// Hub berhenti lalu hidup lagi dengan identitas, kepercayaan, dan pengaturan sama.
    fn restart_hub(&mut self) {
        let persisted = self.a.store.persisted();
        self.a.shutdown();
        let id = Identity::from_credential_record(&self.hub_identity).expect("identitas hub");
        let fresh = TestPeer::start(
            PeerOpts::new("hub")
                .sharing()
                .controller()
                .identity(id)
                .persisted(persisted),
        );
        drop(std::mem::replace(&mut self.a, fresh));
        wait_session(&self.a, &self.b);
        wait_session(&self.a, &self.c);
    }

    fn focus(&self, target: &TestPeer) {
        self.a.call_ok(Cmd::Focus(FocusTarget::Peer(target.id)));
        self.a.expect_state("fokus berpindah", |s| {
            s.focus.mode == FocusMode::Remote && s.focus.peer == Some(target.id)
        });
    }

    fn broadcast_b_and_c(&self) {
        self.a.call_ok(Cmd::BroadcastStart {
            members: vec![(self.b.id, 0), (self.c.id, 0)],
            mode: Mode::Both,
        });
        self.a.expect_state("Broadcast B+C aktif", |s| {
            s.focus.mode == FocusMode::Broadcast
                && s.focus.members.as_ref().is_some_and(|m| m.len() == 2)
        });
    }
}

fn update_settings(p: &TestPeer, f: impl FnOnce(&mut Settings)) {
    let mut s = p.state().settings;
    f(&mut s);
    p.call_ok(Cmd::UpdateSettings(s));
}

// ------------------------------------------------------------------ berkas dan folder

fn recv_dir(p: &TestPeer) -> PathBuf {
    p.dir.path().join("terima")
}

fn write_file(dir: &Path, name: &str, len: usize, seed: u8) -> PathBuf {
    let path = dir.join(name);
    let mut f = fs::File::create(&path).expect("buat berkas sumber");
    write_pseudo(&mut f, len, seed);
    path
}

fn write_pseudo(f: &mut fs::File, len: usize, seed: u8) {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15 ^ u64::from(seed);
    let mut chunk = vec![0u8; 64 * 1024];
    let mut left = len;
    while left > 0 {
        let n = left.min(chunk.len());
        for b in chunk[..n].iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 24) as u8;
        }
        f.write_all(&chunk[..n]).expect("tulis berkas sumber");
        left -= n;
    }
}

fn sha(path: &Path) -> [u8; 32] {
    let mut f = fs::File::open(path).unwrap_or_else(|e| panic!("buka {}: {e}", path.display()));
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).expect("baca");
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    h.finalize().into()
}

fn assert_same_file(src: &Path, dst: &Path) {
    assert_eq!(
        fs::metadata(src).unwrap().len(),
        fs::metadata(dst).unwrap().len(),
        "ukuran berbeda: {}",
        dst.display()
    );
    assert_eq!(sha(src), sha(dst), "isi berbeda: {}", dst.display());
}

/// Nama entri di `dir` (urut).
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                // buku catatan staging per instans bukan berkas pengguna
                .filter(|n| !n.starts_with(".tetituts-staging-"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Entri `.tetituts-*` di mana pun di bawah `root`.
fn leftovers(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            // `.tetituts-staging-<id>` = buku catatan staging per instans, bukan sisa.
            if name.starts_with(".tetituts-") && !name.starts_with(".tetituts-staging-") {
                out.push(p.clone());
            }
            if p.is_dir() {
                stack.push(p);
            }
        }
    }
    out
}

fn assert_clean(p: &TestPeer) {
    assert!(
        poll_until(WAIT, || leftovers(p.dir.path()).is_empty()),
        "{}: sisa `.tetituts-*`: {:?}",
        p.name,
        leftovers(p.dir.path())
    );
}

// ------------------------------------------------------------------ transfer

fn is_final(s: &TransferState) -> bool {
    matches!(
        s,
        TransferState::Done { .. }
            | TransferState::Failed { .. }
            | TransferState::Cancelled
            | TransferState::Declined
    )
}

fn is_done(s: &TransferState) -> bool {
    matches!(s, TransferState::Done { .. })
}

fn send(from: &TestPeer, to: DeviceId, paths: &[PathBuf]) -> OfferId {
    match from.call_ok(Cmd::SendFiles {
        peer: to,
        paths: paths.to_vec(),
    }) {
        Reply::Offer { offer } => offer,
        other => panic!("SendFiles membalas {other:?}"),
    }
}

fn answer(p: &TestPeer, offer: OfferId, accept: bool) {
    let token = wait_transfer(p, offer, "waiting for review", |v| v.review.is_some())
        .review
        .unwrap()
        .token;
    p.call_ok(Cmd::AnswerTransfer {
        offer,
        accept,
        token,
    });
}

/// Tunggu transfer `offer` di `p` memenuhi `pred`; kembalikan tampilannya.
fn wait_transfer(
    p: &TestPeer,
    offer: OfferId,
    what: &str,
    pred: impl Fn(&TransferView) -> bool,
) -> TransferView {
    p.expect_sharing(what, |v| v.transfer(offer).is_some_and(&pred))
        .transfer(offer)
        .cloned()
        .expect("transfer ada")
}

fn wait_done(p: &TestPeer, offer: OfferId) -> TransferView {
    wait_transfer(p, offer, "transfer selesai (Done)", |t| is_done(&t.state))
}

/// Wait for a transfer of many files. Every file is flushed to disk on its own,
/// so a busy disk can need longer than `WAIT` for all of them. A transfer that
/// stops advancing still fails after `WAIT`.
fn wait_done_while_advancing(p: &TestPeer, offer: OfferId) -> TransferView {
    let mut last = None;
    loop {
        let now = wait_transfer(p, offer, "transfer advancing or done", |t| {
            is_done(&t.state) || Some(t) != last.as_ref()
        });
        if is_done(&now.state) {
            return now;
        }
        last = Some(now);
    }
}

/// Tawaran masuk (arah Receive) yang belum dikenal; menunggu `want` terpenuhi.
fn wait_incoming(
    p: &TestPeer,
    known: &[OfferId],
    what: &str,
    want: impl Fn(&TransferView) -> bool,
) -> TransferView {
    let v = p.expect_sharing(what, |v| {
        v.transfers.iter().any(|t| {
            t.direction == TransferDirection::Receive && !known.contains(&t.offer) && want(t)
        })
    });
    v.transfers
        .into_iter()
        .find(|t| t.direction == TransferDirection::Receive && !known.contains(&t.offer) && want(t))
        .expect("tawaran masuk")
}

fn offered(t: &TransferView) -> bool {
    t.state == TransferState::Offered
}

fn running_with_progress(t: &TransferView) -> bool {
    t.done > 0 && matches!(t.state, TransferState::Accepted | TransferState::Running)
}

fn progress_at_least(t: &TransferView, pct: u64) -> bool {
    t.total > 0 && t.done * 100 >= t.total * pct && !is_final(&t.state)
}

fn done_entries(t: &TransferView) -> Vec<EntryResult> {
    match &t.state {
        TransferState::Done { entries } => entries.clone(),
        other => panic!("bukan Done: {other:?}"),
    }
}

// ------------------------------------------------------------------ clipboard

fn text(s: &str) -> ClipContent {
    ClipContent::Text(s.to_string())
}

/// Tunggu pemantau clipboard `p` melakukan satu `peek` SESUDAH salinan (ia melihat token baru).
fn settle(p: &TestPeer) {
    let n = p.clipboard.peek_count();
    assert!(
        poll_until(WAIT, || p.clipboard.peek_count() > n),
        "{}: pemantau clipboard tidak berjalan",
        p.name
    );
}

fn wait_clip(p: &TestPeer, want: ClipContent) {
    assert!(
        poll_until(WAIT, || p.clipboard.content() == want),
        "{}: clipboard {:?}, diharapkan {want:?}; tulisan: {:?}",
        p.name,
        p.clipboard.content(),
        p.clipboard.writes()
    );
}

fn wrote_files(p: &TestPeer) -> bool {
    p.clipboard
        .writes()
        .iter()
        .any(|w| matches!(w, ClipContent::Files(_)))
}

// ================================================================== clipboard teks

#[test]
fn clipboard_text_copy_reaches_every_permitted_device_without_moving_focus() {
    let r = Rig::new();
    r.a.clipboard.external_set_text("halo dari A");
    settle(&r.a);
    for p in [&r.b, &r.c] {
        wait_clip(p, text("halo dari A"));
        p.expect_sharing("penerima menandai terapan", |v| {
            v.clipboard.status == ClipboardStatus::Applied
        });
    }
}

#[test]
fn two_controllers_cross_without_repeating_or_rejecting_mesh_text() {
    let a = TestPeer::start(PeerOpts::new("a").controller().sharing());
    let b = TestPeer::start(PeerOpts::new("b").controller().sharing());
    pair_with(
        &b,
        &a,
        PairOpts {
            via: None,
            host_perms: all_perms(),
            guest_perms: all_perms(),
            make_controller: true,
        },
    );
    wait_session(&a, &b);
    apply_layout(&a, &[b.id]);
    assert!(a.state().me.controller && b.state().me.controller);
    a.clipboard.external_set_text("first");
    wait_clip(&b, text("first"));
    a.call_ok(Cmd::Focus(FocusTarget::Peer(b.id)));
    a.expect_state("remote focus", |s| s.focus.peer == Some(b.id));
    a.clipboard.external_set_text("second");
    wait_clip(&b, text("second"));
    assert_eq!(b.clipboard.writes(), [text("first"), text("second")]);
    assert!(!a.take_events().iter().any(|ev| matches!(
        ev, EngineEvent::Notice { message, .. } if message.contains("did not accept the clipboard")
    )));
}

#[test]
fn clipboard_text_target_to_hub() {
    let r = Rig::new();
    r.b.clipboard.external_set_text("halo dari B");
    settle(&r.b);
    wait_clip(&r.a, text("halo dari B"));
    assert!(r.c.clipboard.writes().is_empty());
}

#[test]
fn clipboard_text_target_to_target_through_hub_shows_origin_and_recipient() {
    let r = Rig::new();
    r.focus(&r.c);
    r.b.clipboard.external_set_text("dari B untuk C");
    settle(&r.b);
    wait_clip(&r.c, text("dari B untuk C"));
    let cv =
        r.c.expect_sharing("C tahu asalnya", |v| {
            v.clipboard
                .origin
                .as_ref()
                .is_some_and(|o| o.device == r.b.id)
        })
        .clipboard;
    assert_eq!(cv.status, ClipboardStatus::Applied);
    let av =
        r.a.expect_sharing("hub tahu penerimanya", |v| {
            v.clipboard
                .recipient
                .as_ref()
                .is_some_and(|p| p.device == r.c.id)
        })
        .clipboard;
    assert_eq!(av.origin.map(|o| o.device), Some(r.b.id));
    assert!(
        r.b.clipboard.writes().is_empty(),
        "sumber tidak ditulis ulang"
    );
}

#[test]
fn saving_a_stale_name_draft_cannot_resume_clipboard_sharing() {
    let r = Rig::new();
    let mut old = r.a.state().settings;
    let rename = Cmd::PatchSettings(Box::new(SettingsPatch {
        name: Some(SettingEdit {
            before: old.name.clone(),
            after: "Renamed".into(),
        }),
        ..Default::default()
    }));
    r.a.call_ok(Cmd::ClipboardPause(true));
    old.name = "Renamed".into();
    assert_eq!(
        r.a.call(Cmd::UpdateSettings(old)).unwrap_err().code,
        "settings_conflict"
    );
    let paused = r.a.store.persisted().settings.unwrap();
    assert!(paused.clipboard_paused);
    r.a.store.fail_next_settings_save();
    assert!(r.a.call(rename.clone()).is_err());
    assert_eq!(r.a.store.persisted().settings.as_ref(), Some(&paused));

    let committed = r.a.call_ok(rename.clone());
    let Reply::SettingsPatched {
        settings,
        settings_rev,
    } = &committed
    else {
        panic!()
    };
    assert_eq!(settings.name, "Renamed");
    assert!(settings.clipboard_paused);
    assert_eq!(r.a.store.persisted().settings.as_ref(), Some(settings));
    assert_eq!(r.a.call_ok(rename), committed, "idempotent retry");
    let state = r.a.expect_state("renamed while paused", |s| {
        s.settings_rev == *settings_rev && s.clipboard.paused
    });
    assert_eq!(&state.settings, settings);
    r.a.clipboard.external_set_text("must stay local");
    assert!(never(QUIET, || [&r.b, &r.c]
        .iter()
        .any(|p| p.clipboard.content() == text("must stay local"))));
    r.a.call_ok(Cmd::ClipboardPause(false));
    r.a.clipboard.external_set_text("after explicit resume");
    wait_clip(&r.b, text("after explicit resume"));
}

#[test]
fn conflicting_edit_rejects_the_whole_patch() {
    let r = Rig::new();
    let before = r.a.state().settings;
    let patch = SettingsPatch {
        name: Some(SettingEdit {
            before: before.name.clone(),
            after: "Rejected".into(),
        }),
        port: Some(SettingEdit {
            before: 1,
            after: 2,
        }),
        ..Default::default()
    };
    let persisted = r.a.store.persisted().settings;
    assert_eq!(
        r.a.call(Cmd::PatchSettings(Box::new(patch)))
            .unwrap_err()
            .code,
        "settings_conflict"
    );
    assert_eq!(r.a.store.persisted().settings, persisted);
    assert_eq!(r.a.state().settings, before);
}

#[test]
fn explicit_send_of_a_copy_made_while_paused_reaches_only_the_chosen_peer() {
    let r = Rig::new();
    r.broadcast_b_and_c();
    // Salinan selama jeda tidak disebar otomatis; hanya Kirim eksplisit yang membawanya.
    r.a.call_ok(Cmd::ClipboardPause(true));
    let peeks = r.a.clipboard.peek_count();
    r.a.clipboard.external_set_text("khusus C");
    assert!(never(QUIET, || r.a.clipboard.peek_count() != peeks));
    r.a.call_ok(Cmd::ClipboardPause(false));
    r.a.call_ok(Cmd::ClipboardSend { peer: r.c.id });
    wait_clip(&r.c, text("khusus C"));
    assert!(
        never(QUIET, || !r.b.clipboard.writes().is_empty()),
        "B tidak boleh menerima apa pun: {:?}",
        r.b.clipboard.writes()
    );
    // Keanggotaan Broadcast tidak berubah oleh kirim eksplisit.
    assert_eq!(r.a.state().focus.members.as_ref().map(Vec::len), Some(2));
}

#[test]
fn explicit_clipboard_send_uses_copy_made_before_next_poll() {
    let r = Rig::with(|name, opts| {
        if name == "hub" {
            opts.manual_clock()
        } else {
            opts
        }
    });
    let before = r.a.clipboard.peek_count();
    r.a.clipboard.external_set_text("salinan lama");
    r.a.advance(Duration::from_millis(250));
    assert!(poll_until(WAIT, || r.a.clipboard.peek_count() > before));
    // The first poll already sends to B. Sending that copy explicitly too
    // would leave a second old write racing the assertion below.
    wait_clip(&r.b, text("salinan lama"));

    // Jam hub tidak maju, sehingga pemantau belum melihat salinan baru.
    let writes = r.b.clipboard.writes().len();
    r.a.clipboard.external_set_text("salinan baru");
    r.a.call_ok(Cmd::ClipboardSend { peer: r.b.id });
    assert!(poll_until(WAIT, || r.b.clipboard.writes().len() > writes));
    assert_eq!(r.b.clipboard.content(), text("salinan baru"));
}

#[test]
fn copy_on_a_target_during_broadcast_reaches_the_hub_but_is_not_relayed() {
    let r = Rig::new();
    r.broadcast_b_and_c();
    r.b.clipboard.external_set_text("pengumuman B");
    settle(&r.b);
    // B berpasangan dengan hub, jadi hub langsung menerimanya. B dan C tidak
    // berpasangan, dan hub tidak meneruskan otomatis selama Broadcast.
    wait_clip(&r.a, text("pengumuman B"));
    assert!(
        never(QUIET, || !r.c.clipboard.writes().is_empty()),
        "terusan otomatis selama Broadcast: C={:?}",
        r.c.clipboard.writes()
    );
    // Hanya perintah eksplisit yang meneruskan ke C.
    r.a.call_ok(Cmd::ClipboardSend { peer: r.c.id });
    wait_clip(&r.c, text("pengumuman B"));
}

#[test]
fn hub_restart_then_next_clipboard_is_delivered() {
    let mut r = Rig::new();
    r.a.clipboard.external_set_text("sebelum restart");
    settle(&r.a);
    r.focus(&r.b);
    wait_clip(&r.b, text("sebelum restart"));

    r.restart_hub();
    r.a.clipboard.external_set_text("setelah restart");
    settle(&r.a);
    r.focus(&r.b);
    wait_clip(&r.b, text("setelah restart"));
}

// ================================================================== berkas

#[cfg(not(target_os = "linux"))]
#[test]
fn cross_screen_file_drag_windows_back_to_the_mac_driving_the_pointer() {
    use tetituts::engine::api::FileOptions;
    use tetituts::proto::{FolderGesture as G, Os};
    let (tx_w, rx_w) = std::sync::mpsc::sync_channel(16);
    let (tx_m, rx_m) = std::sync::mpsc::sync_channel(16);
    let start = |name, os, tx| {
        let mut o = PeerOpts::new(name).controller().sharing();
        o.os = Some(os);
        o.folder_drag = Some(tx);
        let p = TestPeer::start(o);
        update_settings(&p, |s| {
            s.shared_pointer = true;
            s.auto_accept_files = os == Os::Macos;
        });
        p
    };
    let mac = start("mac", Os::Macos, tx_m);
    let win = start("win", Os::Windows, tx_w);
    pair_with(
        &mac,
        &win,
        PairOpts {
            host_perms: all_perms(),
            guest_perms: all_perms(),
            ..Default::default()
        },
    );
    wait_session(&mac, &win);
    apply_layout(&mac, &[win.id]);
    for (a, b) in [(&mac, &win), (&win, &mac)] {
        a.call_ok(Cmd::SetFileOptions {
            peer: b.id,
            files: FileOptions {
                cross_screen: true,
                allow_drop: true,
                ..Default::default()
            },
        });
    }
    let input = |input| {
        mac.source.emit(Captured::Input {
            input,
            at: Instant::now(),
        })
    };
    let motion = |dx| input(Input::Motion { dx, dy: 0 });
    motion(20);
    win.expect_state("Windows follows the Mac", |s| s.pointer_on == Some(mac.id));
    mac.call_ok(Cmd::Focus(FocusTarget::Peer(win.id)));
    let state = win.expect_state("Mac controls Windows", |s| {
        s.pointer_on == Some(win.id)
            && !s.file_edges().is_empty()
            && s.shared_controllers.iter().any(|c| c.device == mac.id)
    });
    let edge = Box::new(state.file_edges().remove(0));
    assert_eq!(edge.side, tetituts::layout_doc::SideName::Left);
    let offer = edge.new_gesture().unwrap();
    let send = |event| {
        win.call_ok(Cmd::SendGesture {
            edge: edge.clone(),
            offer,
            event,
        })
    };
    let letter = Control::Button(1);
    input(Input::Down(letter));
    motion(-3000);
    assert!(poll_until(WAIT, || win
        .sink
        .pointer()
        .is_some_and(|p| p.0 == 0)
        && win.sink.drag.bind().is_some()));
    let drag = win.sink.drag.bind().unwrap();
    send(G::Enter {
        monitor: edge.target_monitor.clone(),
        count: 1,
        x: 60000,
        y: 30000,
    });
    motion(-480);
    let mut distance = 0;
    assert!(poll_until(WAIT, || {
        distance += drag.sample(false).unwrap().0;
        distance == -480
    }));
    send(G::Move { x: 44000, y: 30000 });
    input(Input::Up(letter));
    assert!(poll_until(WAIT, || drag.sample(true).is_some()));
    send(G::Release { x: 44000, y: 30000 });
    assert!(matches!(
        rx_m.recv_timeout(WAIT).unwrap().event,
        G::Enter { .. }
    ));
    assert!(matches!(
        rx_m.recv_timeout(WAIT).unwrap().event,
        G::Move { .. }
    ));
    let notice = rx_m.recv_timeout(WAIT).unwrap();
    assert!(matches!(notice.event, G::Release { .. }));
    let scratch = TempDir::new("shared-drag");
    let dest = scratch.path().join("finder");
    fs::create_dir(&dest).unwrap();
    let src = write_file(scratch.path(), "shared.txt", 4096, 41);
    mac.call_ok(Cmd::AnswerGesture {
        notice: Box::new(notice),
        folder: Some(dest.clone()),
    });
    assert_eq!(rx_w.recv_timeout(WAIT).unwrap().event, G::Placed);
    win.call_ok(Cmd::SendDroppedFiles {
        edge,
        offer,
        paths: vec![src.clone()],
    });
    wait_done(&win, offer);
    assert_same_file(&src, &dest.join("shared.txt"));
    assert!(!recv_dir(&mac).join("shared.txt").exists());
}

#[test]
fn cross_screen_file_drag_windows_to_macos() {
    use tetituts::proto::Os;
    check_folder_drag(Os::Windows, Os::Macos);
}
#[test]
fn cross_screen_file_drag_macos_to_windows() {
    use tetituts::proto::Os;
    check_folder_drag(Os::Macos, Os::Windows);
}
#[test]
fn cross_screen_file_drag_waits_for_a_local_folder_and_consumes_it_once() {
    use tetituts::proto::Os;
    check_folder_drag(Os::Windows, Os::Windows);
}
fn check_folder_drag(from: tetituts::proto::Os, to: tetituts::proto::Os) {
    use tetituts::engine::api::FileOptions;
    use tetituts::proto::FolderGesture as G;
    let (ta, ra) = std::sync::mpsc::sync_channel(32);
    let (tb, rb) = std::sync::mpsc::sync_channel(32);
    let mut source = PeerOpts::new("source").sharing();
    let mut target = PeerOpts::new("target").sharing();
    source.os = Some(from);
    target.os = Some(to);
    source.folder_drag = Some(ta);
    target.folder_drag = Some(tb.clone());
    let a = TestPeer::start(source);
    let b = TestPeer::start(target);
    pair_with(
        &b,
        &a,
        PairOpts {
            host_perms: Perms {
                files_receive: true,
                ..Default::default()
            },
            guest_perms: Perms {
                files_send: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    wait_session(&a, &b);
    apply_layout(&a, &[b.id]);
    a.call_ok(Cmd::SetFileOptions {
        peer: b.id,
        files: FileOptions {
            cross_screen: true,
            ..Default::default()
        },
    });
    let state = a.expect_state("eligible drag", |s| !s.file_edges().is_empty());
    assert_eq!(
        state.peers.iter().find(|p| p.id == b.id).unwrap().os,
        Some(to)
    );
    assert_eq!(
        b.state().peers.iter().find(|p| p.id == a.id).unwrap().os,
        Some(from)
    );
    let edge = Box::new(state.file_edges().remove(0));
    let enter = G::Enter {
        monitor: edge.target_monitor.clone(),
        count: 1,
        x: 0,
        y: 777,
    };
    let send = |id, event| {
        a.call_ok(Cmd::SendGesture {
            edge: edge.clone(),
            offer: id,
            event,
        })
    };
    let wait = Duration::from_secs(4);
    send([5; 16], enter.clone());
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Rejected);
    let scratch = TempDir::new("selected-folder");
    let dest = scratch.path().join("other");
    fs::create_dir(&dest).unwrap();
    let src = write_file(scratch.path(), "dragged.bin", 25000, 9);
    b.call_ok(Cmd::SetFileOptions {
        peer: a.id,
        files: FileOptions {
            allow_drop: true,
            ..Default::default()
        },
    });
    // A full native preview queue is a rejection. It must leave the next
    // gesture usable without a timeout, even if the user is still dragging.
    let queued = tetituts::engine::api::DragNotice {
        peer: a.id,
        session: 0,
        offer: [0; 16],
        event: G::Cancel,
    };
    while tb.try_send(queued.clone()).is_ok() {}
    send([4; 16], enter.clone());
    assert_eq!(
        ra.recv_timeout(wait)
            .expect("busy receiver must reply")
            .event,
        G::Rejected
    );
    assert!(rb.try_iter().all(|n| n == queued));
    // Supersede a preview before its native worker has sent Cancel. A
    // repeated Enter for the same gesture must leave the preview intact.
    let old = edge.new_gesture().unwrap();
    send(old, enter.clone());
    let original = rb.recv_timeout(wait).unwrap();
    assert_eq!(original.event, enter);
    assert!(a
        .call(Cmd::SendGesture {
            edge: edge.clone(),
            offer: old,
            event: enter.clone(),
        })
        .is_err());
    send([6; 16], enter.clone());
    let cancelled = rb.recv_timeout(wait).unwrap();
    assert_eq!((cancelled.offer, cancelled.event), (old, G::Cancel));
    let retired = ra.recv_timeout(wait).unwrap();
    assert_eq!((retired.offer, retired.event), (old, G::Rejected));
    let n = rb.recv_timeout(wait).unwrap();
    assert_eq!(n.offer, [6; 16]);
    assert_eq!(n.event, enter);
    assert!(b
        .call(Cmd::AnswerGesture {
            notice: Box::new(original),
            folder: None,
        })
        .is_err());
    assert!(a.call(Cmd::AcquireLifecycle).is_err());
    assert!(b.call(Cmd::AcquireLifecycle).is_err());
    assert!(b
        .call(Cmd::AnswerGesture {
            notice: Box::new(n),
            folder: Some(dest.clone())
        })
        .is_err());
    send([6; 16], G::Cancel);
    assert_eq!(rb.recv_timeout(wait).unwrap().event, G::Cancel);
    let offer = edge.new_gesture().unwrap();
    let commit = Cmd::SendDroppedFiles {
        edge: edge.clone(),
        offer,
        paths: vec![src.clone()],
    };
    send(offer, enter);
    send(offer, G::Move { x: 111, y: 222 });
    send(offer, G::Release { x: 113, y: 223 });
    assert!(a.call(commit.clone()).is_err());
    assert!(matches!(
        rb.recv_timeout(wait).unwrap().event,
        G::Enter { .. }
    ));
    assert!(matches!(
        rb.recv_timeout(wait).unwrap().event,
        G::Move { .. }
    ));
    let released = rb.recv_timeout(wait).unwrap();
    assert!(matches!(released.event, G::Release { .. }));
    b.call_ok(Cmd::AnswerGesture {
        notice: Box::new(released),
        folder: Some(dest.clone()),
    });
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Placed);
    a.call_ok(commit.clone());
    assert!(a.call(commit).is_err());
    let incoming = wait_incoming(&b, &[], "review dropped file", offered);
    assert_eq!(
        incoming
            .review
            .as_ref()
            .and_then(|r| r.drop_folder.as_deref()),
        Some("other")
    );
    assert!(!dest.join("dragged.bin").exists());
    answer(&b, incoming.offer, true);
    wait_done(&a, offer);
    assert_same_file(&src, &dest.join("dragged.bin"));
    assert!(!recv_dir(&b).join("dragged.bin").exists());

    // A rejected release must never fall through to the default directory.
    let begin = |offer| {
        send(
            offer,
            G::Enter {
                monitor: edge.target_monitor.clone(),
                count: 1,
                x: 0,
                y: 777,
            },
        );
        send(offer, G::Release { x: 200, y: 333 });
        assert!(matches!(
            rb.recv_timeout(wait).unwrap().event,
            G::Enter { .. }
        ));
        rb.recv_timeout(wait).unwrap()
    };
    let denied = edge.new_gesture().unwrap();
    let n = begin(denied);
    b.call_ok(Cmd::AnswerGesture {
        notice: Box::new(n),
        folder: None,
    });
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Rejected);
    assert!(a
        .call(Cmd::SendDroppedFiles {
            edge: edge.clone(),
            offer: denied,
            paths: vec![src.clone()]
        })
        .is_err());

    // A timeout can race folder resolution after button-up. A late answer
    // must not authorize a copy or keep the receiver busy on the next drag.
    let cancelled = edge.new_gesture().unwrap();
    let n = begin(cancelled);
    send(cancelled, G::Cancel);
    assert_eq!(rb.recv_timeout(wait).unwrap().event, G::Cancel);
    assert!(b
        .call(Cmd::AnswerGesture {
            notice: Box::new(n),
            folder: Some(dest.clone())
        })
        .is_err());

    // The receiver may already have picked a folder when the source times
    // out waiting for its native preview. Cancel also retires that placement.
    let timed_out = edge.new_gesture().unwrap();
    let n = begin(timed_out);
    b.call_ok(Cmd::AnswerGesture {
        notice: Box::new(n),
        folder: Some(dest.clone()),
    });
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Placed);
    send(timed_out, G::Cancel);
    assert!(a
        .call(Cmd::SendDroppedFiles {
            edge: edge.clone(),
            offer: timed_out,
            paths: vec![src.clone()]
        })
        .is_err());

    let revoked = begin(edge.new_gesture().unwrap());
    b.call_ok(Cmd::SetFileOptions {
        peer: a.id,
        files: Default::default(),
    });
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Rejected);
    assert_eq!(rb.recv_timeout(wait).unwrap().event, G::Cancel);
    assert!(b
        .call(Cmd::AnswerGesture {
            notice: Box::new(revoked),
            folder: Some(dest.clone())
        })
        .is_err());
    b.call_ok(Cmd::SetFileOptions {
        peer: a.id,
        files: FileOptions {
            allow_drop: true,
            accept_direct: true,
            ..Default::default()
        },
    });
    // A file may disappear after the other computer picks a folder. Failed
    // scans must free that placement before the next gesture, even if the
    // user retries more times than the receiver's pending-folder limit.
    if from == to {
        for _ in 0..17 {
            let missing = edge.new_gesture().unwrap();
            let release = begin(missing);
            b.call_ok(Cmd::AnswerGesture {
                notice: Box::new(release),
                folder: Some(dest.clone()),
            });
            assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Placed);
            a.call_ok(Cmd::SendDroppedFiles {
                edge: edge.clone(),
                offer: missing,
                paths: vec![scratch.path().join("moved.bin")],
            });
            wait_transfer(&a, missing, "source unavailable", |v| {
                matches!(v.state, TransferState::Failed { .. })
            });
        }
    }

    let accepted = edge.new_gesture().unwrap();
    let n = begin(accepted);
    // A duplicate cancellation belongs only to its original gesture.
    send(cancelled, G::Cancel);
    let second = scratch.path().join("second");
    fs::create_dir(&second).unwrap();
    b.call_ok(Cmd::AnswerGesture {
        notice: Box::new(n),
        folder: Some(second.clone()),
    });
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Placed);
    a.call_ok(Cmd::SendDroppedFiles {
        edge: edge.clone(),
        offer: accepted,
        paths: vec![src.clone()],
    });
    wait_done(&a, accepted);
    assert_same_file(&src, &second.join("dragged.bin"));
    assert!(!recv_dir(&b).join("dragged.bin").exists());

    // A release waiting for the file manager cannot land on a display
    // that replaced the one the user saw.
    let pending = begin(edge.new_gesture().unwrap());
    b.monitors.set(vec![tetituts::testkit::misc::monitor(
        "another-screen",
        0,
        0,
        1280,
        720,
        true,
    )]);
    assert_eq!(rb.recv_timeout(wait).unwrap().event, G::Cancel);
    assert_eq!(ra.recv_timeout(wait).unwrap().event, G::Rejected);
    assert!(b
        .call(Cmd::AnswerGesture {
            notice: Box::new(pending),
            folder: Some(dest)
        })
        .is_err());
}

#[test]
fn cross_screen_drag_reconnects_to_the_original_folder_without_a_second_prompt() {
    use tetituts::engine::api::FileOptions;
    use tetituts::proto::{FolderGesture as G, Os};

    let (source, replies) = std::sync::mpsc::sync_channel(8);
    let (target, gestures) = std::sync::mpsc::sync_channel(8);
    let r = Rig::with(|name, mut opts| {
        let sending = name == "hub";
        opts.os = Some(if sending { Os::Windows } else { Os::Macos });
        opts.folder_drag = Some(if sending {
            source.clone()
        } else {
            target.clone()
        });
        opts
    });
    r.a.call_ok(Cmd::SetFileOptions {
        peer: r.b.id,
        files: FileOptions {
            cross_screen: true,
            ..Default::default()
        },
    });
    r.b.call_ok(Cmd::SetFileOptions {
        peer: r.a.id,
        files: FileOptions {
            allow_drop: true,
            ..Default::default()
        },
    });
    let state = r.a.expect_state("drag edge to target", |s| {
        s.file_edges().iter().any(|e| e.peer == r.b.id)
    });
    let edge = Box::new(
        state
            .file_edges()
            .into_iter()
            .find(|e| e.peer == r.b.id)
            .unwrap(),
    );
    let offer = edge.new_gesture().unwrap();
    let folder = r.scratch.path().join("finder");
    fs::create_dir(&folder).unwrap();
    let src = write_file(r.scratch.path(), "resume.bin", 4 * MIB, 11);
    for event in [
        G::Enter {
            monitor: edge.target_monitor.clone(),
            count: 1,
            x: 0,
            y: 123,
        },
        G::Release { x: 200, y: 333 },
    ] {
        r.a.call_ok(Cmd::SendGesture {
            edge: edge.clone(),
            offer,
            event,
        });
    }
    assert!(matches!(
        gestures.recv_timeout(WAIT).unwrap().event,
        G::Enter { .. }
    ));
    r.b.call_ok(Cmd::AnswerGesture {
        notice: Box::new(gestures.recv_timeout(WAIT).unwrap()),
        folder: Some(folder.clone()),
    });
    assert_eq!(replies.recv_timeout(WAIT).unwrap().event, G::Placed);
    r.rb.throttle(Some(2 * MIB as u64));
    r.a.call_ok(Cmd::SendDroppedFiles {
        edge,
        offer,
        paths: vec![src.clone()],
    });
    answer(&r.b, offer, true);
    wait_transfer(&r.b, offer, "partial drag", |t| progress_at_least(t, 40));
    r.rb.cut();
    wait_done(&r.a, offer);
    wait_done(&r.b, offer);
    assert_same_file(&src, &folder.join("resume.bin"));
    assert_eq!(names(&folder), ["resume.bin"]);
    assert!(!recv_dir(&r.b).join("resume.bin").exists());
}

#[test]
fn a_moving_transfer_keeps_both_computers_awake_until_it_ends() {
    use std::sync::atomic::Ordering::SeqCst;
    let power = [CountingPower::default(), CountingPower::default()];
    let start =
        |name, i: usize| TestPeer::start(PeerOpts::new(name).sharing().power(power[i].clone()));
    let (a, b) = (start("source", 0), start("target", 1));
    let relay = TcpRelay::in_front_of(&b);
    pair_with(
        &b,
        &a,
        PairOpts {
            via: Some(relay.endpoint()),
            host_perms: all_perms(),
            guest_perms: all_perms(),
            make_controller: false,
        },
    );
    wait_session(&a, &b);
    let awake = || [&power[0], &power[1]].map(|p| p.awake.load(SeqCst));
    let scratch = TempDir::new("awake");
    let src = write_file(scratch.path(), "large.bin", 4 * MIB, 5);
    relay.throttle(Some(1_000_000));
    let offer = send(&a, b.id, &[src]);
    // An offer that waits for a person does not count.
    b.expect_sharing("offer", |v| v.transfers.iter().any(offered));
    assert!(poll_until(WAIT, || awake() == [0, 0]), "{:?}", awake());
    answer(&b, offer, true);
    assert!(poll_until(WAIT, || awake() == [1, 1]), "{:?}", awake());
    relay.throttle(None);
    wait_done(&b, offer);
    assert!(poll_until(WAIT, || awake() == [0, 0]), "{:?}", awake());
}

#[test]
fn edge_send_needs_only_directional_file_permissions_for_a_folder() {
    use tetituts::engine::api::FileOptions;
    let a = TestPeer::start(PeerOpts::new("source").sharing());
    let b = TestPeer::start(PeerOpts::new("destination").sharing());
    pair_with(
        &b,
        &a,
        PairOpts {
            host_perms: Perms {
                files_receive: true,
                ..Perms::default()
            },
            guest_perms: Perms {
                files_send: true,
                ..Perms::default()
            },
            ..PairOpts::default()
        },
    );
    wait_session(&a, &b);
    apply_layout(&a, &[b.id]);
    a.call_ok(Cmd::SetFileOptions {
        peer: b.id,
        files: FileOptions {
            edge_send: true,
            accept_direct: false,
            ..Default::default()
        },
    });
    b.call_ok(Cmd::SetFileOptions {
        peer: a.id,
        files: FileOptions {
            edge_send: false,
            accept_direct: true,
            ..Default::default()
        },
    });
    let state = a.expect_state("file-only edge", |s| !s.file_edges().is_empty());
    let edge = state.file_edges().remove(0);
    let scratch = TempDir::new("edge-folder");
    let folder = scratch.path().join("résumé");
    fs::create_dir_all(folder.join("empty")).unwrap();
    let one = write_file(&folder, "satu.bin", 4096, 2);
    let two = write_file(scratch.path(), "dua.bin", 12, 3);
    let Reply::Offer { offer } = a.call_ok(Cmd::SendEdgeFiles {
        edge: Box::new(edge),
        paths: vec![folder, two.clone()],
    }) else {
        panic!("missing edge offer")
    };
    wait_done(&a, offer);
    assert_same_file(&one, &recv_dir(&b).join("résumé/satu.bin"));
    assert_same_file(&two, &recv_dir(&b).join("dua.bin"));
    assert!(recv_dir(&b).join("résumé/empty").is_dir());
}

#[test]
fn edge_send_is_bound_to_one_direct_peer_and_requires_current_consent() {
    use tetituts::engine::api::FileOptions;
    let r = Rig::new();
    assert!(r.a.state().file_edges().is_empty());
    r.a.call_ok(Cmd::SetFileOptions {
        peer: r.b.id,
        files: FileOptions {
            edge_send: true,
            accept_direct: false,
            ..Default::default()
        },
    });
    let mut state =
        r.a.expect_state("active edge to B", |s| !s.file_edges().is_empty());
    let edges = state.file_edges();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].peer, r.b.id);
    assert_eq!((edges[0].start, edges[0].end), (0, 1080));
    state.session_blocked = true;
    assert!(state.file_edges().is_empty());
    let src = write_file(r.scratch.path(), "edge.bin", 300_000, 3);
    let cmd = Cmd::SendEdgeFiles {
        edge: Box::new(edges[0].clone()),
        paths: vec![src.clone()],
    };
    // Default reception still requires a decision.
    r.a.call_ok(cmd.clone());
    let first = wait_incoming(&r.b, &[], "edge offer", offered);
    answer(&r.b, first.offer, false);
    for device in [&r.a, &r.b] {
        let result = wait_transfer(device, first.offer, "edge offer declined", |t| {
            is_final(&t.state)
        });
        assert_eq!(result.state, TransferState::Declined);
        assert!(result.review.is_none() && result.answer_in_ms.is_none());
    }
    r.b.call_ok(Cmd::SetFileOptions {
        peer: r.a.id,
        files: FileOptions {
            edge_send: false,
            accept_direct: true,
            ..Default::default()
        },
    });
    let Reply::Offer { offer } = r.a.call_ok(cmd.clone()) else {
        panic!("missing offer")
    };
    wait_done(&r.a, offer);
    assert_same_file(&src, &recv_dir(&r.b).join("edge.bin"));
    assert!(!recv_dir(&r.c).join("edge.bin").exists());
    // Changing the layout must never redirect a queued drag.
    apply_layout(&r.a, &[r.c.id, r.b.id]);
    assert!(r.a.call(cmd.clone()).is_err());
    r.a.call_ok(Cmd::SetPerms {
        peer: r.b.id,
        perms: Perms {
            files_send: false,
            ..all_perms()
        },
    });
    assert!(r.a.call(cmd).is_err());
    assert!(
        !r.a.store
            .persisted()
            .peers
            .iter()
            .find(|p| p.id == r.b.id)
            .unwrap()
            .files
            .edge_send
    );
}

#[test]
fn accepting_direct_files_from_the_hub_does_not_approve_relayed_files() {
    use tetituts::engine::api::FileOptions;
    let r = Rig::new();
    r.c.call_ok(Cmd::SetFileOptions {
        peer: r.a.id,
        files: FileOptions {
            edge_send: false,
            accept_direct: true,
            ..Default::default()
        },
    });
    let src = write_file(r.scratch.path(), "forwarded.bin", 1024, 7);
    send(&r.b, r.c.id, &[src]);
    let incoming = wait_incoming(&r.c, &[], "relay needs approval", offered);
    assert_eq!(incoming.origin.as_ref().unwrap().device, r.b.id);
    answer(&r.c, incoming.offer, false);
    for device in [&r.a, &r.b, &r.c] {
        let result = wait_transfer(device, incoming.offer, "relayed offer declined", |t| {
            is_final(&t.state)
        });
        assert_eq!(result.state, TransferState::Declined);
    }
    assert!(!recv_dir(&r.c).join("forwarded.bin").exists());
}

#[test]
fn crossed_dials_transfer_in_both_directions_on_the_surviving_route() {
    let a = TestPeer::start(PeerOpts::new("A").sharing());
    let b = TestPeer::start(PeerOpts::new("B").sharing());
    let relay_a = TcpRelay::in_front_of(&a);
    let relay_b = TcpRelay::in_front_of(&b);
    for (host, guest, relay) in [(&a, &b, &relay_a), (&b, &a, &relay_b)] {
        pair_with(
            host,
            guest,
            PairOpts {
                via: Some(relay.endpoint()),
                host_perms: all_perms(),
                guest_perms: all_perms(),
                make_controller: true,
            },
        );
        update_settings(host, |s| s.auto_accept_files = true);
    }
    let (count_a, count_b) = hold_crossed_dials(&a, &b, &relay_a, &relay_b);
    let (winner, loser, winning_count, losing_count) = if a.id < b.id {
        (&relay_b, &relay_a, count_b, count_a)
    } else {
        (&relay_a, &relay_b, count_a, count_b)
    };
    loser.thaw(Dir::ToTarget);
    wait_session(&a, &b);
    let previous_a = a.peer_view(b.id).unwrap().session.unwrap();
    let previous_b = b.peer_view(a.id).unwrap().session.unwrap();
    winner.thaw(Dir::ToTarget);
    assert!(poll_until(WAIT, || winner.open_connections() == 1
        && loser.open_connections() == 0));
    // The losing socket can close before both engines validate the new Hello.
    // An online snapshot for the old session cannot authorize these transfers.
    for (local, peer, previous) in [(&a, b.id, previous_a), (&b, a.id, previous_b)] {
        local.expect_state("surviving session ready for files", |s| {
            s.peers.iter().any(|p| {
                p.id == peer && p.online && p.session.as_ref().is_some_and(|id| id != &previous)
            })
        });
    }

    let scratch = TempDir::new("crossed-dials");
    let first = write_file(scratch.path(), "from-a.bin", 300_000, 17);
    let second = write_file(scratch.path(), "from-b.bin", 310_000, 23);
    let from_a = send(&a, b.id, std::slice::from_ref(&first));
    let from_b = send(&b, a.id, std::slice::from_ref(&second));
    for p in [&a, &b] {
        assert!(!wait_done(p, from_a).relay);
        assert!(!wait_done(p, from_b).relay);
        assert_clean(p);
    }
    assert_same_file(&first, &recv_dir(&b).join("from-a.bin"));
    assert_same_file(&second, &recv_dir(&a).join("from-b.bin"));
    // A single control connection plus two data channels, all opened by
    // the smaller device ID. The other direction never redials.
    assert_eq!(winner.accepted(), winning_count + 3);
    assert_eq!(loser.accepted(), losing_count + 1);
}

#[test]
fn file_hub_to_target_is_byte_exact() {
    let r = Rig::new();
    update_settings(&r.a, |s| s.auto_accept_files = false);
    let src = write_file(r.scratch.path(), "a.bin", 300_000, 1);
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    let inc = wait_incoming(&r.b, &[], "tawaran tiba di B", offered);
    // Sisa waktu menjawab dari jam monoton engine (ANSWER_TIMEOUT 60 dtk).
    let left = inc
        .answer_in_ms
        .expect("tawaran masuk membawa sisa waktu menjawab");
    assert!(left > 0 && left <= 60_000, "{left}");
    answer(&r.b, inc.offer, true);
    let got = wait_done(&r.b, inc.offer);
    assert_eq!(got.answer_in_ms, None, "sudah dijawab");
    assert_eq!(got.counterparty, Some(r.a.id));
    let saved = got
        .saved_dir
        .clone()
        .expect("folder terbit aktual dilaporkan");
    assert!(saved.join("a.bin").is_file(), "{saved:?}");
    assert_eq!(
        got.can_reveal,
        cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
    );
    let json = serde_json::to_value(&got).unwrap();
    assert!(json.get("saved_dir").is_none(), "jalur tidak dikirim ke UI");
    assert_eq!(
        json.get("can_reveal")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        got.can_reveal
    );
    let sent = wait_done(&r.a, offer);
    assert_eq!(sent.direction, TransferDirection::Send);
    assert_eq!(sent.peer, r.b.id);
    assert_eq!(sent.counterparty, Some(r.b.id));
    assert_eq!(sent.saved_dir, None, "pengirim tidak punya folder terbit");
    assert!(!sent.can_reveal);
    assert_eq!(sent.answer_in_ms, None);
    assert_same_file(&src, &recv_dir(&r.b).join("a.bin"));
    assert_clean(&r.a);
    assert_clean(&r.b);
}

#[test]
fn file_target_to_hub_is_byte_exact_and_direct() {
    let r = Rig::new();
    let src = write_file(r.scratch.path(), "dari-b.bin", 300_000, 2);
    let offer = send(&r.b, r.a.id, std::slice::from_ref(&src));
    let inc = wait_incoming(&r.a, &[], "tawaran tiba di hub", offered);
    assert!(!inc.relay, "kiriman ke hub sendiri bukan relay");
    answer(&r.a, inc.offer, true);
    wait_done(&r.a, inc.offer);
    wait_done(&r.b, offer);
    assert_same_file(&src, &recv_dir(&r.a).join("dari-b.bin"));
    assert_clean(&r.a);
    assert_clean(&r.b);
}

#[test]
fn reviewed_file_routes_cannot_silently_change_in_either_direction() {
    let r = Rig::new();
    r.auto_accept_all();
    let src = write_file(r.scratch.path(), "reviewed.bin", 4096, 17);
    let request = |relayed| Cmd::SendFilesOnRoute {
        peer: r.c.id,
        paths: vec![src.clone()],
        relayed,
    };
    // A has a direct session with C. B can only reach C via A.
    for (sender, relayed) in [(&r.a, true), (&r.b, false)] {
        let error = sender.call(request(relayed)).unwrap_err();
        assert!(
            error.message.contains("delivery route changed"),
            "{error:?}"
        );
    }
    assert!(r.c.sharing_view().transfers.is_empty());
    let Reply::Offer { offer } = r.a.call_ok(request(false)) else {
        panic!("missing offer")
    };
    wait_done(&r.a, offer);
    assert_same_file(&src, &recv_dir(&r.c).join("reviewed.bin"));
}

#[test]
fn a_folder_spanning_multiple_checkpoints_arrives_directly_and_through_a_hub() {
    use tetituts::proto::Caps;

    let r = Rig::new();
    r.auto_accept_all();
    for (local, remote) in [(&r.a, &r.b), (&r.b, &r.a), (&r.a, &r.c), (&r.c, &r.a)] {
        assert!(local.state().peers.iter().any(|p| {
            p.id == remote.id
                && p.online
                && p.caps
                    .contains(Caps::TRANSFER_CHECKPOINTS | Caps::TRANSFER_PREPARATION)
        }));
    }
    let dir = r.scratch.path().join("photos");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(dir.join("album")).unwrap();
    fs::write(dir.join("empty"), []).unwrap();
    for i in 0..129 {
        write_file(&dir, &format!("photo-{i:03}"), 1 + i as usize, i);
    }
    let at_b = recv_dir(&r.b).join("photos");
    for (from, to, source) in [(&r.a, &r.b, &dir), (&r.b, &r.c, &at_b)] {
        let offer = send(from, to.id, std::slice::from_ref(source));
        let incoming = wait_incoming(to, &[], "folder offer", |_| true);
        let received = wait_done_while_advancing(to, incoming.offer);
        let sent = wait_done(from, offer);
        assert_eq!(received.counterparty, Some(from.id));
        assert_eq!(sent.counterparty, Some(to.id));
        let saved = recv_dir(to).join("photos");
        assert_eq!(names(&saved), names(&dir));
        assert!(saved.join("album").is_dir());
        for name in names(&dir).into_iter().filter(|n| n != "album") {
            assert_same_file(&dir.join(&name), &saved.join(&name));
        }
    }
    assert!(names(&recv_dir(&r.a)).is_empty());
    for peer in [&r.a, &r.b, &r.c] {
        assert_clean(peer);
    }
}

#[test]
fn file_target_to_target_is_relayed_by_the_hub() {
    let r = Rig::new();
    r.auto_accept_all();
    let src = write_file(r.scratch.path(), "relay.bin", 400_000, 3);
    let Reply::Offer { offer } = r.b.call_ok(Cmd::SendFilesOnRoute {
        peer: r.c.id,
        paths: vec![src.clone()],
        relayed: true,
    }) else {
        panic!("missing relay offer")
    };
    let at_c = wait_incoming(&r.c, &[], "tawaran relay tiba di C", |_| true);
    assert_eq!(
        at_c.origin.as_ref().map(|o| o.device),
        Some(r.b.id),
        "C melihat asal = B"
    );
    assert_eq!(at_c.peer, r.a.id, "peer koneksi C adalah hub");
    assert_eq!(at_c.counterparty, Some(r.b.id));
    wait_done(&r.c, at_c.offer);
    let sent = wait_done(&r.b, offer);
    assert_eq!(sent.peer, r.a.id);
    assert_eq!(sent.counterparty, Some(r.c.id));
    let relayed = r.a.expect_sharing("hub menandai relay", |v| {
        v.transfers.iter().any(|t| t.relay && is_done(&t.state))
    });
    let rel = relayed.transfers.iter().find(|t| t.relay).unwrap();
    assert_eq!(rel.origin.as_ref().map(|o| o.device), Some(r.b.id));
    assert_eq!(rel.counterparty, Some(r.c.id));
    assert_same_file(&src, &recv_dir(&r.c).join("relay.bin"));
    assert_eq!(
        names(&recv_dir(&r.a)),
        Vec::<String>::new(),
        "hub tidak menyimpan berkas relay"
    );
    for p in [&r.a, &r.b, &r.c] {
        assert_clean(p);
    }
}

#[test]
fn two_simultaneous_offers_to_one_peer_with_data_connections_arriving_reversed() {
    let r = Rig::new();
    r.auto_accept_all();
    let f1 = write_file(r.scratch.path(), "satu.bin", 200_000, 4);
    let f2 = write_file(r.scratch.path(), "dua.bin", 200_000, 5);
    r.rb.hold_new(true);
    let o1 = send(&r.a, r.b.id, std::slice::from_ref(&f1));
    let o2 = send(&r.a, r.b.id, std::slice::from_ref(&f2));
    assert!(
        poll_until(Duration::from_secs(3), || r.rb.held() == 2),
        "dua koneksi data tidak terlihat bersamaan di penerus (held={})",
        r.rb.held()
    );
    // Yang tiba belakangan dilepas lebih dulu; tunggu ia mulai bergerak sebelum yang pertama.
    r.rb.release_nth(1);
    r.b.expect_sharing("satu transfer sudah berjalan", |v| {
        v.transfers.iter().any(|t| {
            matches!(
                t.state,
                TransferState::Running | TransferState::Verified | TransferState::Done { .. }
            )
        })
    });
    r.rb.release_nth(0);
    r.rb.release_held();
    wait_done(&r.a, o1);
    wait_done(&r.a, o2);
    assert_same_file(&f1, &recv_dir(&r.b).join("satu.bin"));
    assert_same_file(&f2, &recv_dir(&r.b).join("dua.bin"));
    assert_clean(&r.b);
}

#[test]
fn a_receiving_dialer_recovers_from_one_refused_socket_without_a_second_approval() {
    let r = Rig::new();
    let src = write_file(r.scratch.path(), "retry.bin", 300_000, 44);
    let offer = send(&r.b, r.a.id, std::slice::from_ref(&src));
    let incoming = wait_incoming(&r.a, &[], "incoming file", offered);
    let session = r.a.peer_view(r.b.id).unwrap().session;
    r.rb.refuse_next();
    answer(&r.a, incoming.offer, true);
    wait_done(&r.a, incoming.offer);
    wait_done(&r.b, offer);
    assert_eq!(r.a.peer_view(r.b.id).unwrap().session, session);
    assert_same_file(&src, &recv_dir(&r.a).join("retry.bin"));
    assert_clean(&r.a);
    assert_clean(&r.b);
}

#[test]
fn data_connection_arriving_before_transfer_answer_is_parked_then_used() {
    // B mengirim ke hub: hub (penerima, pendial) menjawab lalu men-dial; jawaban ke B
    // ditahan di penerus sehingga koneksi data tiba di B SEBELUM jawaban diproses.
    let r = Rig::new();
    let src = write_file(r.scratch.path(), "balapan.bin", 300_000, 6);
    let offer = send(&r.b, r.a.id, std::slice::from_ref(&src));
    let inc = wait_incoming(&r.a, &[], "tawaran tiba di hub", offered);
    r.rb.freeze_existing(Dir::ToTarget);
    let before = r.rb.accepted();
    answer(&r.a, inc.offer, true);
    assert!(
        poll_until(WAIT, || r.rb.accepted() > before),
        "hub tidak men-dial kanal data setelah menjawab"
    );
    std::thread::sleep(RACE_WINDOW);
    assert!(
        !is_done(&r.b.sharing_view().transfer(offer).unwrap().state),
        "tidak boleh selesai sebelum jawaban tiba"
    );
    assert!(!recv_dir(&r.a).join("balapan.bin").exists());
    r.rb.thaw_existing(Dir::ToTarget);
    wait_done(&r.b, offer);
    wait_done(&r.a, inc.offer);
    assert_same_file(&src, &recv_dir(&r.a).join("balapan.bin"));
    assert_clean(&r.a);
    assert_clean(&r.b);
}

#[test]
fn live_availability_clipboard_access_change_keeps_an_active_transfer_and_does_not_replay() {
    use tetituts::{ports::ClipCaps, proto::Caps};
    let r = Rig::new();
    r.auto_accept_all();
    let session = r.a.peer_view(r.b.id).unwrap().session.unwrap();
    let available = |on| {
        r.a.expect_state("live clipboard availability", |s| {
            s.peers
                .iter()
                .any(|p| p.id == r.b.id && p.online && p.caps.contains(Caps::CLIP_TEXT) == on)
        });
        assert_eq!(
            r.a.peer_view(r.b.id).unwrap().session.as_deref(),
            Some(session.as_str())
        );
    };
    r.a.clipboard.external_set_text("before access change");
    wait_clip(&r.b, text("before access change"));
    let src = write_file(r.scratch.path(), "held.bin", 6 * MIB, 17);
    r.rb.throttle(Some(MIB as u64));
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    wait_transfer(&r.b, offer, "file in transit", running_with_progress);
    r.b.clipboard.set_caps(ClipCaps::default());
    available(false);
    r.a.clipboard.external_set_text("copied while unavailable");
    wait_clip(&r.c, text("copied while unavailable"));
    r.b.clipboard.set_caps(ClipCaps {
        text: true,
        files: true,
    });
    available(true);
    assert!(never(QUIET, || r.b.clipboard.writes().len() != 1));
    r.a.clipboard.external_set_text("after new consent");
    wait_clip(&r.b, text("after new consent"));
    assert_eq!(
        r.b.clipboard.writes(),
        [text("before access change"), text("after new consent")]
    );
    r.rb.throttle(None);
    wait_done(&r.a, offer);
    wait_done(&r.b, offer);
    for p in [&r.a, &r.b] {
        assert!(!p
            .transfer_history(offer)
            .iter()
            .any(|t| t.state == TransferState::Suspended));
    }
    assert_same_file(&src, &recv_dir(&r.b).join("held.bin"));
    assert_clean(&r.b);
}

#[test]
fn control_session_switch_mid_transfer_resumes_at_positive_offset() {
    let r = Rig::new();
    r.auto_accept_all();
    // Cukup banyak potongan untuk menguji kelanjutan transfer. Berkas masih
    // mencapai titik putus dalam tenggat tes saat relay berjalan di VM bersama.
    let size = 4 * MIB;
    let src = write_file(r.scratch.path(), "besar.bin", size, 7);
    r.rb.throttle(Some(2 * MIB as u64));
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    wait_incoming(&r.b, &[], "B menerima >= 40%", |t| progress_at_least(t, 40));
    r.rb.cut();
    wait_done(&r.a, offer);
    assert_same_file(&src, &recv_dir(&r.b).join("besar.bin"));
    assert_eq!(names(&recv_dir(&r.b)), vec!["besar.bin".to_string()]);

    // Sesi lama gagal melanjutkan: tampilan memuat Suspended dengan progres positif.
    let suspended = |h: Vec<TransferView>| {
        h.iter()
            .any(|t| t.state == TransferState::Suspended && t.done > 0)
    };
    assert!(
        suspended(r.b.all_transfer_history()) || suspended(r.a.all_transfer_history()),
        "tidak pernah Suspended dengan progres > 0: B={:?}",
        r.b.all_transfer_history()
    );
    // Sesi baru melanjutkan, bukan mengulang: byte yang lewat jauh di bawah 40% + 100%.
    let moved = r.rb.bytes(Dir::ToTarget);
    assert!(
        moved < (size as u64) * 125 / 100,
        "kemungkinan mengulang dari awal: {moved} byte lewat untuk {size}"
    );
    assert_clean(&r.b);
}

fn assert_lifecycle_available(peer: &TestPeer) {
    let mut permit = None;
    assert!(poll_until(WAIT, || {
        match peer.call(Cmd::AcquireLifecycle) {
            Ok(Reply::LifecyclePermit { epoch }) => {
                permit = Some(epoch);
                true
            }
            Err(e) if e.code == "sesi_aktif" => false, // cleanup worker may still be finishing
            result => panic!("unexpected lifecycle reply: {result:?}"),
        }
    }));
    peer.call_ok(Cmd::ReleaseLifecycle(permit.unwrap()));
}

#[test]
fn suspended_transfer_expiry_restores_lifecycle_permission_offline() {
    let r = Rig::with(|name, mut o| {
        if name == "tujuan-b" {
            o.limits = Some(Limits {
                suspend_retain_secs: 3,
                ..Limits::default()
            });
        }
        o
    });
    r.auto_accept_all();
    r.b.call_ok(Cmd::ClosePairing);
    let src = write_file(r.scratch.path(), "expire.bin", 4 * MIB, 19);
    r.rb.throttle(Some(2 * MIB as u64));
    send(&r.a, r.b.id, std::slice::from_ref(&src));
    let inc = wait_incoming(&r.b, &[], "bytes staged", running_with_progress);
    r.rb.refuse(true);
    r.rb.cut();
    wait_transfer(&r.b, inc.offer, "suspended", |t| {
        t.state == TransferState::Suspended
    });
    assert_eq!(
        r.b.call(Cmd::AcquireLifecycle).unwrap_err().code,
        "sesi_aktif"
    );
    wait_transfer(
        &r.b,
        inc.offer,
        "retention expired offline",
        |t| matches!(&t.state, TransferState::Failed { why } if why == "expired"),
    );
    assert_clean(&r.b);
    assert_lifecycle_available(&r.b);
}

#[test]
fn permission_revoked_while_suspended_cleans_staging() {
    let r = Rig::new();
    r.auto_accept_all();
    r.b.call_ok(Cmd::ClosePairing);
    let src = write_file(r.scratch.path(), "dicabut.bin", 4 * MIB, 8);
    r.rb.throttle(Some(2 * MIB as u64));
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    let inc = wait_incoming(&r.b, &[], "B menerima data", running_with_progress);
    r.rb.refuse(true);
    r.rb.cut();
    wait_transfer(&r.b, inc.offer, "tertangguh", |t| {
        t.state == TransferState::Suspended
    });
    assert!(
        !leftovers(r.b.dir.path()).is_empty(),
        "staging tertangguh seharusnya dipertahankan"
    );
    assert_eq!(
        r.b.call(Cmd::AcquireLifecycle).unwrap_err().code,
        "sesi_aktif"
    );
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: Perms {
            files_receive: false,
            ..all_perms()
        },
    });
    wait_transfer(&r.b, inc.offer, "batal/gagal setelah izin dicabut", |t| {
        is_final(&t.state) && !is_done(&t.state)
    });
    assert_clean(&r.b);
    assert_lifecycle_available(&r.b);

    r.rb.refuse(false);
    r.rb.throttle(None);
    r.a.wait_online(&r.b);
    let at_a = wait_transfer(&r.a, offer, "pengirim berakhir tanpa Done", |t| {
        is_final(&t.state)
    });
    assert!(!is_done(&at_a.state), "tidak boleh selesai: {at_a:?}");
    assert!(
        never(QUIET, || recv_dir(&r.b).join("dicabut.bin").exists()),
        "berkas terbit padahal izin dicabut"
    );
    assert_clean(&r.b);
}

// ------------------------------------------------------------------ konflik

/// Kirim a.txt + b.txt; di B sudah ada b.txt lama. Kembali saat B menampilkan Conflict.
/// Mengembalikan `(rig, offer di A, offer di B, folder sumber)`.
fn conflict_setup() -> (Rig, OfferId, OfferId, PathBuf, PathBuf) {
    let r = Rig::new();
    update_settings(&r.b, |s| s.auto_accept_files = true);
    fs::write(recv_dir(&r.b).join("b.txt"), b"lama").unwrap();
    let a_txt = write_file(r.scratch.path(), "a.txt", 5_000, 9);
    let b_txt = write_file(r.scratch.path(), "b.txt", 6_000, 10);
    let offer = send(&r.a, r.b.id, &[a_txt.clone(), b_txt.clone()]);
    let at_b = wait_incoming(&r.b, &[], "konflik di B", |t| {
        matches!(&t.state, TransferState::Conflict { .. })
    });
    match &at_b.state {
        TransferState::Conflict { entries } => assert_eq!(entries, &["b.txt".to_string()]),
        other => panic!("{other:?}"),
    }
    assert!(at_b.answer_in_ms.is_some_and(|ms| ms > 0 && ms <= 300_000));
    assert_eq!(at_b.partial.as_ref().unwrap().total, 2);
    assert_eq!(at_b.received_results().unwrap()[0].entry, "a.txt");
    // Entri pertama sudah terbit sebelum konflik dilaporkan.
    assert_same_file(&a_txt, &recv_dir(&r.b).join("a.txt"));
    assert_eq!(fs::read(recv_dir(&r.b).join("b.txt")).unwrap(), b"lama");
    (r, offer, at_b.offer, a_txt, b_txt)
}

fn resolve(p: &TestPeer, offer: OfferId, action: EntryAction) {
    p.call_ok(Cmd::ResolveTransfer {
        offer,
        actions: vec![("b.txt".to_string(), action)],
    });
}

#[test]
fn conflict_after_first_entry_rename_completes_on_both_sides() {
    let (r, offer, at_b, a_txt, b_txt) = conflict_setup();
    resolve(&r.b, at_b, EntryAction::Rename("b-baru.txt".into()));
    let vb = wait_done(&r.b, at_b);
    let va = wait_done(&r.a, offer);
    let (eb, ea) = (done_entries(&vb), done_entries(&va));
    assert_eq!(eb, ea, "hasil harus sama di kedua UI");
    assert_eq!(ea.len(), 2);
    assert!(ea
        .iter()
        .any(|e| e.entry == "a.txt" && matches!(e.outcome, EntryOutcomeView::Published { .. })));
    assert!(ea.iter().any(|e| e.entry == "b.txt"
        && matches!(&e.outcome, EntryOutcomeView::Published { renamed: Some(n) } if n == "b-baru.txt")));
    assert_eq!(fs::read(recv_dir(&r.b).join("b.txt")).unwrap(), b"lama");
    assert_same_file(&b_txt, &recv_dir(&r.b).join("b-baru.txt"));
    assert_same_file(&a_txt, &recv_dir(&r.b).join("a.txt"));
    assert_clean(&r.b);
}

#[test]
fn conflict_after_first_entry_skip_completes_on_both_sides() {
    let (r, offer, at_b, a_txt, _) = conflict_setup();
    resolve(&r.b, at_b, EntryAction::Skip);
    let vb = wait_done(&r.b, at_b);
    let va = wait_done(&r.a, offer);
    let (eb, ea) = (done_entries(&vb), done_entries(&va));
    assert_eq!(eb, ea);
    assert!(ea
        .iter()
        .any(|e| e.entry == "b.txt" && e.outcome == EntryOutcomeView::Skipped));
    assert_eq!(fs::read(recv_dir(&r.b).join("b.txt")).unwrap(), b"lama");
    assert_eq!(names(&recv_dir(&r.b)), ["a.txt", "b.txt"]);
    assert_same_file(&a_txt, &recv_dir(&r.b).join("a.txt"));
    assert_clean(&r.b);
}

#[test]
fn conflict_after_first_entry_cancel_ends_both_sides_without_touching_the_old_file() {
    let (r, offer, at_b, a_txt, _) = conflict_setup();
    r.b.call_ok(Cmd::CancelTransfer { offer: at_b });
    let vb = wait_transfer(&r.b, at_b, "B batal", |t| {
        is_final(&t.state) && !is_done(&t.state)
    });
    assert_eq!(vb.state, TransferState::Cancelled);
    assert_eq!(vb.answer_in_ms, None);
    assert_eq!(vb.partial.as_ref().unwrap().total, 2);
    assert_eq!(
        vb.received_results().unwrap(),
        [EntryResult {
            entry: "a.txt".into(),
            outcome: EntryOutcomeView::Published { renamed: None },
        }]
    );
    assert_eq!(
        vb.can_reveal,
        cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
    );
    assert_same_file(&a_txt, &recv_dir(&r.b).join("a.txt"));
    let va = wait_transfer(&r.a, offer, "A berakhir tanpa Done", |t| is_final(&t.state));
    assert!(!is_done(&va.state), "{va:?}");
    assert_eq!(fs::read(recv_dir(&r.b).join("b.txt")).unwrap(), b"lama");
    assert!(!names(&recv_dir(&r.b)).iter().any(|n| n.starts_with("b-")));
    assert_clean(&r.b);
    assert_clean(&r.a);
}

#[test]
fn cut_right_after_last_publication_leaves_one_copy_and_same_result_in_both_uis() {
    let r = Rig::new();
    r.auto_accept_all();
    let src = write_file(r.scratch.path(), "terbit.bin", 800_000, 11);
    r.rb.throttle(Some(400_000));
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    wait_transfer(&r.a, offer, "pengirim berjalan", running_with_progress);
    // Penutup (ACK/Done) dari B tidak lagi sampai ke A pada koneksi yang sudah ada.
    r.rb.freeze_existing(Dir::ToClient);
    assert!(
        poll_until(WAIT, || recv_dir(&r.b).join("terbit.bin").exists()),
        "B tidak menerbitkan berkas"
    );
    r.rb.cut();
    r.rb.thaw_existing(Dir::ToClient);
    r.rb.throttle(None);
    let va = wait_done(&r.a, offer);
    let at_b = wait_incoming(&r.b, &[], "B selesai", |t| is_done(&t.state));
    assert_eq!(
        done_entries(&va),
        done_entries(&at_b),
        "hasil beda antar UI"
    );
    assert_eq!(names(&recv_dir(&r.b)), vec!["terbit.bin".to_string()]);
    assert_same_file(&src, &recv_dir(&r.b).join("terbit.bin"));
    assert_clean(&r.a);
    assert_clean(&r.b);
}

// ------------------------------------------------------------------ tidak saling menunda

#[test]
fn slow_data_handshake_of_one_peer_delays_neither_another_peers_transfer_nor_revocation() {
    let r = Rig::new();
    r.auto_accept_all();
    let for_b = write_file(r.scratch.path(), "ke-b.bin", 100_000, 12);
    let for_c = write_file(r.scratch.path(), "ke-c.bin", 100_000, 13);
    r.rb.hold_new(true);
    let ob = send(&r.a, r.b.id, std::slice::from_ref(&for_b));
    assert!(
        poll_until(WAIT, || r.rb.held() == 1),
        "koneksi data ke B tidak terlihat tertahan"
    );

    // Selagi jabat tangan B tertahan: transfer ke C selesai.
    let oc = send(&r.a, r.c.id, std::slice::from_ref(&for_c));
    wait_done(&r.a, oc);
    assert_eq!(r.rb.held(), 1, "koneksi B masih tertahan saat C selesai");
    assert_same_file(&for_c, &recv_dir(&r.c).join("ke-c.bin"));

    // Pencabutan izin dibalas segera dan berlaku selagi dial B tertahan.
    let t0 = Instant::now();
    r.a.call_ok(Cmd::SetPerms {
        peer: r.b.id,
        perms: Perms {
            files_send: false,
            ..all_perms()
        },
    });
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "SetPerms lambat: {:?}",
        t0.elapsed()
    );
    wait_transfer(&r.a, ob, "transfer ke B berakhir tanpa Done", |t| {
        is_final(&t.state) && !is_done(&t.state)
    });
    assert_eq!(r.rb.held(), 1, "dial B masih tertahan saat izin berlaku");

    r.rb.release_held();
    assert!(
        never(QUIET, || recv_dir(&r.b).join("ke-b.bin").exists()),
        "berkas terbit ke B padahal izin dicabut"
    );
    assert_clean(&r.b);
}

// ------------------------------------------------------------------ batas ukuran dan input

#[test]
fn file_above_the_route_limit_is_refused_with_a_notice_and_small_ones_still_flow() {
    let r = Rig::with(|_, o| {
        o.limits(Limits {
            max_file_bytes_fast: 1024,
            ..Limits::default()
        })
    });
    r.auto_accept_all();
    let big = write_file(r.scratch.path(), "terlalu-besar.bin", 4096, 14);
    let small = write_file(r.scratch.path(), "kecil.bin", 512, 15);
    r.a.take_events();
    let res = r.a.call(Cmd::SendFiles {
        peer: r.b.id,
        paths: vec![big],
    });
    let (code, message) = r.a.expect_event("Notice penolakan ukuran", |e| match e {
        EngineEvent::Notice { code, message } => Some((*code, message.clone())),
        _ => None,
    });
    assert_eq!(code, "file_too_large", "{message}");
    // Loopback = rute cepat: pesan kelas rute lambat ("rute IP", transfer_mgr.rs) tidak berlaku.
    assert!(message.contains("exceeds the file size limit"), "{message}");
    if let Ok(Reply::Offer { offer }) = res {
        // Bila tawaran sempat terbit, ia harus berakhir tanpa Done.
        let t = wait_transfer(&r.a, offer, "ditolak", |t| is_final(&t.state));
        assert!(!is_done(&t.state));
    }
    assert!(
        never(QUIET, || r
            .b
            .sharing_view()
            .transfers
            .iter()
            .any(|t| is_done(&t.state))),
        "berkas besar sampai"
    );
    assert!(!recv_dir(&r.b).join("terlalu-besar.bin").exists());

    let offer = send(&r.a, r.b.id, std::slice::from_ref(&small));
    wait_done(&r.a, offer);
    assert_same_file(&small, &recv_dir(&r.b).join("kecil.bin"));
}

#[test]
fn input_keeps_being_applied_while_a_large_transfer_runs() {
    let r = Rig::new();
    r.auto_accept_all();
    r.focus(&r.b);
    let src = write_file(r.scratch.path(), "lama.bin", 8 * MIB, 16);
    r.rb.throttle(Some(2 * MIB as u64));
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    wait_transfer(&r.a, offer, "transfer berjalan", running_with_progress);
    let key = Input::Down(Control::Key(7));
    r.a.source.emit(Captured::Input {
        input: key,
        at: Instant::now(),
    });
    assert!(
        poll_until(WAIT, || r.b.sink.inputs().contains(&key)),
        "input tidak diterapkan selama transfer; sink B: {:?}",
        r.b.sink.inputs()
    );
    assert!(
        !is_final(&r.a.sharing_view().transfer(offer).unwrap().state),
        "transfer sudah selesai sebelum input diterapkan (tes tak bermakna)"
    );
    r.a.source.emit(Captured::Input {
        input: Input::Up(Control::Key(7)),
        at: Instant::now(),
    });
    r.rb.throttle(None);
    wait_done(&r.a, offer);
    assert_same_file(&src, &recv_dir(&r.b).join("lama.bin"));
}

// ------------------------------------------------------------------ clipboard-file

fn clipboard_file_rig(len: usize, seed: u8) -> (Rig, PathBuf) {
    let r = Rig::new();
    let src = write_file(r.scratch.path(), "klip.bin", len, seed);
    r.a.clipboard.external_set_files(vec![src.clone()]);
    settle(&r.a);
    (r, src)
}

#[test]
fn clipboard_file_copied_on_hub_reaches_target_cache_and_becomes_ready_to_paste() {
    let (r, src) = clipboard_file_rig(120_000, 17);
    r.focus(&r.b);
    assert!(
        poll_until(WAIT, || wrote_files(&r.b)),
        "B tidak menulis berkas ke clipboard"
    );
    let ClipContent::Files(paths) = r.b.clipboard.content() else {
        panic!("clipboard B bukan berkas: {:?}", r.b.clipboard.content());
    };
    assert_eq!(paths.len(), 1);
    assert!(
        paths[0].starts_with(r.b.dir.path().join("cache").canonicalize().unwrap()),
        // Cache::open mengkanonikalkan jalur (macOS: /var -> /private/var).
        "URL harus menunjuk cache B, bukan sumber: {:?}",
        paths[0]
    );
    assert_ne!(paths[0], src);
    assert_same_file(&src, &paths[0]);
    r.b.expect_sharing("Siap ditempel", |v| {
        v.clipboard.status == ClipboardStatus::Applied
    });
}

/// Dua perangkat setara: berpasangan dengan izin penuh, tidak ada pengendali.
fn flat_pair() -> (TestPeer, TestPeer) {
    let a = TestPeer::start(PeerOpts::new("setara-a").sharing());
    let b = TestPeer::start(PeerOpts::new("setara-b").sharing());
    pair_with(
        &b,
        &a,
        PairOpts {
            via: None,
            host_perms: all_perms(),
            guest_perms: all_perms(),
            make_controller: false,
        },
    );
    wait_session(&a, &b);
    for p in [&a, &b] {
        p.expect_state("tidak ada pengendali", |s| !s.me.controller);
        update_settings(p, |s| s.auto_accept_files = true);
    }
    (a, b)
}

#[test]
fn clipboard_without_controller_spreads_text_and_sends_files_only_on_request() {
    let (a, b) = flat_pair();
    b.clipboard.external_set_text("teks setara");
    settle(&b);
    wait_clip(&a, text("teks setara"));

    let scratch = TempDir::new("berkas-setara");
    let src = write_file(scratch.path(), "klip-b.bin", 90_000, 23);
    b.clipboard.external_set_files(vec![src.clone()]);
    settle(&b);
    assert!(
        never(QUIET, || wrote_files(&a)),
        "berkas tidak boleh tersebar otomatis"
    );
    b.call_ok(Cmd::ClipboardSend { peer: a.id });
    assert!(
        poll_until(WAIT, || wrote_files(&a)),
        "A tidak menerima berkas kiriman B"
    );
    let ClipContent::Files(paths) = a.clipboard.content() else {
        panic!("clipboard A bukan berkas: {:?}", a.clipboard.content());
    };
    assert_same_file(&src, &paths[0]);
}

#[test]
fn clipboard_file_manifest_failure_then_next_copy_on_all_routes() {
    for (source_is_hub, relay) in [(true, false), (false, false), (false, true)] {
        let r = Rig::new();
        let (source, target) = if source_is_hub {
            r.focus(&r.b);
            (&r.a, &r.b)
        } else if relay {
            r.focus(&r.c);
            (&r.b, &r.c)
        } else {
            (&r.b, &r.a)
        };
        source
            .clipboard
            .external_set_files(vec![r.scratch.path().join("hilang")]);
        target.expect_sharing("manifest gagal", |v| {
            v.clipboard.status == ClipboardStatus::Failed
        });
        assert!(!wrote_files(target));
        let src = write_file(r.scratch.path(), "pulih.bin", 24_000, 7);
        source.clipboard.external_set_files(vec![src.clone()]);
        target.expect_sharing("publikasi berikutnya berhasil", |v| {
            v.clipboard.status == ClipboardStatus::Applied
        });
        let ClipContent::Files(paths) = target.clipboard.content() else {
            panic!("referensi cache belum terbit")
        };
        assert_eq!(paths.len(), 1);
        assert!(paths[0].starts_with(target.dir.path().join("cache").canonicalize().unwrap()));
        assert_same_file(&src, &paths[0]);
        assert_clean(target);
    }
}

// Jam hanya digeser di Sharing supaya heartbeat TLS dan lease input tetap nyata.
// Hasil worker asli ditahan sampai sesudah deadline awal.
mod preparation {
    use super::*;
    use std::any::Any;
    use std::sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst},
        Arc,
    };
    use tetituts::{
        engine::{
            api::{DataDialer, EngineConfig, HookHost, JobTx, SharingHooks},
            sharing::Sharing,
        },
        link::{ControlBinding, SendError},
        ports::ClipboardBackend,
        proto::{Caps, RouteClass},
    };

    #[derive(Default)]
    struct Gate {
        seconds: AtomicU64,
        scheduled: AtomicBool,
        snapshots: AtomicUsize,
        legacy: bool,
        cut_data: AtomicBool,
        cut_connections: AtomicUsize,
        held_result: AtomicBool,
    }
    // Satu kegagalan baca per injeksi. Salinan pengganti terjadi sebelum retry.
    #[derive(Default)]
    struct BusyRead {
        inject: AtomicBool,
        replacement: std::sync::Mutex<Option<PathBuf>>,
    }
    struct SourceClipboard {
        inner: tetituts::testkit::MemoryClipboard,
        fault: Arc<BusyRead>,
    }
    use tetituts::ports::{ClipCaps, ClipMeta, ClipRead, ClipWriteError};
    impl ClipboardBackend for SourceClipboard {
        fn caps(&self) -> ClipCaps {
            self.inner.caps()
        }
        fn change_token(&self) -> u64 {
            self.inner.change_token()
        }
        fn peek(&self) -> std::io::Result<ClipMeta> {
            self.inner.peek()
        }
        fn read(&self) -> std::io::Result<ClipRead> {
            if self.fault.inject.swap(false, SeqCst) {
                if let Some(next) = self.fault.replacement.lock().unwrap().take() {
                    self.inner.handle().external_set_files(vec![next]);
                }
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            self.inner.read()
        }
        fn write_text(&mut self, text: &str, token: u64) -> Result<u64, ClipWriteError> {
            self.inner.write_text(text, token)
        }
        fn write_files(&mut self, paths: &[PathBuf], token: u64) -> Result<u64, ClipWriteError> {
            self.inner.write_files(paths, token)
        }
        fn clear_if_token(&mut self, token: u64) -> std::io::Result<bool> {
            self.inner.clear_if_token(token)
        }
    }
    type Worker = Box<dyn FnOnce(JobTx) + Send>;

    struct Host<'a, 'b> {
        real: &'a mut HookCtx<'b>,
        gate: &'a Gate,
        clipboard: Option<&'a mut SourceClipboard>,
        manifest: &'a mut Option<Worker>,
    }
    impl HookHost for Host<'_, '_> {
        fn now(&self) -> Instant {
            self.real.now() + Duration::from_secs(self.gate.seconds.load(SeqCst))
        }
        fn negotiated_caps(&self, p: DeviceId) -> Caps {
            let caps = self.real.negotiated_caps(p);
            if self.gate.legacy {
                caps - Caps::CLIP_PREPARE_PROGRESS
            } else {
                caps
            }
        }
        fn spawn(&mut self, name: &str, job: Worker) {
            if name == "xfer-manifest" && self.gate.seconds.load(SeqCst) == 0 {
                *self.manifest = Some(job);
                self.gate.scheduled.store(true, SeqCst);
            } else {
                self.real.spawn(name, job);
            }
        }
        fn send(&mut self, p: DeviceId, m: Message) -> Result<(), SendError> {
            // Peer lama tetap tersambung dan diam. Tujuan wajib mengakhiri
            // persiapan dengan jam lokal walaupun tidak menerima terminal.
            if self.gate.legacy
                && (60..80).contains(&self.gate.seconds.load(SeqCst))
                && matches!(
                    m,
                    Message::TransferCancel { .. } | Message::ClipResult { applied: false, .. }
                )
            {
                return Ok(());
            }
            self.real.send(p, m)
        }
        fn data_dialer(&self, p: DeviceId) -> Option<DataDialer> {
            self.real.data_dialer(p)
        }
        fn binding(&self, p: DeviceId) -> Option<ControlBinding> {
            self.real.binding(p)
        }
        fn route_class(&self, p: DeviceId) -> Option<RouteClass> {
            self.real.route_class(p)
        }
        fn perms(&self, p: DeviceId) -> Option<(Perms, Perms)> {
            self.real.perms(p)
        }
        fn peers(&self) -> Vec<DeviceId> {
            self.real.peers()
        }
        fn focus(&self) -> FocusView {
            self.real.focus()
        }
        fn lease_active(&self, p: DeviceId) -> bool {
            self.real.lease_active(p)
        }
        fn is_controller(&self) -> bool {
            self.real.is_controller()
        }
        fn emit(&mut self, e: EngineEvent) {
            self.real.emit(e);
        }
        fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
            match &mut self.clipboard {
                Some(clip) => *clip,
                None => self.real.clipboard(),
            }
        }
        fn close_peer(&mut self, p: DeviceId) {
            self.real.close_peer(p);
        }
    }

    struct Hooks {
        sharing: Sharing,
        clipboard: Option<SourceClipboard>,
        gate: Arc<Gate>,
        manifest: Option<Worker>,
        jobs: Vec<Box<dyn Any + Send>>,
    }

    impl Hooks {
        fn call(&mut self, real: &mut HookCtx<'_>, f: impl FnOnce(&mut Sharing, &mut HookCtx<'_>)) {
            let mut host = Host {
                real,
                gate: &self.gate,
                clipboard: self.clipboard.as_mut(),
                manifest: &mut self.manifest,
            };
            f(&mut self.sharing, &mut HookCtx::new(&mut host))
        }
    }

    impl SharingHooks for Hooks {
        fn on_message(&mut self, cx: &mut HookCtx<'_>, p: DeviceId, m: &Message) {
            self.call(cx, |s, c| s.on_message(c, p, m));
            if matches!(m, Message::ClipPrepareProgress { .. }) {
                self.gate.snapshots.fetch_add(1, SeqCst);
            }
        }
        fn on_command(&mut self, cx: &mut HookCtx<'_>, m: &Cmd) {
            self.call(cx, |s, c| s.on_command(c, m));
        }
        fn on_focus_changed(&mut self, cx: &mut HookCtx<'_>, a: FocusView, b: FocusView) {
            self.call(cx, |s, c| s.on_focus_changed(c, a, b));
        }
        fn on_target_lease_changed(
            &mut self,
            cx: &mut HookCtx<'_>,
            l: Option<(DeviceId, LeasePurpose)>,
        ) {
            self.call(cx, |s, c| s.on_target_lease_changed(c, l));
        }
        fn on_peer_gone(&mut self, cx: &mut HookCtx<'_>, p: DeviceId) {
            self.call(cx, |s, c| s.on_peer_gone(c, p));
        }
        fn on_data_connection(
            &mut self,
            cx: &mut HookCtx<'_>,
            p: DeviceId,
            o: OfferId,
            n: Connection,
        ) {
            if self.gate.cut_data.load(SeqCst) {
                // Keep the fault active through retries; a fast reconnect must
                // not turn the failure scenario into a successful transfer.
                self.gate.cut_connections.fetch_add(1, SeqCst);
            } else {
                self.call(cx, |s, c| s.on_data_connection(c, p, o, n));
            }
        }
        fn on_job(&mut self, cx: &mut HookCtx<'_>, j: Box<dyn Any + Send>) {
            if self.gate.seconds.load(SeqCst) < 80 {
                self.jobs.push(j);
                self.gate.held_result.store(true, SeqCst);
            } else {
                self.call(cx, |s, c| s.on_job(c, j));
            }
        }
        fn tick(&mut self, cx: &mut HookCtx<'_>, _: Instant) {
            let seconds = self.gate.seconds.load(SeqCst);
            if seconds >= 40 {
                if let Some(j) = self.manifest.take() {
                    cx.spawn("xfer-manifest", j);
                }
            }
            self.call(cx, |s, c| {
                let now = c.now();
                s.tick(c, now);
            });
            if seconds >= 80 {
                for j in std::mem::take(&mut self.jobs) {
                    self.call(cx, |s, c| s.on_job(c, j));
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Scenario {
        Progress,
        Legacy,
        HashMismatch,
        BrokenChannel,
    }

    #[test]
    fn clipboard_file_preparation_progress_all_routes() {
        all_routes(Scenario::Progress, false);
    }
    #[test]
    fn clipboard_file_legacy_timeout_all_routes() {
        all_routes(Scenario::Legacy, false);
    }
    #[test]
    fn clipboard_file_hash_mismatch_all_routes() {
        all_routes(Scenario::HashMismatch, false);
    }
    #[test]
    fn clipboard_file_broken_channel_all_routes() {
        all_routes(Scenario::BrokenChannel, false);
    }

    #[test]
    fn clipboard_file_recovery_replaces_a_busy_copy_all_routes() {
        all_routes(Scenario::HashMismatch, true);
    }

    fn all_routes(scenario: Scenario, replace_during_retry: bool) {
        use Scenario::*;
        let legacy = scenario == Legacy;
        for (local, relay) in [(true, false), (false, false), (false, true)] {
            let scratch = TempDir::new("fase-persiapan");
            let gate = Arc::new(Gate {
                legacy,
                cut_data: AtomicBool::new(scenario == BrokenChannel),
                ..Gate::default()
            });
            let (mem, source) = tetituts::testkit::MemoryClipboard::pair();
            let fault = Arc::new(BusyRead::default());
            let mut injected = Some(SourceClipboard {
                inner: mem,
                fault: fault.clone(),
            });
            let source_name = if local { "hub" } else { "tujuan-b" };
            let r = Rig::with(|name, mut opts| {
                let id = opts
                    .identity
                    .take()
                    .unwrap_or_else(|| Identity::generate().unwrap());
                let dir = scratch.path().join(name);
                let cfg = EngineConfig::new(name, 1, "uji", dir.join("terima"), dir.join("cache"));
                let settings = Settings::secure_defaults(name, 1, cfg.receive_dir.clone());
                let sharing = Sharing::new(id.fingerprint(), &cfg, &settings);
                opts.identity(id).hooks(Hooks {
                    sharing,
                    clipboard: if name == source_name {
                        injected.take()
                    } else {
                        None
                    },
                    gate: gate.clone(),
                    manifest: None,
                    jobs: Vec::new(),
                })
            });
            let target = if local {
                r.focus(&r.b);
                &r.b
            } else if relay {
                r.focus(&r.c);
                &r.c
            } else {
                &r.a
            };
            let src = write_file(scratch.path(), "lambat", 6000, 53);
            fault.inject.store(true, SeqCst);
            source.external_set_files(vec![src.clone()]);
            assert!(poll_until(WAIT, || gate.scheduled.load(SeqCst)));
            target.expect_sharing("tujuan menunggu manifest", |v| {
                v.clipboard.status == ClipboardStatus::Receiving
            });
            gate.seconds.store(40, SeqCst);
            if !legacy {
                let legs = if relay { 2 } else { 1 };
                assert!(poll_until(WAIT, || gate.snapshots.load(SeqCst) >= legs));
            }
            gate.seconds.store(70, SeqCst);
            if legacy {
                target.expect_sharing("persiapan tak teramati", |v| {
                    v.clipboard.status == ClipboardStatus::Failed
                });
                assert_eq!(gate.snapshots.load(SeqCst), 0);
            }
            if scenario == HashMismatch {
                assert!(poll_until(WAIT, || gate.held_result.load(SeqCst)));
                fs::write(&src, vec![0u8; 6000]).unwrap();
            }
            gate.seconds.store(80, SeqCst);
            if scenario == BrokenChannel {
                assert!(poll_until(WAIT, || gate.cut_connections.load(SeqCst) > 0));
                // StartSend/StartReceive and worker results arrive asynchronously.
                // Keep advancing time until failure instead of jumping once before
                // a delayed StartReceive has installed its data-wait deadline.
                // Every retry needs a real data handshake, so each cut connection
                // renews the wall-clock budget. Retries are bounded, so this is too.
                let mut cuts = gate.cut_connections.load(SeqCst);
                let mut deadline = Instant::now() + WAIT;
                let failed = loop {
                    if target.sharing_view().clipboard.status == ClipboardStatus::Failed {
                        break true;
                    }
                    let seen = gate.cut_connections.load(SeqCst);
                    if seen != cuts {
                        cuts = seen;
                        deadline = Instant::now() + WAIT;
                    }
                    if Instant::now() >= deadline {
                        break false;
                    }
                    gate.seconds.fetch_add(1, SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                };
                assert!(
                    failed,
                    "broken data channel did not fail after {cuts} cut connections: {:?}",
                    target.sharing_view()
                );
            } else if scenario == HashMismatch {
                target.expect_sharing("kegagalan data sampai ke clipboard", |v| {
                    v.clipboard.status == ClipboardStatus::Failed
                });
            }
            gate.cut_data.store(false, SeqCst);
            if scenario != Progress {
                let next = write_file(scratch.path(), "baru", 7000, 54);
                if replace_during_retry {
                    *fault.replacement.lock().unwrap() = Some(next.clone());
                    fault.inject.store(true, SeqCst);
                    source.external_set_files(vec![src.clone()]);
                } else {
                    source.external_set_files(vec![next.clone()]);
                }
                target.expect_sharing("slot kembali tersedia", |v| {
                    v.clipboard.status == ClipboardStatus::Applied
                });
                let ClipContent::Files(paths) = target.clipboard.content() else {
                    panic!("cache berikut")
                };
                assert_same_file(&next, &paths[0]);
            } else {
                target.expect_sharing("progres memperpanjang persiapan", |v| {
                    v.clipboard.status == ClipboardStatus::Applied
                });
                let ClipContent::Files(paths) = target.clipboard.content() else {
                    panic!("cache")
                };
                assert_same_file(&src, &paths[0]);
            }
            assert!(!fault.inject.load(SeqCst));
            assert_eq!(target.clipboard.writes().len(), 1);
        }
    }
}

/// Mulai unduhan clipboard-file lambat ke B dan tunggu sampai berjalan.
fn start_slow_clipboard_download() -> (Rig, PathBuf) {
    // Salinan lokal B dibuat DULU dan diumumkan ke hub; salinan berkas di hub datang
    // kemudian sehingga `latest` hub = berkas hub. Bila urutannya terbalik,
    // `latest` = teks B dan hub tidak menawarkan apa pun ke B (bukan galat kait).
    let r = Rig::new();
    r.b.clipboard.external_set_text("lokal lama di B");
    settle(&r.b);
    let src = write_file(r.scratch.path(), "klip.bin", 4 * MIB, 18);
    r.a.clipboard.external_set_files(vec![src.clone()]);
    settle(&r.a);
    r.rb.throttle(Some(MIB as u64));
    r.focus(&r.b);
    r.b.expect_sharing("B mengunduh", |v| {
        v.transfers.iter().any(running_with_progress)
    });
    // "Menyiapkan file. Clipboard lokal masih aktif": clipboard B belum diganti.
    assert_eq!(r.b.clipboard.content(), text("lokal lama di B"));
    assert_eq!(
        r.b.sharing_view().clipboard.status,
        ClipboardStatus::Receiving
    );
    (r, src)
}

#[test]
fn new_local_copy_during_clipboard_file_download_cancels_publication() {
    let (r, _src) = start_slow_clipboard_download();
    r.b.clipboard.external_set_text("salinan lokal baru");
    r.b.expect_sharing("unduhan berakhir", |v| {
        !v.transfers.is_empty() && v.transfers.iter().all(|t| is_final(&t.state))
    });
    assert!(
        never(QUIET, || wrote_files(&r.b)),
        "berkas terbit padahal ada salinan lokal baru"
    );
    assert_eq!(r.b.clipboard.content(), text("salinan lokal baru"));
    assert_ne!(
        r.b.sharing_view().clipboard.status,
        ClipboardStatus::Applied
    );
    assert_clean(&r.b);
}

#[test]
fn focus_move_during_clipboard_file_download_cancels_it() {
    let (r, src) = start_slow_clipboard_download();
    r.focus(&r.c);
    r.b.expect_sharing("unduhan B berakhir", |v| {
        !v.transfers.is_empty() && v.transfers.iter().all(|t| is_final(&t.state))
    });
    assert!(
        never(QUIET, || wrote_files(&r.b)),
        "B menerbitkan berkas setelah fokus pindah"
    );
    assert_eq!(r.b.clipboard.content(), text("lokal lama di B"));
    assert_clean(&r.b);
    // Kontrol positif: C (fokus baru) menerima dan menyiapkan berkasnya.
    assert!(
        poll_until(WAIT, || wrote_files(&r.c)),
        "C tidak menerima berkas"
    );
    let ClipContent::Files(paths) = r.c.clipboard.content() else {
        panic!("clipboard C: {:?}", r.c.clipboard.content());
    };
    assert_same_file(&src, &paths[0]);
}

// ------------------------------------------------------------------ nama NFD

#[test]
fn nfd_file_name_is_received_as_nfc() {
    let r = Rig::new();
    r.auto_accept_all();
    let nfd = "Cafe\u{301}.txt";
    let nfc = "Caf\u{e9}.txt";
    let src = write_file(r.scratch.path(), nfd, 2_000, 19);
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    wait_done(&r.a, offer);
    assert_eq!(names(&recv_dir(&r.b)), vec![nfc.to_string()]);
    assert_same_file(&src, &recv_dir(&r.b).join(nfc));
}

// ------------------------------------------------------------------ jalur produksi (T1/T2)

/// Tanpa `PeerOpts::sharing()`/`hooks`: engine memasang kait berbaginya sendiri, jalur
/// yang sama dengan `engine::start` (T1). Clipboard dan berkas mengalir, dan transfer
/// terlihat di `AppState` engine penuh (T2), bukan hanya di `State` parsial kait.
#[test]
fn production_engine_without_explicit_hooks_shares_clipboard_and_files() {
    let r = Rig::with(|_, o| PeerOpts {
        sharing: false,
        ..o
    });
    r.auto_accept_all();
    r.a.clipboard.external_set_text("jalur produksi");
    settle(&r.a);
    r.focus(&r.b);
    wait_clip(&r.b, text("jalur produksi"));
    let src = write_file(r.scratch.path(), "produksi.bin", 200_000, 23);
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    wait_done(&r.a, offer);
    r.b.expect_state("transfer Done di AppState engine B", |s| {
        s.transfers
            .iter()
            .any(|t| t.offer == offer && is_done(&t.state))
    });
    assert_same_file(&src, &recv_dir(&r.b).join("produksi.bin"));
}

// ------------------------------------------------------------------ T3: Hello ke kait

/// Kait yang mencatat `Hello` yang diteruskan engine: (peer, nama).
struct HelloProbe(std::sync::Arc<std::sync::Mutex<Vec<(DeviceId, String)>>>);

impl tetituts::engine::api::SharingHooks for HelloProbe {
    fn on_message(&mut self, _: &mut HookCtx<'_>, peer: DeviceId, msg: &Message) {
        if let Message::Hello { name, .. } = msg {
            self.0.lock().unwrap().push((peer, name.clone()));
        }
    }
    fn on_command(&mut self, _: &mut HookCtx<'_>, _: &Cmd) {}
    fn on_focus_changed(&mut self, _: &mut HookCtx<'_>, _: FocusView, _: FocusView) {}
    fn on_target_lease_changed(
        &mut self,
        _: &mut HookCtx<'_>,
        _: Option<(DeviceId, LeasePurpose)>,
    ) {
    }
    fn on_peer_gone(&mut self, _: &mut HookCtx<'_>, _: DeviceId) {}
    fn on_data_connection(&mut self, _: &mut HookCtx<'_>, _: DeviceId, _: OfferId, _: Connection) {}
    fn on_job(&mut self, _: &mut HookCtx<'_>, _: Box<dyn std::any::Any + Send>) {}
    fn tick(&mut self, _: &mut HookCtx<'_>, _: Instant) {}
}

/// T3: setelah sesi naik, kait menerima `Hello` lawan (nama, caps, peran pengendali)
/// yang sebelumnya ditelan engine.
#[test]
fn engine_forwards_the_peer_hello_to_the_sharing_hook() {
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let a = TestPeer::start(PeerOpts::new("hub").hooks(HelloProbe(log.clone())));
    let b = TestPeer::start(PeerOpts::new("tujuan-hello"));
    pair_with(
        &b,
        &a,
        PairOpts {
            via: None,
            host_perms: all_perms(),
            guest_perms: all_perms(),
            make_controller: true,
        },
    );
    wait_session(&a, &b);
    assert!(
        poll_until(WAIT, || log
            .lock()
            .unwrap()
            .iter()
            .any(|(p, n)| *p == b.id && n == "tujuan-hello")),
        "kait tidak melihat Hello B: {:?}",
        log.lock().unwrap()
    );
}

// ------------------------------------------------------------------ 1 GiB (hanya konduktor)

/// Jalankan eksplisit: `cargo test --test engine_sharing -- --ignored one_gib`.
#[test]
#[ignore = "1 GiB: hanya dijalankan konduktor"]
fn one_gib_transfer_hash_matches_source() {
    let r = Rig::new();
    r.auto_accept_all();
    let src = r.scratch.path().join("satu-gib.bin");
    {
        let mut f = fs::File::create(&src).expect("buat berkas 1 GiB");
        write_pseudo(&mut f, 1024 * MIB, 20);
    }
    let started = Instant::now();
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    let long = Duration::from_secs(900);
    let mut first_progress = None;
    let mut checked = 0;
    r.a.wait_sharing(
        |v| {
            v.transfer(offer).is_some_and(|t| {
                if let Some(progress) = t.preparation {
                    assert_eq!(t.done, 0);
                    assert!(progress.checked >= checked);
                    checked = progress.checked;
                    if let Some(total) = progress.total {
                        assert_eq!(total, 1 << 30);
                        assert!(checked <= total);
                    }
                }
                if t.done > 0 && first_progress.is_none() {
                    first_progress = Some(started.elapsed());
                }
                assert!(
                    !matches!(
                        t.state,
                        TransferState::Failed { .. } | TransferState::Cancelled
                    ),
                    "large transfer stopped: {:?}",
                    t.state
                );
                is_done(&t.state)
            })
        },
        long,
    )
    .expect("1 GiB selesai di pengirim");
    eprintln!("1 GiB loopback, first observed network progress {first_progress:?}, finished in {:?}, last preparation sample {checked} bytes", started.elapsed());
    let dst = recv_dir(&r.b).join("satu-gib.bin");
    assert_eq!(fs::metadata(&dst).unwrap().len(), 1024 * MIB as u64);
    assert_eq!(sha(&src), sha(&dst), "hash sumber != tujuan");
    assert_clean(&r.b);
}

// ------------------------------------------------------------------ perbaikan 1

/// B-1: relay yang konfliknya dijawab > 30 s tidak boleh dibunuh pengawas `DATA_WAIT`.
/// C-6 (review akhir): hub memakai `ManualClock`; 32 s dimajukan bertahap (bukan tidur
/// nyata) sehingga tes ini ikut suite bawaan. Pengawas `DATA_WAIT` berjalan di hub.
#[test]
fn relay_with_conflict_answered_after_32s_still_completes() {
    let r = Rig::with(|name, o| if name == "hub" { o.manual_clock() } else { o });
    r.auto_accept_all();
    fs::write(recv_dir(&r.c).join("relay.bin"), b"lama").unwrap();
    let src = write_file(r.scratch.path(), "relay.bin", 50_000, 3);
    let offer = send(&r.b, r.c.id, std::slice::from_ref(&src));
    let at_c = wait_incoming(&r.c, &[], "konflik di C", |t| {
        matches!(&t.state, TransferState::Conflict { .. })
    });
    // Langkah 500 ms: keepalive hub (Ping 2 s / offline 6 s, jam manual) tetap dijawab
    // peer berjam nyata di antara langkah.
    for _ in 0..64 {
        r.a.advance(Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(20));
    }
    r.c.call_ok(Cmd::ResolveTransfer {
        offer: at_c.offer,
        actions: vec![(
            "relay.bin".to_string(),
            EntryAction::Rename("relay-baru.bin".into()),
        )],
    });
    wait_done(&r.c, at_c.offer);
    wait_done(&r.b, offer);
    r.a.expect_sharing("relay di hub selesai, tidak gagal", |v| {
        !v.transfers.is_empty() && v.transfers.iter().all(|t| t.relay && is_done(&t.state))
    });
    assert_eq!(fs::read(recv_dir(&r.c).join("relay.bin")).unwrap(), b"lama");
    assert_same_file(&src, &recv_dir(&r.c).join("relay-baru.bin"));
    for p in [&r.a, &r.b, &r.c] {
        assert_clean(p);
    }
}

/// Hold B's verified bytes in Conflict while a second profile starts, receives,
/// changes destination and cancels its own transfer in the same folder.
#[test]
fn independent_profiles_share_destination_without_touching_each_others_stages() {
    let c_identity = Identity::generate().unwrap().credential_record().to_vec();
    let r = Rig::with(|name, opts| {
        if name == "tujuan-c" {
            opts.identity(Identity::from_credential_record(&c_identity).unwrap())
        } else {
            opts
        }
    });
    let shared = TempDir::new("shared-receive");
    let dir = shared.path().canonicalize().unwrap();
    let dest = tetituts::transfer_storage::prepare_receive_dir(&dir).unwrap();
    for peer in [&r.b, &r.c] {
        update_settings(peer, |s| s.receive_dir = dir.clone());
    }
    let src = write_file(r.scratch.path(), "payload.bin", 32 * 1024, 7);
    fs::write(dest.join("payload.bin"), b"user file").unwrap();
    let start = |peer: &TestPeer| {
        let offer = send(&r.a, peer.id, std::slice::from_ref(&src));
        wait_transfer(peer, offer, "await offer", offered);
        answer(peer, offer, true);
        wait_transfer(peer, offer, "await conflict", |t| {
            matches!(t.state, TransferState::Conflict { .. })
        });
        offer
    };
    let b = start(&r.b);
    let c = start(&r.c);
    assert_eq!(leftovers(&dir).len(), 2);
    update_settings(&r.c, |s| s.receive_dir = recv_dir(&r.c));
    update_settings(&r.c, |s| s.receive_dir = dir.clone());
    r.c.call_ok(Cmd::CancelTransfer { offer: c });
    assert!(poll_until(WAIT, || leftovers(&dir).len() == 1));
    // Start and drop a successor sharing driver for C with the same identity,
    // cache and destination. B's transfer still owns the only live stage.
    r.c.shutdown();
    let cfg = tetituts::engine::api::EngineConfig::new(
        "successor",
        0,
        "profile-c",
        dir.clone(),
        r.c.dir.path().join("cache"),
    );
    let id = Identity::from_credential_record(&c_identity).unwrap();
    let mut opts = PeerOpts::new("successor");
    let cfg_settings = Settings::secure_defaults("successor", 0, dir.clone());
    opts.hooks = Some(Box::new(tetituts::engine::sharing::Sharing::new(
        r.c.id,
        &cfg,
        &cfg_settings,
    )));
    let successor = TestPeer::start(opts.identity(id));
    // Its first tick dispatches C's sealed batch.
    let books = r.c.dir.path().join("cache/staging-ledger-v2");
    assert!(poll_until(WAIT, || fs::read_dir(&books).unwrap().all(
        |e| !e.unwrap().file_name().to_string_lossy().contains(".batch-")
    )));
    successor.shutdown();
    r.b.call_ok(Cmd::ResolveTransfer {
        offer: b,
        actions: vec![(
            "payload.bin".into(),
            EntryAction::Rename("verified.bin".into()),
        )],
    });
    wait_done(&r.b, b);
    assert_same_file(&src, &dest.join("verified.bin"));
    assert_eq!(fs::read(dest.join("payload.bin")).unwrap(), b"user file");
    assert!(leftovers(&dir).is_empty());
}

/// B-3: Forget pada pengirim yang MASIH tersambung membatalkan transfer (bukan Suspended)
/// dan membersihkan staging hub. (Pelepasan isi clipboard asal peer tidak diuji: tidak ada
/// pengamat di testkit untuk "isi dilepas".)
#[test]
fn forget_of_a_connected_sender_cancels_transfer_and_cleans_hub_staging() {
    let r = Rig::new();
    r.auto_accept_all();
    let src = write_file(r.scratch.path(), "lupa.bin", 10 * MIB, 21);
    r.rb.throttle(Some(2 * MIB as u64));
    send(&r.b, r.a.id, std::slice::from_ref(&src));
    // Cancellation needs an active transfer with staged bytes, not a particular
    // throughput within WAIT on a shared CI runner.
    let inc = wait_incoming(&r.a, &[], "hub menerima data", running_with_progress);
    assert!(!leftovers(r.a.dir.path()).is_empty(), "staging ada");
    r.a.call_ok(Cmd::Forget { peer: r.b.id });
    let t = wait_transfer(&r.a, inc.offer, "hub: berakhir (bukan Suspended)", |t| {
        is_final(&t.state)
    });
    assert!(!is_done(&t.state), "{t:?}");
    assert_clean(&r.a);
}

/// S-2 (1): izin terima dicabut di penerima SAAT tersambung: berakhir tanpa Done, staging bersih.
#[test]
fn files_receive_revoked_at_receiver_while_connected_ends_without_done_and_cleans_staging() {
    let r = Rig::new();
    r.auto_accept_all();
    let src = write_file(r.scratch.path(), "dicabut.bin", 10 * MIB, 9);
    r.rb.throttle(Some(2 * MIB as u64));
    let offer = send(&r.a, r.b.id, std::slice::from_ref(&src));
    let inc = wait_incoming(&r.b, &[], "B menerima data", running_with_progress);
    assert!(!leftovers(r.b.dir.path()).is_empty(), "staging ada");
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: Perms {
            files_receive: false,
            ..all_perms()
        },
    });
    let at_b = wait_transfer(&r.b, inc.offer, "B berakhir tanpa Done", |t| {
        is_final(&t.state)
    });
    assert!(!is_done(&at_b.state), "{at_b:?}");
    assert_clean(&r.b);
    r.rb.throttle(None);
    let at_a = wait_transfer(&r.a, offer, "pengirim berakhir", |t| is_final(&t.state));
    assert!(!is_done(&at_a.state), "tidak boleh selesai: {at_a:?}");
    assert!(
        never(QUIET, || recv_dir(&r.b).join("dicabut.bin").exists()),
        "berkas terbit padahal izin dicabut"
    );
    assert_clean(&r.b);
}

fn perms_with(f: impl FnOnce(&mut Perms)) -> Perms {
    let mut p = all_perms();
    f(&mut p);
    p
}

/// S-2 (2a): tujuan tanpa `clip_write` untuk hub tidak menerima teks saat fokus pindah.
#[test]
fn target_without_clip_write_for_hub_never_receives_text_on_focus_move() {
    let r = Rig::new();
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: perms_with(|p| p.clip_write = false),
    });
    r.a.clipboard.external_set_text("terlarang untuk B");
    settle(&r.a);
    r.focus(&r.b);
    assert!(
        never(QUIET, || !r.b.clipboard.writes().is_empty()),
        "B menerima teks tanpa izin: {:?}",
        r.b.clipboard.writes()
    );
    // A restored grant and another focus change must not replay a private copy.
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: all_perms(),
    });
    r.focus(&r.c);
    r.focus(&r.b);
    assert!(never(QUIET, || !r.b.clipboard.writes().is_empty()));
    r.a.clipboard.external_set_text("baru untuk B");
    wait_clip(&r.b, text("baru untuk B"));
}

/// Teks pengumuman B tidak boleh sampai ke hub selama `deny` aktif; setelah `allow` ia sampai.
fn announcement_blocked_until_restored(
    deny: impl FnOnce(&Rig),
    allow: impl FnOnce(&Rig),
    label: &str,
) {
    let r = Rig::new();
    let permitted = |s: &AppState| {
        s.peers
            .iter()
            .any(|p| p.id == r.a.id && p.my_perms.clip_read && p.their_perms.clip_write)
    };
    deny(&r);
    r.b.expect_state("sender sees the denial", |s| !permitted(s));
    r.b.clipboard.external_set_text("pengumuman B");
    settle(&r.b);
    assert!(
        never(QUIET, || !r.a.clipboard.writes().is_empty()),
        "{label}: hub menerapkan teks tanpa izin: {:?}",
        r.a.clipboard.writes()
    );
    // Kontrol positif: izin dipulihkan, salinan baru dari B sampai ke hub.
    allow(&r);
    r.b.expect_state("sender sees restored permissions", permitted);
    assert!(never(QUIET, || !r.a.clipboard.writes().is_empty()));
    r.b.clipboard.external_set_text("pengumuman B kedua");
    settle(&r.b);
    wait_clip(&r.a, text("pengumuman B kedua"));
}

/// S-2 (2b): B tanpa `clip_read` untuk hub (sisi sumber) tidak melayani/mengumumkan.
#[test]
fn target_without_clip_read_for_hub_is_not_fetched_by_hub() {
    announcement_blocked_until_restored(
        |r| {
            r.b.call_ok(Cmd::SetPerms {
                peer: r.a.id,
                perms: perms_with(|p| p.clip_read = false),
            });
        },
        |r| {
            r.b.call_ok(Cmd::SetPerms {
                peer: r.a.id,
                perms: all_perms(),
            });
        },
        "B clip_read=false",
    );
}

/// S-2 (2b): hub tanpa `clip_write` untuk B (sisi penerima) tidak menerapkan pengumuman B.
#[test]
fn hub_without_clip_write_for_target_does_not_apply_its_announcement() {
    announcement_blocked_until_restored(
        |r| {
            r.a.call_ok(Cmd::SetPerms {
                peer: r.b.id,
                perms: perms_with(|p| p.clip_write = false),
            });
        },
        |r| {
            r.a.call_ok(Cmd::SetPerms {
                peer: r.b.id,
                perms: all_perms(),
            });
        },
        "hub clip_write=false",
    );
}

/// `AppState.settings_rev` naik tepat saat pengaturan efektif berubah; snapshot lain
/// (mis. progres transfer) tidak menaikkannya.
#[test]
fn settings_rev_naik_hanya_saat_pengaturan_berubah() {
    let r = Rig::new();
    let before = r.a.state().settings_rev;
    assert!(before > 0, "snapshot pertama sudah berevisi");
    let mut want = r.a.state().settings;
    want.auto_accept_files = !want.auto_accept_files;
    // Balasan Simpan membawa revisi efektif saat perubahan diterapkan.
    let Reply::Settings { settings_rev } = r.a.call_ok(Cmd::UpdateSettings(want.clone())) else {
        panic!("UpdateSettings menjawab revisi");
    };
    assert_eq!(settings_rev, before + 1);
    let st =
        r.a.expect_state("revisi tercapai", |s| s.settings_rev >= settings_rev);
    assert_eq!(
        st.settings.auto_accept_files, want.auto_accept_files,
        "snapshot pada revisi itu memuat hasil Simpan"
    );
    let after = st.settings_rev;
    assert_eq!(after, settings_rev);
    // Simpan nilai yang sama: tidak ada perubahan efektif, revisi tetap.
    update_settings(&r.a, |_| {});
    settle(&r.a);
    assert_eq!(r.a.state().settings_rev, after);
}

#[test]
fn busy_listener_commits_sharing_policy_and_retries_the_saved_port() {
    let r = Rig::new();
    update_settings(&r.b, |s| s.auto_accept_files = true);
    let previous =
        r.b.expect_state("auto accept on", |s| s.settings.auto_accept_files);
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut want = previous.settings.clone();
    want.port = busy.local_addr().unwrap().port();
    want.name = "Renamed receiver".into();
    want.receive_dir = r.scratch.path().join("received");
    fs::create_dir(&want.receive_dir).unwrap();
    want.auto_accept_files = false;
    want.clipboard_paused = true;
    let disk_before = r.b.store.persisted().settings;
    let mut invalid = want.clone();
    invalid.name.clear();
    r.b.store.fail_next_settings_save();
    assert!(r.b.call(Cmd::UpdateSettings(invalid)).is_err());
    assert!(r.b.call(Cmd::UpdateSettings(want.clone())).is_err());
    assert_eq!(r.b.store.persisted().settings, disk_before);
    r.a.clipboard.external_set_text("before commit");
    r.a.call_ok(Cmd::ClipboardSend { peer: r.b.id });
    wait_clip(&r.b, text("before commit"));
    assert_eq!(r.b.state().settings, previous.settings);
    let Reply::Settings { settings_rev } = r.b.call_ok(Cmd::UpdateSettings(want.clone())) else {
        panic!("expected committed settings revision")
    };
    assert_eq!(settings_rev, previous.settings_rev + 1);
    assert_eq!(r.b.store.persisted().settings, Some(want.clone()));
    let state = r.b.expect_state("saved sharing policy", |s| {
        s.settings_rev == settings_rev && s.clipboard.paused
    });
    assert_eq!(state.me.port, previous.me.port);
    assert_eq!(state.settings, want);
    assert!(r
        .b
        .wait_event(
            |e| match e {
                EngineEvent::Notice {
                    code: "listen_gagal",
                    message,
                } => Some(message.clone()),
                _ => None,
            },
            QUIET
        )
        .unwrap()
        .contains("retry"));
    let file = write_file(r.scratch.path(), "approval.txt", 100, 4);
    let offer = send(&r.a, r.b.id, &[file]);
    wait_transfer(&r.b, offer, "approval required", offered);
    answer(&r.b, offer, true);
    wait_done(&r.b, offer);
    assert!(want.receive_dir.join("approval.txt").is_file());
    r.a.clipboard.external_set_text("private copy");
    r.focus(&r.b);
    assert!(never(QUIET, || r.b.clipboard.content() == text("private copy")));
    drop(busy);
    r.b.call_ok(Cmd::SetListening(true));
    let state =
        r.b.expect_state("retry bound saved port", |s| s.me.port == want.port);
    assert_eq!(state.settings_rev, settings_rev);
    r.b.call_ok(Cmd::SetListening(true));
    assert_eq!(r.b.state().settings_rev, settings_rev);
}

#[test]
fn relay_reacts_to_control_and_both_file_permissions_without_reconnecting() {
    let r = Rig::new();
    let available = |want| {
        r.b.expect_state("relay permissions reflected", |s| {
            s.roster
                .iter()
                .any(|p| p.id == r.c.id && p.files_receive == want)
        });
    };
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: Perms {
            control: false,
            ..all_perms()
        },
    });
    r.b.expect_state("revoked roster", |s| s.roster.is_empty());
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: all_perms(),
    });
    available(true);
    for (peer, perms) in [
        (
            r.c.id,
            Perms {
                files_send: false,
                ..all_perms()
            },
        ),
        (
            r.b.id,
            Perms {
                files_receive: false,
                ..all_perms()
            },
        ),
    ] {
        r.a.call_ok(Cmd::SetPerms { peer, perms });
        available(false);
        assert!(r
            .b
            .call(Cmd::SendFilesOnRoute {
                peer: r.c.id,
                paths: vec!["file".into()],
                relayed: true
            })
            .is_err());
        r.a.call_ok(Cmd::SetPerms {
            peer,
            perms: all_perms(),
        });
        available(true);
    }
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: Perms {
            files_send: false,
            ..all_perms()
        },
    });
    available(false);
    r.b.call_ok(Cmd::SetPerms {
        peer: r.a.id,
        perms: all_perms(),
    });
    available(true);
}

#[test]
fn folder_and_name_change_reach_live_peer_and_relay_before_next_send() {
    let r = Rig::new();
    let dir = r.scratch.path().join("NewDestination");
    fs::create_dir(&dir).unwrap();
    update_settings(&r.c, |s| {
        s.receive_dir = dir.clone();
        s.name = "Renamed".into()
    });
    r.a.expect_state("live metadata", |s| {
        s.peers.iter().any(|p| {
            p.id == r.c.id && p.online && p.receive_label == "NewDestination" && p.name == "Renamed"
        })
    });
    r.b.expect_state("relay metadata", |s| {
        s.roster
            .iter()
            .any(|p| p.id == r.c.id && p.receive_label == "NewDestination" && p.name == "Renamed")
    });
    let file = write_file(r.scratch.path(), "review.txt", 80, 9);
    let offer = send(&r.a, r.c.id, std::slice::from_ref(&file));
    let incoming = wait_incoming(&r.c, &[], "updated destination", |_| true);
    answer(&r.c, incoming.offer, true);
    wait_done(&r.c, incoming.offer);
    wait_done(&r.a, offer);
    assert_same_file(&file, &dir.join("review.txt"));
}

#[test]
fn relay_uses_only_the_advertising_controller_session() {
    let scratch = TempDir::new("two-hubs");
    let first = TestPeer::start(PeerOpts::new("one").sharing());
    let second = TestPeer::start(PeerOpts::new("two").sharing());
    let (small, large) = if first.id < second.id {
        (&first, &second)
    } else {
        (&second, &first)
    };
    let b = TestPeer::start(PeerOpts::new("sender").sharing());
    let c = TestPeer::start(PeerOpts::new("receiver").sharing());
    for (host, guest) in [(&b, small), (&b, large), (&c, large)] {
        pair_with(
            host,
            guest,
            PairOpts {
                via: None,
                host_perms: all_perms(),
                guest_perms: all_perms(),
                make_controller: true,
            },
        );
        wait_session(host, guest);
        if guest.id == small.id {
            b.expect_state("first roster", |s| {
                s.roster.iter().any(|r| r.id == small.id)
            });
        }
    }
    b.expect_state("second roster", |s| {
        s.roster.iter().any(|r| r.id == c.id && r.files_receive)
    });
    let path = write_file(scratch.path(), "via-second.txt", 80, 5);
    let route = b
        .state()
        .roster
        .into_iter()
        .find(|r| r.id == c.id)
        .unwrap()
        .via
        .unwrap();
    assert_eq!(route.controller, large.id);
    let request = |via| Cmd::SendFilesVia {
        peer: c.id,
        paths: vec![path.clone()],
        via,
    };
    let mut stale = route.clone();
    stale.session.push('0');
    assert!(b.call(request(stale)).is_err());
    let mut wrong = route.clone();
    wrong.controller = small.id;
    assert!(b.call(request(wrong)).is_err());
    let Reply::Offer { offer } = b.call_ok(request(route.clone())) else {
        panic!("missing relay offer")
    };
    assert_eq!(
        wait_transfer(&b, offer, "first hop", |_| true).peer,
        large.id
    );
    let incoming = wait_incoming(&c, &[], "only the selected route", |_| true);
    answer(&c, incoming.offer, true);
    wait_done(&b, offer);
    assert_same_file(&path, &recv_dir(&c).join("via-second.txt"));
    b.call_ok(Cmd::Disconnect { peer: large.id });
    b.expect_state("remove disconnected relay", |s| {
        s.roster.iter().all(|r| r.id != c.id)
    });
    assert!(b.call(request(route)).is_err());
    assert!(small.sharing_view().transfers.is_empty());
}

#[test]
fn reviewed_files_require_the_visible_folder_and_session_on_both_routes() {
    use tetituts::engine::api::FileReview;
    let r = Rig::new();
    let direct =
        r.a.state()
            .peers
            .into_iter()
            .find(|p| p.id == r.c.id)
            .unwrap();
    let relay =
        r.b.state()
            .roster
            .into_iter()
            .find(|p| p.id == r.c.id)
            .unwrap();
    let next = r.scratch.path().join("changed");
    fs::create_dir(&next).unwrap();
    update_settings(&r.c, |s| {
        s.receive_dir = next.clone();
        s.auto_accept_files = true;
    });
    r.c.expect_state("receiver ready", |s| {
        s.settings.receive_dir == next && s.settings.auto_accept_files
    });
    r.a.expect_state("direct recipient changed folder", |s| {
        s.peers
            .iter()
            .any(|p| p.id == r.c.id && p.receive_label == "changed")
    });
    r.b.expect_state("controller advertised changed folder", |s| {
        s.roster
            .iter()
            .any(|p| p.id == r.c.id && p.receive_label == "changed")
    });
    for (sender, via, session, label, file) in [
        (
            &r.a,
            None,
            direct.session.unwrap(),
            direct.receive_label,
            "direct.bin",
        ),
        (
            &r.b,
            relay.via.clone(),
            relay.via.unwrap().session,
            relay.receive_label,
            "relay.bin",
        ),
    ] {
        let src = write_file(r.scratch.path(), file, 2048, 21);
        let submit = |session, receive_label| {
            sender.call(Cmd::SendReviewedFiles {
                peer: r.c.id,
                paths: vec![src.clone()],
                via: via.clone(),
                review: FileReview {
                    session,
                    receive_label,
                },
            })
        };
        assert!(submit(session.clone(), label).is_err());
        assert!(submit(format!("{session}0"), "changed".into()).is_err());
        assert!(!next.join(file).exists());
        let Reply::Offer { offer } = submit(session, "changed".into()).unwrap() else {
            panic!("expected an offer after a fresh review");
        };
        wait_done(sender, offer);
        assert_same_file(&src, &next.join(file));
    }
}

#[test]
fn lock_and_sleep_suspend_clipboard_without_changing_user_preferences_or_replaying_copies() {
    use tetituts::ports::SessionEvent;
    let r = Rig::new();
    let a = &r.a;
    a.clipboard.external_set_text("visible before lock");
    wait_clip(&r.b, text("visible before lock"));
    wait_clip(&r.c, text("visible before lock"));
    a.session.emit(SessionEvent::Locked);
    a.expect_state("desktop locked", |s| s.session_blocked);
    let peeks = a.clipboard.peek_count();
    a.clipboard.external_set_text("private while locked");
    r.b.clipboard
        .external_set_text("other computer while locked");
    settle(&r.b);
    assert!(never(QUIET, || a.clipboard.peek_count() != peeks));
    assert_eq!(a.clipboard.content(), text("private while locked"));
    assert_eq!(r.c.clipboard.content(), text("visible before lock"));
    assert!(a.call(Cmd::ClipboardSend { peer: r.c.id }).is_err());
    assert!(a.call(Cmd::ClipboardPause(false)).is_err());
    update_settings(a, |s| s.name = "Renamed while locked".into());
    let state = a.expect_state("temporary pause despite unrelated edit", |s| {
        s.settings.name == "Renamed while locked" && s.clipboard.paused
    });
    assert!(!state.settings.clipboard_paused);
    assert!(!a.store.persisted().settings.unwrap().clipboard_paused);
    a.session.emit(SessionEvent::WillSleep);
    a.session.emit(SessionEvent::DidWake);
    assert!(never(QUIET, || !a.state().clipboard.paused
        || a.clipboard.peek_count() != peeks));
    a.session.emit(SessionEvent::Unlocked);
    a.expect_state("unlocked", |s| !s.session_blocked && !s.clipboard.paused);
    settle(a);
    assert!(never(QUIET, || r.c.clipboard.content()
        != text("visible before lock")));
    a.clipboard.external_set_text("copied after unlock");
    wait_clip(&r.c, text("copied after unlock"));

    a.call_ok(Cmd::ClipboardPause(true));
    a.expect_state("user pause", |s| s.settings.clipboard_paused);
    a.session.emit(SessionEvent::WillSleep);
    a.expect_state("sleep", |s| s.session_blocked);
    a.session.emit(SessionEvent::DidWake);
    a.expect_state("user pause survives wake", |s| {
        !s.session_blocked && s.clipboard.paused
    });
    a.clipboard.external_set_text("still paused");
    assert!(never(QUIET, || r.c.clipboard.content()
        != text("copied after unlock")));
}

#[test]
fn manual_clipboard_send_requires_the_reviewed_session_and_an_active_clipboard() {
    let r = Rig::new();
    let a = &r.a;
    let session = a
        .state()
        .peers
        .iter()
        .find(|p| p.id == r.c.id)
        .unwrap()
        .session
        .as_ref()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let request = |session| Cmd::ClipboardSendOnSession {
        peer: r.c.id,
        session,
    };
    a.call_ok(Cmd::ClipboardPause(true));
    a.clipboard.external_set_text("selected computer only");
    assert!(a.call(request(session)).is_err());
    a.call_ok(Cmd::ClipboardPause(false));
    assert!(a.call(request(session.wrapping_add(1))).is_err());
    assert!(never(QUIET, || !r.c.clipboard.writes().is_empty()));
    a.call_ok(request(session));
    wait_clip(&r.c, text("selected computer only"));
    assert!(r.b.clipboard.writes().is_empty());
}
