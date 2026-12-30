//! Tes inti Bluetooth (L-16 d): dua engine NYATA saling terhubung lewat SATU tautan BLE
//! tiruan (`testkit::ble::FakeBle`: MTU 20..=244, laju terbatas, jitter, putus acak ber-seed),
//! tanpa soket IP untuk pairing/sesi/kanal data. TLS, pairing SAS, protokol kendali, lease, dan
//! transfer memakai kode yang SAMA dengan jalur IP; hanya pipa di bawahnya yang berbeda.
//!
//! Sinkronisasi lewat `wait_*`/`poll_until`; waktu nyata, tetapi deterministik (seed tetap,
//! laju dan jitter tetap). Pengukuran latensi (d) dicetak ke stderr dan
//! dicatat di rincian WS-74-D-engine-ble.md.
#![cfg(feature = "net")]

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tetituts::engine::api::{
    codes, AppState, CandidateSource, Endpoint, EngineCommand as Cmd, EngineEvent, FocusMode,
    FocusTarget, LayoutDoc, Reply, TransferDirection, TransferState, TransferView,
};
use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
use tetituts::lease::{Control, Input};
use tetituts::ports::{Captured, ClipContent};
use tetituts::proto::{Caps, DeviceId, OfferId, Perms, RouteKind};
use tetituts::testkit::net::*;
use tetituts::testkit::{FakeBle, PipeOpts, SinkHandle};

const QUIET: Duration = Duration::from_millis(500);
const MIB: usize = 1024 * 1024;
/// Batas waktu fungsional untuk operasi yang melewati tautan lambat.
const SLOW_WAIT: Duration = Duration::from_secs(30);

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

/// Tautan "layak": MTU 185, 2 MB/s, jitter 2 ms. Seed tetap = jalannya deterministik.
fn good_link() -> PipeOpts {
    PipeOpts {
        mtu: 185,
        rate_bytes_per_sec: Some(2_000_000),
        jitter: Some(Duration::from_millis(2)),
        seed: 74,
        ..PipeOpts::default()
    }
}

// ------------------------------------------------------------------ rig dua engine

/// Pengendali + tujuan, saling BERPASANGAN lewat BLE dan sudah online. Tanpa `TcpRelay`.
struct Duo {
    fake: FakeBle,
    ctrl: TestPeer,
    tgt: TestPeer,
    scratch: TempDir,
}

fn peer(name: &str, fake: &FakeBle) -> TestPeer {
    TestPeer::start(
        PeerOpts::new(name)
            .sharing()
            .ble(fake.transport(name))
            .tuning(|t| {
                // Tautan lambat + MTU kecil: jabat tangan TLS butuh lebih dari 2 detik.
                t.ble_handshake_timeout = Duration::from_secs(20);
            }),
    )
}

fn apply_layout(ctrl: &TestPeer, id: DeviceId) {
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
    ctrl.call_ok(Cmd::ApplyLayout(LayoutDoc {
        devices: vec![
            dev(0, DeviceRef::SelfDevice),
            dev(1920, DeviceRef::Peer(id)),
        ],
        ..LayoutDoc::empty()
    }));
}

#[test]
fn desktop_bluetooth_recovers_on_explicit_search_without_losing_settings_or_tcp() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::LazyLock;
    use tetituts::engine::api::{BleStatus, DesktopBackend, DesktopSession};

    static RADIO: LazyLock<FakeBle> = LazyLock::new(FakeBle::new);
    static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    let mut opts = PeerOpts::new("retry").sharing();
    opts.desktop = Some(DesktopBackend {
        session: DesktopSession::Windows,
        wayland: false,
        ble: true, // A saved preference alone must not look like an attached radio.
    });
    opts.ble_factory = Some(|| match ATTEMPTS.fetch_add(1, Ordering::SeqCst) {
        0 | 1 => Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "private adapter id",
        )),
        _ => Ok(RADIO.transport("retry")),
    });
    let local = TestPeer::start(opts);
    let before = local.state();
    let port = before.me.port;
    assert!(!before.backends.unwrap().desktop.ble);
    assert!(local.call(Cmd::BrowseBle(true)).is_err());
    assert_eq!(ATTEMPTS.load(Ordering::SeqCst), 0);

    let mut settings = before.settings;
    settings.integrations.ble = true;
    local.call_ok(Cmd::UpdateSettings(settings.clone()));
    local.expect_state("saved even while unplugged", |s| {
        s.settings == settings
            && s.backends
                .is_some_and(|b| !b.desktop.ble && b.radio.is_none())
    });
    let rev = local.state().settings_rev;
    let err = local.call(Cmd::BrowseBle(true)).unwrap_err();
    assert!(!err.message.contains("private adapter id"));
    assert_eq!(ATTEMPTS.load(Ordering::SeqCst), 2);
    local.call_ok(Cmd::BrowseBle(true));
    local.expect_state("explicit search reopens the radio", |s| {
        s.backends.is_some_and(|b| {
            b.desktop.ble
                && b.radio.is_some_and(|r| {
                    r.scan == BleStatus::Active && r.advertising == BleStatus::Active
                })
        })
    });
    local.call_ok(Cmd::BrowseBle(true));
    let after = local.state();
    assert_eq!(after.settings_rev, rev);
    assert!(after.me.listening);
    assert_eq!(after.me.port, port);
    assert_eq!(ATTEMPTS.load(Ordering::SeqCst), 3);
}

#[test]
fn desktop_bluetooth_save_can_pair_disconnect_and_resume_without_restarting() {
    use std::sync::LazyLock;
    use tetituts::engine::api::{BleStatus, DesktopBackend, DesktopSession};

    static RADIO: LazyLock<FakeBle> = LazyLock::new(FakeBle::new);
    RADIO.set_pipe_opts(good_link());
    let remote = peer("receiver", &RADIO);
    let mut opts = PeerOpts::new("desktop").sharing();
    opts.desktop = Some(DesktopBackend {
        session: DesktopSession::X11,
        wayland: false,
        ble: false,
    });
    opts.ble_factory = Some(|| Ok(RADIO.transport("desktop")));
    let local = TestPeer::start(opts);
    let toggle = |enabled| {
        let mut settings = local.state().settings;
        settings.integrations.ble = enabled;
        local.call_ok(Cmd::UpdateSettings(settings));
        local.expect_state("radio follows saved choice", |s| {
            s.backends
                .is_some_and(|b| b.desktop.ble == enabled && b.radio.is_some() == enabled)
                && s.settings.integrations.ble == enabled
        });
    };
    assert!(local.call(Cmd::BrowseBle(true)).is_err());
    toggle(true);
    let id = ble_candidate_id(&local, "receiver");
    local.expect_state("independent scan and advertising", |s| {
        s.backends
            .and_then(|b| b.radio)
            .is_some_and(|r| r.scan == BleStatus::Active && r.advertising == BleStatus::Active)
    });
    pair_ble(&remote, &local, &id, all_perms(), all_perms(), false, true);
    wait_session(&local, &remote);
    toggle(false);
    local.expect_state("disabling Bluetooth drops routes but keeps pairing", |s| {
        s.candidates
            .iter()
            .all(|c| c.source != CandidateSource::Ble)
            && s.peers
                .iter()
                .any(|p| p.id == remote.id && !p.online && !p.connecting)
    });
    assert!(local.call(Cmd::BrowseBle(true)).is_err());
    toggle(true);
    assert_eq!(ble_candidate_id(&local, "receiver"), id);
    local.call_ok(Cmd::Connect { peer: remote.id });
    wait_session(&local, &remote);
    assert_eq!(local.state().peers.len(), 1);
}

impl Duo {
    /// Pengendali = pemrakarsa pairing (guest, mendial), tujuan = host (peripheral).
    fn new(link: PipeOpts) -> Duo {
        let fake = FakeBle::new();
        fake.set_pipe_opts(link);
        let tgt = peer("tujuan", &fake);
        let ctrl = peer("pengendali", &fake);
        let id = ble_candidate_id(&ctrl, "tujuan");
        pair_ble(&tgt, &ctrl, &id, all_perms(), all_perms(), false, true);
        wait_session(&ctrl, &tgt);
        apply_layout(&ctrl, tgt.id);
        Duo {
            fake,
            ctrl,
            tgt,
            scratch: TempDir::new("ble-berkas"),
        }
    }

    fn focus_tgt(&self) {
        self.ctrl
            .call_ok(Cmd::Focus(FocusTarget::Peer(self.tgt.id)));
        self.ctrl.expect_state("fokus ke tujuan", |s| {
            s.focus.mode == FocusMode::Remote && s.focus.peer == Some(self.tgt.id)
        });
    }
}

fn key(n: u16) -> Input {
    Input::Down(Control::Key(n))
}

fn key_up(n: u16) -> Input {
    Input::Up(Control::Key(n))
}

fn type_on(ctrl: &TestPeer, input: Input) {
    ctrl.source.emit(Captured::Input {
        input,
        at: Instant::now(),
    });
}

/// Input yang diterima sink, tanpa `MoveTo` penempatan kursor awal router.
fn got(sink: &SinkHandle) -> Vec<Input> {
    sink.inputs()
        .into_iter()
        .filter(|i| !matches!(i, Input::MoveTo { .. }))
        .collect()
}

fn wait_got(sink: &SinkHandle, timeout: Duration, want: Input) -> bool {
    poll_until(timeout, || got(sink).contains(&want))
}

fn is_local(s: &AppState) -> bool {
    s.focus.mode == FocusMode::Local
}

/// Tidak ada tanda lease berakhir (`Notice lease_berakhir`) di antrean event `p`.
fn lease_ended_notices(p: &TestPeer) -> usize {
    p.take_events()
        .iter()
        .filter(|e| matches!(e, EngineEvent::Notice { code, .. } if *code == "lease_berakhir"))
        .count()
}

// ------------------------------------------------------------------ berkas

fn write_file(dir: &Path, name: &str, len: usize, seed: u8) -> PathBuf {
    let path = dir.join(name);
    let mut f = fs::File::create(&path).expect("buat berkas sumber");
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
    path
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

fn recv_dir(p: &TestPeer) -> PathBuf {
    p.dir.path().join("terima")
}

fn update_settings(p: &TestPeer, f: impl FnOnce(&mut tetituts::engine::api::Settings)) {
    let mut s = p.state().settings;
    f(&mut s);
    p.call_ok(Cmd::UpdateSettings(s));
}

fn is_done(t: &TransferView) -> bool {
    matches!(t.state, TransferState::Done { .. })
}

fn send(from: &TestPeer, to: DeviceId, path: &Path) -> OfferId {
    match from.call_ok(Cmd::SendFiles {
        peer: to,
        paths: vec![path.to_path_buf()],
    }) {
        Reply::Offer { offer } => offer,
        other => panic!("SendFiles membalas {other:?}"),
    }
}

fn wait_transfer(
    p: &TestPeer,
    offer: OfferId,
    what: &str,
    pred: impl Fn(&TransferView) -> bool,
) -> TransferView {
    let end = Instant::now() + SLOW_WAIT;
    loop {
        let v = p.sharing_view();
        if let Some(t) = v.transfer(offer).filter(|t| pred(t)) {
            return t.clone();
        }
        assert!(
            Instant::now() < end,
            "{}: {what} tidak tercapai; transfer={:?}",
            p.name,
            v.transfer(offer)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Penerima masih menyimpan tawaran sebelumnya. Ikuti ID berkas yang baru dikirim.
fn send_and_verify(from: &TestPeer, to: &TestPeer, src: &Path) {
    let offer = send(from, to.id, src);
    to.expect_sharing("tawaran tiba di tujuan", |v| {
        v.transfer(offer)
            .is_some_and(|t| t.direction == TransferDirection::Receive)
    });

    // Transfer 5 MiB dengan kredit BLE bisa memakan lebih dari 30 detik di CI.
    // Hanya kemajuan byte yang memperbarui batas diam. Tetap batasi durasi total.
    let deadline = Instant::now() + 3 * SLOW_WAIT;
    let mut received = 0;
    loop {
        let t = wait_transfer(to, offer, "kemajuan berkas", |t| {
            assert!(Instant::now() < deadline, "transfer terlalu lama: {t:?}");
            assert!(
                !matches!(
                    t.state,
                    TransferState::Cancelled
                        | TransferState::Declined
                        | TransferState::Failed { .. }
                ),
                "transfer terhenti: {t:?}"
            );
            is_done(t) || (t.state == TransferState::Running && t.done > received)
        });
        if is_done(&t) {
            break;
        }
        received = t.done;
    }
    wait_transfer(from, offer, "Done di pengirim", is_done);
    assert_same_file(src, &recv_dir(to).join(src.file_name().unwrap()));
}

// ================================================================== a. TLS + pairing SAS di kanal 0

#[test]
fn a_pairing_sas_and_tls_run_on_channel_zero_without_any_ip_address() {
    let fake = FakeBle::new();
    fake.set_pipe_opts(PipeOpts {
        mtu: 20, // GATT minimum: 11 byte muatan per pesan
        rate_bytes_per_sec: Some(1_000_000),
        jitter: Some(Duration::from_millis(1)),
        seed: 7,
        ..PipeOpts::default()
    });
    let tgt = peer("tujuan", &fake);
    let ctrl = peer("pengendali", &fake);

    // Penemuan: kandidat bersumber ble, tanpa alamat IP, dengan ble_id.
    let id = ble_candidate_id(&ctrl, "tujuan");
    let cand = ctrl
        .state()
        .candidates
        .into_iter()
        .find(|c| c.source == CandidateSource::Ble)
        .expect("kandidat BLE");
    assert!(cand.addresses.is_empty(), "kandidat BLE tanpa alamat IP");
    assert_eq!(cand.ble_id.as_deref(), Some(id.as_str()));
    assert!(!cand.paired_hint);

    let at = pair_ble(&tgt, &ctrl, &id, all_perms(), all_perms(), false, true);
    assert_eq!(at.host_code, at.guest_code);

    // Trust tersimpan di kedua sisi; alamat pengendali ke tujuan = ble://<id> (bukan IP).
    let tp = tgt.store.peers();
    assert_eq!((tp.len(), tp[0].id, tp[0].pending), (1, ctrl.id, false));
    let cp = ctrl.store.peers();
    assert_eq!((cp.len(), cp[0].id), (1, tgt.id));
    assert_eq!(
        cp[0].addresses,
        [format!("last:ble://{id}")],
        "alamat tersimpan"
    );

    // Sesi kendali (TLS kedua, ALPN control) di kanal 0 yang sama; rute = ble, kelas lambat.
    wait_session(&ctrl, &tgt);
    let view = ctrl.peer_view(tgt.id).expect("peer ada");
    let route = view.route.expect("rute aktif");
    assert_eq!(route.kind, RouteKind::Ble);
    assert_eq!(route.class, tetituts::proto::RouteClass::Slow);
    let inbound = tgt
        .peer_view(ctrl.id)
        .expect("peer ada")
        .route
        .expect("rute masuk");
    assert_eq!(
        (inbound.kind, inbound.class),
        (RouteKind::Ble, tetituts::proto::RouteClass::Slow)
    );
    // Sesi masuk tidak menyimpan alamat apa pun (tidak ada IP palsu di RouteBook).
    assert!(
        tgt.store.peers().iter().all(|p| p.addresses.is_empty()),
        "sisi peripheral tidak punya alamat tersimpan: {:?}",
        tgt.store.peers()
    );
}

#[test]
fn a_returning_bluetooth_peer_wakes_a_long_retry_without_reopening_the_picker() {
    let radio = FakeBle::new();
    let remote = peer("receiver", &radio);
    let local = TestPeer::start(
        PeerOpts::new("central")
            .ble(radio.transport("central"))
            .tuning(|t| {
                t.bluetooth_control_only = true;
                t.backoff.min = Duration::from_secs(60);
                t.backoff.max = t.backoff.min;
            }),
    );
    let id = ble_candidate_id(&local, "receiver");
    pair_ble(&remote, &local, &id, all_perms(), all_perms(), false, true);
    wait_session(&local, &remote);
    local.call_ok(Cmd::BrowseBle(false));
    let before = local.store.peers();
    remote.call_ok(Cmd::SetListening(false));
    radio.cut_all();
    local.expect_state("offline during the outage", |s| {
        s.peers.iter().any(|p| p.id == remote.id && !p.online)
    });
    // Normal backoff is longer than the entire test. Only an advertisement
    // received by background discovery can make this attempt happen early.
    remote.call_ok(Cmd::SetListening(true));
    wait_session(&local, &remote);
    assert_eq!(local.store.peers(), before);
    assert!(local.state().candidates.is_empty());
    assert_eq!(
        local.peer_view(remote.id).unwrap().route.unwrap().kind,
        RouteKind::Ble
    );
}

#[test]
fn bluetooth_recovery_after_restart_authenticates_a_rotated_id_and_keeps_access() {
    use tetituts::identity::Identity;
    let radio = FakeBle::new();
    let a = Identity::generate().unwrap();
    let b = Identity::generate().unwrap();
    let start = |name: &str, identity: &Identity| {
        PeerOpts::new(name)
            .identity(clone_identity(identity))
            .ble(radio.transport(name))
            .tuning(|t| {
                t.backoff.min = Duration::from_secs(60);
                t.backoff.max = t.backoff.min;
            })
    };
    let client = TestPeer::start(start("client", &a));
    let server = TestPeer::start(start("previous name", &b));
    let old = ble_candidate_id(&client, "previous name");
    pair_ble(
        &server,
        &client,
        &old,
        Perms::default(),
        all_perms(),
        false,
        true,
    );
    wait_session(&client, &server);
    let client_profile = client.store.persisted();
    let server_profile = server.store.persisted();
    client.shutdown();
    server.shutdown();

    // New radios have new IDs. A same-named computer isn't the paired one.
    let unrelated = peer("previous name", &radio);
    let server = TestPeer::start(start("renamed", &b).persisted(server_profile));
    let client = TestPeer::start(start("client", &a).persisted(client_profile.clone()));
    let state = client
        .wait_state(
            |s| s.peers.iter().any(|p| p.id == server.id && p.online),
            SLOW_WAIT,
        )
        .expect("the saved identity should reconnect despite a stale radio ID");
    server.wait_online(&client);
    assert!(state.candidates.is_empty());
    assert_eq!(state.peers.len(), 1);
    assert_eq!(state.peers[0].route.unwrap().kind, RouteKind::Ble);
    let saved = client.store.peers();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id, server.id);
    assert_eq!(saved[0].perms, client_profile.peers[0].perms);
    assert_eq!(saved[0].addresses.len(), 1);
    assert!(saved[0].addresses[0].starts_with("last:ble://"));
    assert_ne!(saved[0].addresses, [format!("last:ble://{old}")]);
    assert!(unrelated.state().peers.is_empty());
}

// ================================================================== b. lease dan input urut

#[test]
fn automatic_routes_keep_bluetooth_warm_and_return_to_a_recovered_ip_link() {
    let radio = FakeBle::new();
    let host = peer("host", &radio);
    let guest = peer("guest", &radio);
    let lan = TcpRelay::in_front_of(&host);
    pair_with(
        &host,
        &guest,
        PairOpts {
            via: Some(lan.endpoint()),
            host_perms: all_perms(),
            guest_perms: all_perms(),
            make_controller: true,
        },
    );
    wait_session(&guest, &host);
    let started = Instant::now();
    let route = |p: &TestPeer, other: &TestPeer| {
        p.peer_view(other.id).and_then(|v| v.route).map(|r| r.kind)
    };
    let both = |kind| route(&guest, &host) == Some(kind) && route(&host, &guest) == Some(kind);
    let warm = || {
        guest
            .peer_view(host.id)
            .is_some_and(|v| v.standby_routes == [RouteKind::Ble])
            && host
                .peer_view(guest.id)
                .is_some_and(|v| v.standby_routes == [RouteKind::Ble])
    };
    assert!(both(RouteKind::Loopback));
    let first_session = guest.peer_view(host.id).unwrap().session;
    // No BLE pairing or explicit BrowseBle on either side. There must be
    // two real connections alive before the first one fails.
    assert!(
        poll_until(SLOW_WAIT, || warm()
            && radio.open_connections() == 1
            && started.elapsed() > Duration::from_secs(9)),
        "no warm backup, pipes={}, attempts={}",
        radio.open_connections(),
        radio.connections_made()
    );
    assert_eq!(lan.open_connections(), 1);
    assert_eq!(guest.peer_view(host.id).unwrap().session, first_session);
    let before = radio.connections_made();
    lan.refuse(true);
    lan.cut();
    assert!(
        poll_until(Duration::from_secs(3), || both(RouteKind::Ble)),
        "failover: guest={:?}, host={:?}",
        route(&guest, &host),
        route(&host, &guest)
    );
    assert_eq!(
        radio.connections_made(),
        before,
        "failover redialed the radio"
    );
    assert!(guest
        .peer_view(host.id)
        .unwrap()
        .caps
        .contains(Caps::BLE_CREDIT_PACING));
    let scratch = TempDir::new("automatic-routes");
    update_settings(&host, |s| s.auto_accept_files = true);
    let src = write_file(scratch.path(), "backup.txt", 4096, 42);
    send_and_verify(&guest, &host, &src);
    lan.refuse(false);
    assert!(
        poll_until(SLOW_WAIT, || both(RouteKind::Loopback)),
        "upgrade: guest={:?}, host={:?}",
        route(&guest, &host),
        route(&host, &guest)
    );
    assert_ne!(guest.peer_view(host.id).unwrap().session, first_session);
    let src = write_file(scratch.path(), "restored.txt", 4096, 43);
    send_and_verify(&guest, &host, &src);
    assert!(poll_until(SLOW_WAIT, warm));
    // Stop the remote's independent reconnects so this count includes
    // only the local Disconnect, not fresh incoming attempts it refuses.
    host.call_ok(Cmd::SetPeerOptions {
        peer: guest.id,
        auto_connect: false,
        swap_ctrl_cmd: false,
    });
    guest.call_ok(Cmd::Disconnect { peer: host.id });
    assert!(
        poll_until(WAIT, || radio.open_connections() == 0
            && lan.open_connections() == 0),
        "open BLE={}, TCP={}",
        radio.open_connections(),
        lan.open_connections()
    );
    assert!(never(QUIET, || route(&guest, &host).is_some()));
    assert!(guest.state().candidates.is_empty());
}

#[test]
fn a_refused_backup_link_is_not_redialed_at_a_constant_rate() {
    let radio = FakeBle::new();
    let host = peer("host", &radio);
    let guest = peer("guest", &radio);
    let lan = TcpRelay::in_front_of(&host);
    pair_with(
        &host,
        &guest,
        PairOpts {
            via: Some(lan.endpoint()),
            host_perms: all_perms(),
            guest_perms: all_perms(),
            make_controller: true,
        },
    );
    wait_session(&guest, &host);
    host.call_ok(Cmd::SetPeerOptions {
        peer: guest.id,
        auto_connect: false,
        swap_ctrl_cmd: false,
    });
    // A spare that was already up closes now. Count the attempts after that.
    assert!(poll_until(WAIT, || radio.open_connections() == 0));
    let next_attempt = || {
        let before = radio.connections_made();
        assert!(
            poll_until(SLOW_WAIT, || radio.connections_made() > before),
            "the guest stopped trying"
        );
        Instant::now()
    };
    next_attempt();
    let second = next_attempt();
    let third = next_attempt();
    // Two refusals in a row wait at least 6 s. The host accepts each handshake
    // before it closes the link, which used to restart the wait at 3 s.
    assert!(
        third - second > Duration::from_millis(5500),
        "redialed after {:?}",
        third - second
    );
    assert!(guest.peer_view(host.id).unwrap().route.is_some());
}

#[test]
fn attaching_a_radio_does_not_advertise_ble_pacing_on_tcp() {
    let fake = FakeBle::new();
    let host = peer("host", &fake);
    let guest = peer("guest", &fake);
    pair(&host, &guest, all_perms(), true);
    wait_session(&guest, &host);
    for (local, remote) in [(&host, &guest), (&guest, &host)] {
        let view = local.peer_view(remote.id).unwrap();
        assert_ne!(view.route.unwrap().kind, RouteKind::Ble);
        assert!(!view.caps.contains(Caps::BLE_CREDIT_PACING));
    }
}

#[test]
fn b_lease_and_input_arrive_in_order_over_ble() {
    // MTU minimum GATT (20): tiap pesan membawa 11 byte muatan.
    let d = Duo::new(PipeOpts {
        mtu: 20,
        ..good_link()
    });
    d.focus_tgt();
    let keys: Vec<u16> = (4..44).collect();
    for &k in &keys {
        type_on(&d.ctrl, key(k));
        type_on(&d.ctrl, key_up(k));
    }
    let want: Vec<Input> = keys.iter().flat_map(|&k| [key(k), key_up(k)]).collect();
    assert!(
        poll_until(SLOW_WAIT, || got(&d.tgt.sink).len() >= want.len()),
        "input tidak lengkap: {:?}",
        got(&d.tgt.sink).len()
    );
    assert_eq!(got(&d.tgt.sink), want, "input harus tiba urut");
    d.tgt.expect_state("dikendalikan", |s| {
        s.controlled_by.is_some_and(|c| c.peer == d.ctrl.id)
    });
}

// ================================================================== c. berkas lewat kanal data logis

#[test]
fn c_files_up_to_the_slow_limit_flow_over_logical_data_channel_with_matching_hash() {
    let d = Duo::new(PipeOpts {
        mtu: 244,
        rate_bytes_per_sec: Some(4_000_000),
        jitter: Some(Duration::from_millis(1)),
        seed: 31,
        ..PipeOpts::default()
    });
    update_settings(&d.tgt, |s| s.auto_accept_files = true);
    // Kecil, lalu 1 MiB; keduanya lewat kanal data (bukan kanal 0).
    let send_forward = |name, len, seed| {
        let src = write_file(d.scratch.path(), name, len, seed);
        send_and_verify(&d.ctrl, &d.tgt, &src);
    };
    send_forward("kecil.bin", 100_000, 1);
    send_forward("satu-mib.bin", MIB, 2);
    // Tepat di batas kelas lambat (5 MiB, `max_file_bytes_slow`, batas inklusif): diterima utuh.
    send_forward("tepat-batas.bin", 5 * MIB, 5);
    // Arah sebaliknya (tujuan -> pengendali): pengendali tetap yang membuka kanal data logis.
    update_settings(&d.ctrl, |s| s.auto_accept_files = true);
    let back = write_file(d.scratch.path(), "balik.bin", 300_000, 4);
    send_and_verify(&d.tgt, &d.ctrl, &back);
    // Berkas di atas batas kelas lambat (5 MiB, WS-31): ditolak dengan catatan "pindah ke IP".
    let big = write_file(d.scratch.path(), "besar.bin", 5 * MIB + 1, 3);
    d.ctrl.take_events();
    let _ = d.ctrl.call(Cmd::SendFiles {
        peer: d.tgt.id,
        paths: vec![big],
    });
    let (code, message) = d.ctrl.expect_event("catatan ukuran", |e| match e {
        EngineEvent::Notice { code, message } => Some((*code, message.clone())),
        _ => None,
    });
    assert_eq!(code, "file_too_large", "{message}");
    assert!(message.contains("too large for this route"), "{message}");
    assert!(message.contains("Bluetooth"), "{message}");
    assert!(message.contains("5 MiB per file"), "{message}");
    assert!(
        message.contains("IP route"),
        "expected advice to use an IP route: {message}"
    );
    // Tidak ada tawaran/transfer baru yang terbit untuk berkas besar itu.
    assert!(
        never(QUIET, || d
            .tgt
            .sharing_view()
            .transfers
            .iter()
            .any(|t| t.total > 5 * MIB as u64)),
        "tawaran berkas besar tidak boleh sampai ke tujuan"
    );
}

/// review-WS-74-ulang-1 N-1: dua pipa BLE diam (lawan tak terautentikasi) memegang semua slot
/// jabat tangan BLE tujuan; kanal data sesi tepercaya yang sudah berjalan tetap terbuka, jauh
/// sebelum tenggat jabat tangan pipa diam (20 s) membebaskan slot.
#[test]
fn c2_silent_ble_pipes_do_not_block_data_channels_of_a_trusted_session() {
    let d = Duo::new(good_link());
    update_settings(&d.tgt, |s| s.auto_accept_files = true);
    let id = ble_candidate_id(&d.ctrl, "tujuan");
    let attacker = d.fake.transport("penyerang");
    let silent: Vec<_> = (0..2)
        .map(|_| attacker.connect(&id).expect("pipa BLE diam"))
        .collect();
    std::thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    let src = write_file(d.scratch.path(), "saat-slot-penuh.bin", 50_000, 7);
    send_and_verify(&d.ctrl, &d.tgt, &src);
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "kanal data menunggu slot jabat tangan BLE: {:?}",
        start.elapsed()
    );
    drop(silent);
}

// ================================================================== d/e/f. input, lease, keepalive saat transfer

/// Persentil sederhana (nearest-rank) dari sampel yang sudah terurut.
fn pct(sorted: &[Duration], p: usize) -> Duration {
    sorted[((sorted.len() * p).div_ceil(100))
        .saturating_sub(1)
        .min(sorted.len() - 1)]
}

/// Transfer yang sedang berjalan (belum final) di sisi pengirim.
fn transfer_running(p: &TestPeer, offer: OfferId) -> bool {
    // Belum tampil di tampilan = baru terbit = masih berjalan.
    p.sharing_view()
        .transfer(offer)
        .is_none_or(|t| !is_done(t) && !matches!(t.state, TransferState::Failed { .. }))
}

/// Batas atas p95 waktu pengantaran input saat transfer berjalan. Alasan: lease kelas lambat
/// berumur 1500 ms (heartbeat 400 ms); input yang tertunda > setengah masa lease berisiko
/// kedaluwarsa. Batas ini = `LEASE_SLOW_DEFAULT.0 / 2` (750 ms, sama dengan GF-BLE.9 p95 RTT).
const INPUT_P95_BOUND: Duration = Duration::from_millis(750);

#[test]
fn slow_radio_with_a_deep_queue_keeps_control_and_accepts_a_file_during_text() {
    let d = Duo::new(PipeOpts {
        mtu: 512,
        rate_bytes_per_sec: Some(20 * 1024),
        jitter: Some(Duration::from_millis(4)),
        seed: 74,
        depth: 64,
        ..PipeOpts::default()
    });
    update_settings(&d.tgt, |s| s.auto_accept_files = true);
    d.focus_tgt();
    let session = |a: &TestPeer, b: &TestPeer| {
        let v = a.peer_view(b.id).unwrap();
        assert!(v.online && v.caps.contains(Caps::BLE_CREDIT_PACING));
        assert_eq!(v.route.unwrap().kind, RouteKind::Ble);
        v.session.unwrap()
    };
    let before = (session(&d.ctrl, &d.tgt), session(&d.tgt, &d.ctrl));
    let text = "qaBt".repeat(24 * 1024);
    let src = write_file(d.scratch.path(), "mixed.bin", 64 * 1024, 9);
    d.ctrl.clipboard.external_set_text(&text);
    let offer = send(&d.ctrl, d.tgt.id, &src);
    wait_transfer(&d.ctrl, offer, "file running", |t| {
        matches!(t.state, TransferState::Running)
    });
    let expected = ClipContent::Text(text);
    assert_ne!(d.tgt.clipboard.content(), expected);

    let events: Vec<_> = (0..200)
        .flat_map(|i| [key(4 + i % 26), key_up(4 + i % 26)])
        .collect();
    for &event in &events {
        type_on(&d.ctrl, event);
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(poll_until(SLOW_WAIT, || got(&d.tgt.sink).len() >= events.len()));
    wait_transfer(&d.ctrl, offer, "file done", is_done);
    assert_same_file(&src, &recv_dir(&d.tgt).join("mixed.bin"));
    assert!(poll_until(SLOW_WAIT, || d.tgt.clipboard.content() == expected));
    assert_eq!(got(&d.tgt.sink), events);
    assert_eq!(before, (session(&d.ctrl, &d.tgt), session(&d.tgt, &d.ctrl)));
    assert_eq!(d.ctrl.state().focus.mode, FocusMode::Remote);
    assert!(d.tgt.state().controlled_by.is_some());
    assert_eq!(
        lease_ended_notices(&d.ctrl) + lease_ended_notices(&d.tgt),
        0
    );
}

#[test]
fn d_e_f_input_latency_lease_and_keepalive_hold_while_a_file_and_one_mib_of_text_stream() {
    // 1 MB/s, MTU 185, jitter 3 ms: transfer 2 MiB + teks 1 MiB memakan > 3 detik.
    let d = Duo::new(PipeOpts {
        mtu: 185,
        rate_bytes_per_sec: Some(1_000_000),
        jitter: Some(Duration::from_millis(3)),
        seed: 99,
        ..PipeOpts::default()
    });
    update_settings(&d.tgt, |s| s.auto_accept_files = true);
    d.focus_tgt();
    d.ctrl.take_events();
    d.tgt.take_events();

    // ClipData 1 MiB (teks) dari pengendali; salinan baru dikirim saat tujuan difokuskan / berubah.
    let text = "ble-".repeat(MIB / 4);
    assert_eq!(text.len(), MIB);
    d.ctrl.clipboard.external_set_text(&text);

    let src = write_file(d.scratch.path(), "arus.bin", 2 * MIB, 9);
    let offer = send(&d.ctrl, d.tgt.id, &src);

    // Selama transfer berjalan: ketik tiap ~40 ms dan ukur waktu sampai tiba di sink tujuan.
    let mut samples: Vec<Duration> = Vec::new();
    let mut n: u16 = 10;
    let started = Instant::now();
    let mut overlap = 0;
    while transfer_running(&d.ctrl, offer) && started.elapsed() < SLOW_WAIT {
        let t0 = Instant::now();
        type_on(&d.ctrl, key(n));
        assert!(
            wait_got(&d.tgt.sink, Duration::from_secs(5), key(n)),
            "input {n} tidak tiba saat transfer; sampel={samples:?}"
        );
        samples.push(t0.elapsed());
        type_on(&d.ctrl, key_up(n));
        assert!(wait_got(&d.tgt.sink, Duration::from_secs(5), key_up(n)));
        if d.ctrl
            .sharing_view()
            .transfer(offer)
            .is_some_and(|t| t.done > 0)
        {
            overlap += 1;
        }
        n += 1;
        std::thread::sleep(Duration::from_millis(40));
    }
    let transfer_took = started.elapsed();
    // Transfer selesai dengan hash cocok.
    let incoming = wait_transfer(&d.tgt, offer, "Done di tujuan", is_done);
    assert_eq!(incoming.direction, TransferDirection::Receive);
    wait_transfer(&d.ctrl, offer, "Done di pengendali", is_done);
    assert_same_file(&src, &recv_dir(&d.tgt).join("arus.bin"));
    // ClipData 1 MiB utuh di tujuan.
    assert!(
        poll_until(SLOW_WAIT, || d.tgt.clipboard.content()
            == ClipContent::Text(text.clone())),
        "teks 1 MiB tidak utuh di tujuan"
    );

    assert!(
        samples.len() >= 8 && overlap >= 4,
        "terlalu sedikit sampel yang tumpang tindih dengan transfer: {} sampel, {overlap} tumpang tindih, transfer {transfer_took:?}",
        samples.len()
    );
    samples.sort();
    let (p50, p95, max) = (
        pct(&samples, 50),
        pct(&samples, 95),
        *samples.last().unwrap(),
    );
    eprintln!(
        "[ble-d] input saat transfer 2 MiB + teks 1 MiB @1 MB/s MTU 185: n={} p50={p50:?} p95={p95:?} max={max:?} (transfer {transfer_took:?}; batas p95 {INPUT_P95_BOUND:?})",
        samples.len()
    );
    assert!(
        p95 <= INPUT_P95_BOUND,
        "p95 {p95:?} melebihi {INPUT_P95_BOUND:?}"
    );

    // e: tidak ada lease berakhir selama transfer + ClipData; fokus tetap Remote; tujuan tetap dikendalikan.
    assert_eq!(
        lease_ended_notices(&d.ctrl),
        0,
        "lease berakhir di pengendali"
    );
    assert_eq!(lease_ended_notices(&d.tgt), 0, "lease berakhir di tujuan");
    let ctrl_state = d.ctrl.state();
    assert!(
        !is_local(&ctrl_state),
        "fokus kembali lokal selama transfer"
    );
    assert!(
        d.tgt.state().controlled_by.is_some(),
        "tujuan berhenti dikendalikan"
    );
    // f: keepalive tidak kelaparan: sesi tidak pernah putus (tidak ada peer offline di pengendali).
    assert!(ctrl_state
        .peers
        .iter()
        .any(|p| p.id == d.tgt.id && p.online));
    type_on(&d.ctrl, key(200));
    assert!(
        wait_got(&d.tgt.sink, SLOW_WAIT, key(200)),
        "input masih mengalir setelah transfer"
    );
}

// ================================================================== g. pelepasan tuts saat putus

#[test]
fn g_cutting_the_link_releases_held_keys_and_returns_the_source_to_local() {
    let d = Duo::new(good_link());
    d.focus_tgt();
    type_on(&d.ctrl, key(4));
    assert!(
        wait_got(&d.tgt.sink, SLOW_WAIT, key(4)),
        "tuts tidak sampai"
    );
    let cut_at = Instant::now();
    d.fake.cut_all();
    // Rute lambat: tenggat terukur + 400 ms <= 2 detik (GF-BLE.9).
    assert!(
        wait_got(&d.tgt.sink, Duration::from_secs(2), key_up(4)),
        "tuts tertahan tidak dilepas tujuan: {:?}",
        got(&d.tgt.sink)
    );
    let released = cut_at.elapsed();
    d.ctrl
        .wait_state(is_local, Duration::from_secs(2))
        .expect("pengendali tidak kembali lokal");
    let local = cut_at.elapsed();
    eprintln!("[ble-g] putus -> tuts dilepas {released:?}, sumber lokal {local:?}");
    assert!(released <= Duration::from_secs(2));
    assert!(local <= Duration::from_secs(2));
    d.tgt
        .expect_state("tidak dikendalikan", |s| s.controlled_by.is_none());
    // Sesi pulih sendiri (pengendali mendial ulang lewat ble://<id>).
    wait_session(&d.ctrl, &d.tgt);
}

#[test]
fn g2_silent_stall_releases_held_keys_within_slow_class_bound() {
    // Putus DIAM (keluar jangkauan sebelum supervision timeout): tanpa galat transport, jadi
    // yang bekerja adalah lease/keepalive kelas lambat, bukan deteksi putus pipa.
    let d = Duo::new(good_link());
    d.focus_tgt();
    type_on(&d.ctrl, key(4));
    assert!(
        wait_got(&d.tgt.sink, SLOW_WAIT, key(4)),
        "tuts tidak sampai"
    );
    let stall_at = Instant::now();
    d.fake.stall_all();
    assert!(
        wait_got(&d.tgt.sink, Duration::from_secs(2), key_up(4)),
        "tuts tertahan tidak dilepas tujuan saat pipa diam: {:?}",
        got(&d.tgt.sink)
    );
    let released = stall_at.elapsed();
    eprintln!("[ble-g2] pipa diam -> tuts dilepas {released:?}");
    assert!(released <= Duration::from_secs(2));
}

// ================================================================== putus acak ber-seed

#[test]
fn i_random_seeded_cuts_release_keys_and_the_session_redials_each_time() {
    let d = Duo::new(good_link());
    // Pipa BERIKUTNYA putus sendiri setelah 80..=160 pesan (dipilih dari seed); paksa sambung ulang.
    d.fake.set_pipe_opts(PipeOpts {
        drop_after: Some((80, 160)),
        seed: 5,
        ..good_link()
    });
    d.fake.cut_all();
    let mut drops = 0;
    let mut n: u16 = 20;
    while drops < 3 {
        wait_session(&d.ctrl, &d.tgt);
        // Sesi baru butuh waktu untuk terbuka penuh: ulangi pilihan fokus sampai lease diberikan.
        let focus_end = Instant::now() + SLOW_WAIT;
        while is_local(&d.ctrl.state()) {
            assert!(
                Instant::now() < focus_end,
                "fokus ke tujuan tidak berhasil setelah sambung ulang"
            );
            let _ = d.ctrl.call(Cmd::Focus(FocusTarget::Peer(d.tgt.id)));
            let _ = d.ctrl.wait_state(
                |s| s.focus.mode == FocusMode::Remote,
                Duration::from_secs(1),
            );
        }
        // Bangkitkan lalu lintas sampai tautan putus: tuts tertahan harus dilepas tujuan dalam 2 detik.
        let held = n;
        type_on(&d.ctrl, key(held));
        n += 1;
        let end = Instant::now() + Duration::from_secs(40);
        while Instant::now() < end && !is_local(&d.ctrl.state()) {
            type_on(&d.ctrl, key(n));
            type_on(&d.ctrl, key_up(n));
            n += 1;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            is_local(&d.ctrl.state()),
            "tautan tidak putus dalam 40 detik"
        );
        assert!(
            wait_got(&d.tgt.sink, Duration::from_secs(2), key_up(held)),
            "tuts {held} tidak dilepas setelah putus acak"
        );
        // Pengguna melepas tuts fisik di pengendali (router menolak fokus selama ada tuts tertahan).
        type_on(&d.ctrl, key_up(held));
        drops += 1;
    }
    wait_session(&d.ctrl, &d.tgt);
}

// ================================================================== h. pengendali sebagai peripheral

#[test]
fn h_controller_advertising_as_peripheral_target_dials_in() {
    let fake = FakeBle::new();
    fake.set_pipe_opts(good_link());
    let ctrl = peer("pengendali", &fake);
    let tgt = peer("tujuan", &fake);
    // Pengendali mengiklankan; TUJUAN yang menyambung dan memrakarsai pairing.
    let ctrl_id = ble_candidate_id(&tgt, "pengendali");
    // Pengendali menjelajah supaya dapat membalas-dial tujuan setelah pairing.
    let _ = ble_candidate_id(&ctrl, "tujuan");
    pair_ble(
        &ctrl,
        &tgt,
        &ctrl_id,
        Perms::default(),
        all_perms(),
        true,
        false,
    );
    wait_session(&ctrl, &tgt);
    apply_layout(&ctrl, tgt.id);
    ctrl.call_ok(Cmd::Focus(FocusTarget::Peer(tgt.id)));
    ctrl.expect_state("fokus ke tujuan", |s| {
        s.focus.mode == FocusMode::Remote && s.focus.peer == Some(tgt.id)
    });
    type_on(&ctrl, key(5));
    assert!(wait_got(&tgt.sink, SLOW_WAIT, key(5)));
    // Tujuan menyimpan alamat BLE pengendali (ia yang menyambung); pengendali melacak yang ditemukan.
    assert_eq!(
        tgt.store.peers()[0].addresses,
        [format!("last:ble://{ctrl_id}")]
    );
}

// ================================================================== tanpa BLE

#[test]
fn without_ble_adapter_browse_and_pair_with_ble_stay_unavailable() {
    let p = TestPeer::new("tanpa-ble");
    let err = p
        .call(Cmd::BrowseBle(true))
        .expect_err("harus belum_tersedia");
    assert_eq!(err.code, codes::NOT_AVAILABLE);
    let err = p
        .call(Cmd::PairWith {
            endpoint: Endpoint::Ble("x".into()),
        })
        .expect_err("harus belum_tersedia");
    assert_eq!(err.code, codes::NOT_AVAILABLE);
    assert!(p.state().candidates.is_empty());
}
