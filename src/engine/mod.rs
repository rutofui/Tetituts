//! Aktor engine mengoordinasikan koneksi, pemasangan, kendali, dan
//! penemuan perangkat. Antarmuka perintah dan event ada di [`api`].
//!
//! # Model thread dan aliran event
//!
//! ```text
//!  EngineHandle::call ──► [pump panggilan] ─┐
//!  pump sesi (per sesi) ── SessionUp ───────┤
//!  Net: pendengar/pekerja ─ NetEvent ───────┤                         ┌─► EngineEvent (Receiver)
//!  thread pengendali/tujuan ─ CtlEvent ─────┼─► Ev ─► AKTOR (1 thread)┤
//!  watcher OS (kunci/tidur/monitor) ─ OsEvent┤        recv_timeout     └─► SharingHooks (thread aktor)
//!  clock.advance / JobTx / hook ─ Wake ─────┘        ke tenggat       ──► ControlHandle / Net / PairingFlow
//! ```
//!
//! Satu kanal berbatas (`EV_CAPACITY`) `Ev` memasukkan semuanya ke SATU aktor.
//! Aktor memiliki seluruh state non-jalur-panas ([`Core`]) dan kait
//! (`Engine.hooks`). Jalur panas input TIDAK lewat aktor: frame lease/`Input`
//! dari pump sesi langsung ke thread pengendali/tujuan (`control.rs`).
//!
//! # Aturan aktor
//! * Tidak ada jaringan yang memblokir di thread aktor; dial, jabat tangan,
//!   pembukaan data, hashing, `InputSource::start`, `Mux` I/O ada di thread lain.
//!   Aktor menyimpan JSON kecil lewat `Store::save_*` secara sinkron dan atomik.
//! * Tiap iterasi: ambil satu `Ev` (atau habis tenggat), proses, kuras antrean
//!   job (`jobs_rx`) -> `SharingHooks::on_job`, panggil `tick` bila perlu,
//!   terbitkan snapshot bila kotor dan sudah >= 100 ms sejak terakhir (<= 10 Hz).
//! * Tenggat aktor = min(`PairingFlow::next_deadline`, kedaluwarsa `pending`,
//!   backoff dial berikut, `SharingHooks::tick` (<= 250 ms selagi ada sesi hidup),
//!   snapshot, polling izin OS tiap 2 detik). Waktu dari `EngineClock` (tes memajukan
//!   waktu lewat `ManualClock`; kait `on_advance` mengirim `Ev::Wake`).
//! * `SharingHooks` dipanggil lewat `HookCtx::new(&mut HostView)`; pemisahan
//!   `Engine { core, hooks }` agar peminjaman `&mut core` dan `&mut hooks` tidak bentrok.
//!
//! # Kepemilikan state
//! Aktor: `Core` (peer, trust, pengaturan, layout, pairing, Net, kendali, clipboard,
//! monitor, izin OS, power guard, snapshot). `control.rs`: `Router`, `CaptureControl`,
//! `ControllerLease`, `TargetLease`, `InputSink`. `session.rs`: `SessionCore` per sesi.
//! `net.rs`: soket, `RouteBook`, penemuan, link pairing.
//!
//! Entri `peers.json` yang rusak dibuang satu per satu dengan `Notice` (K30-21).
#![allow(dead_code)] // bidang payload yang hanya dibaca lewat Debug

pub mod api;
pub mod control;
pub mod net;
pub mod sharing;

use crate::broadcast::Mode;
use crate::identity::Identity;
use crate::layout_doc::{route_views, LayoutDoc, LayoutSyncMeta};
use crate::layout_sync;
use crate::link::{Mux, MuxConfig, MuxHandle};
use crate::ports::{
    Adapters, ClipCaps, ClipboardBackend, MonitorProvider, OsPermissions, PermState, PermStatus,
    PowerHint, SessionEvent, SessionWatch, SinkCaps, SourceCaps, StopReason,
};
use crate::proto::{
    ByeReason, Caps, DenyReason, DeviceId, EndReason, FocusView, LeasePurpose, LeaseTiming,
    Message, MonitorInfo, OfferId, Os, RosterEntry, RouteClass, RouteKind, MAX_LABEL_BYTES,
    MAX_MONITORS, MAX_MONITOR_ID_BYTES, MAX_NAME_BYTES, MAX_ROSTER,
};
use crate::routes::{is_tailscale_addr, RouteTarget, MAX_MANUAL_TARGETS, REMEMBERED_PREFIX};
use crate::session::{
    duplicate_verdict, spawn_pump, CloseWhy, ConnInfo, DuplicateVerdict, HelloInfo, LeaseItem,
    PumpParams, SessionHost, SessionUp, Upward,
};
use crate::transport::{Connection, PairAcceptGate};
use crate::trust::{TrustStore, TrustedPeer};
use api::{
    AppState, Call, ControlledBy, DetectedMonitors, DeviceRef, EngineCommand as Cmd, EngineError,
    FocusMode, FocusState, HookCtx, HookHost, JobTx, LayoutView, MeView, PairingView, PeerOptions,
    PeerView, Reply, RosterView, Settings, SharingHooks,
};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use api::{EngineCommand, EngineConfig, EngineEvent, EngineHandle, Store};
pub use net::{BackoffCfg, BindMode, NetTuning};

use control::{
    grant_policy, Control, ControlInit, CtlCmd, CtlEvent, GrantCtx, LeaseOutcome, LinkFault,
    SourceState, TargetEvent, TgtCmd,
};
use net::{
    Backoff, DialError, Net, NetEvent, NetInit, PairNetEvent, PairedPeer, PairingFlow, PairingOut,
};

// ------------------------------------------------------------------ kode Notice

/// Kode `EngineEvent::Notice.code` yang diterbitkan engine (`&'static str`, K-4).
pub(crate) mod notice {
    /// `peers.json` berisi entri rusak; entri itu dibuang.
    pub const PEERS_CORRUPT: &str = "peers_rusak";
    /// Pendengar gagal diikat.
    pub const LISTEN_FAILED: &str = "listen_gagal";
    /// Pairing tidak tuntas: lawan menolak sertifikat (`unknown_ca`) atau `pending` kedaluwarsa.
    pub const PAIR_INCOMPLETE: &str = "pairing_tidak_tuntas";
    /// Penyimpanan gagal (Store::save_*).
    pub const STORE_FAILED: &str = "gagal_simpan";
    /// Versi protokol lawan berbeda.
    pub const VERSION_MISMATCH: &str = "versi_tidak_cocok";
    /// Fokus/Broadcast ditolak router (`RouterOut::Unavailable`).
    pub const FOCUS_UNAVAILABLE: &str = "fokus_tidak_tersedia";
    /// Lease tujuan ditolak/diakhiri (untuk UI tujuan).
    pub const LEASE_ENDED: &str = "lease_berakhir";
    /// Sumber capture mati (`Stopped`) atau gagal start.
    pub const SOURCE_STOPPED: &str = "capture_berhenti";
    pub const SOURCE_RECOVERY: &str = "capture_pemulihan";
    /// Perangkat lawan meminta penandaan monitor (`Message::Identify`).
    pub const IDENTIFY: &str = "identify";
    /// Saluran kendali macet (Overflow) sehingga lease diakhiri.
    pub const LINK_STALLED: &str = "tautan_macet";
    /// Alamat Manual peer sudah penuh (8); alamat baru tidak ditambahkan.
    pub const MANUAL_FULL: &str = "alamat_manual_penuh";
}

/// Kode galat tambahan engine (di luar `api::codes`).
pub(crate) mod err {
    /// Peer tepercaya tetapi sedang tidak tersambung.
    pub const OFFLINE: &str = "peer_offline";
    /// Pendengar gagal diikat.
    pub const LISTEN: &str = "listen_gagal";
    /// Alamat Manual ke-9 untuk satu peer ditolak (kode K-4).
    pub const MANUAL_FULL: &str = super::api::codes::MANUAL_FULL;
}

fn engine_err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message)
}

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::new(api::codes::INVALID_ARGUMENT, message)
}

fn storage_err(e: &io::Error) -> EngineError {
    // Hanya jenis galat: pesan OS dapat memuat path pribadi (aturan 7).
    EngineError::new(
        api::codes::STORAGE,
        format!("Could not save: {:?}", e.kind()),
    )
}

// ------------------------------------------------------------------ jam engine

/// Jam engine. Produksi = [`SystemClock`]; tes memakai `testkit::ManualClock`
/// (implementasi di bawah). Hanya aktor, `Net`, `PairingFlow` memakainya;
/// thread router/tujuan/mux memakai `Instant::now()` nyata (tenggat lease diuji
/// dengan waktu dinding).
pub trait EngineClock: Send + Sync + 'static {
    fn now(&self) -> Instant;
    /// Milidetik sejak epoch Unix (untuk `PairingView.open_until`).
    fn unix_ms(&self) -> u64;
    /// Daftarkan kait yang dipanggil tiap kali waktu dimajukan manual (jam nyata: tidak pernah).
    fn on_advance(&self, hook: Box<dyn Fn() + Send + Sync>);
}

/// Jam nyata.
pub struct SystemClock;

impl EngineClock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
    fn on_advance(&self, _hook: Box<dyn Fn() + Send + Sync>) {}
}

/// Epoch jam dinding tiruan untuk `ManualClock` (jam manual tidak punya jam dinding).
#[cfg(any(test, feature = "testkit"))]
#[doc(hidden)]
pub const MANUAL_CLOCK_EPOCH_MS: u64 = 1_800_000_000_000;

#[cfg(any(test, feature = "testkit"))]
impl EngineClock for crate::testkit::ManualClock {
    fn now(&self) -> Instant {
        crate::testkit::ManualClock::now(self)
    }
    fn unix_ms(&self) -> u64 {
        MANUAL_CLOCK_EPOCH_MS + self.elapsed().as_millis() as u64
    }
    fn on_advance(&self, hook: Box<dyn Fn() + Send + Sync>) {
        self.subscribe(hook);
    }
}

// ------------------------------------------------------------------ lingkungan start

/// Penyetelan yang tidak ada di `EngineConfig` (beku). `Default` = produksi.
/// Dipakai tes integrasi dan `examples/headless_peer.rs` lewat [`start_with`].
#[doc(hidden)]
pub struct EngineEnv {
    pub clock: Arc<dyn EngineClock>,
    pub net: NetTuning,
    /// Ganti kait berbagi (tes merekam panggilan kait).
    pub hooks: Option<Box<dyn SharingHooks>>,
    /// Jeda grant setelah `TakeOver` (`control::TAKEOVER_PAUSE`).
    pub takeover_pause: Duration,
    /// OS yang diumumkan di `Hello` (tes memasangkan OS berbeda); `None` = OS build ini.
    pub os: Option<Os>,
}

impl Default for EngineEnv {
    fn default() -> Self {
        EngineEnv {
            clock: Arc::new(SystemClock),
            net: NetTuning::default(),
            hooks: None,
            takeover_pause: control::TAKEOVER_PAUSE,
            os: None,
        }
    }
}

/// Menjalankan engine. Lihat [`start_with`].
pub fn start(
    cfg: EngineConfig,
    identity: Identity,
    adapters: Adapters,
    store: Box<dyn Store>,
) -> io::Result<(EngineHandle, Receiver<EngineEvent>)> {
    start_with(cfg, identity, adapters, store, EngineEnv::default())
}

/// Pengaturan efektif saat start: berkas `settings.json` menang; bila belum ada,
/// bawaan aman K-7 dengan nama/port/folder/peran/chord dari `EngineConfig`.
/// Bidang identitas yang kosong di berkas diisi dari `EngineConfig`.
pub(crate) fn effective_settings(persisted: Option<Settings>, cfg: &EngineConfig) -> Settings {
    match persisted {
        None => {
            let mut s =
                Settings::secure_defaults(cfg.name.clone(), cfg.port, cfg.receive_dir.clone());
            s.controller = cfg.controller;
            if cfg.chord.is_valid() {
                s.chord = cfg.chord.clone();
            }
            s
        }
        Some(mut s) => {
            if s.name.trim().is_empty() {
                s.name = cfg.name.clone();
            }
            if s.receive_dir.as_os_str().is_empty() {
                s.receive_dir = cfg.receive_dir.clone();
            }
            // Pintasan lama yang kini tidak sah (mis. Shift + huruf dari versi
            // sebelumnya) diganti bawaan agar tidak memakan ketikan.
            if !s.chord.is_valid() {
                s.chord = crate::ports::Chord::default();
            }
            s.version = api::SETTINGS_VERSION;
            s
        }
    }
}

/// Muat entri kepercayaan satu per satu (K30-21): entri rusak atau id ganda
/// DIBUANG (bukan gagal total); jumlah yang dibuang dikembalikan untuk `Notice`.
pub(crate) fn load_trust(records: &[api::PeerRecord]) -> (TrustStore, usize) {
    let trust = TrustStore::new();
    let mut dropped = 0;
    for r in records {
        match TrustedPeer::from_record(r) {
            Ok(p) if !trust.contains(&p.id) => {
                trust.insert(p);
            }
            _ => dropped += 1,
        }
    }
    (trust, dropped)
}

/// `start` dengan lingkungan eksplisit. Urutan:
/// 1. `store.load()`; `TrustStore` dari `peers` (entri rusak dibuang satu per
///    satu + `Notice(peers_rusak)`, bukan gagal total); pengaturan efektif; layout.
/// 2. `EvTx::new`; `EngineHandle::channel()` + thread pump panggilan; watcher
///    `MonitorProvider::watch`/`SessionWatch::watch` lewat thread penerus.
/// 3. `Control::spawn`, `Net::new`, `PairingFlow::new`, `Core`, `Engine`.
/// 4. `net.set_listening(settings.listening, port)`; kegagalan = `Notice`, BUKAN `Err`.
/// 5. Thread aktor "tetituts-engine"; event pertama `State` segera (tes membaca
///    `me.port` dari sini).
pub fn start_with(
    cfg: EngineConfig,
    identity: Identity,
    adapters: Adapters,
    store: Box<dyn Store>,
    env: EngineEnv,
) -> io::Result<(EngineHandle, Receiver<EngineEvent>)> {
    let (engine, ev, out_rx) = build(cfg, identity, adapters, store, env)?;

    // Pump panggilan: `EngineHandle::call` -> `Ev::Call`. Semua pegangan dijatuhkan -> `CallsClosed`.
    let (handle, call_rx) = EngineHandle::channel();
    {
        let ev = ev.clone();
        std::thread::Builder::new()
            .name("tetituts-calls".into())
            .spawn(move || {
                while let Ok(call) = call_rx.recv() {
                    // Aktor berhenti: `call` dijatuhkan -> pemanggil menerima `engine_berhenti`.
                    if !ev.send(Ev::Call(call)) {
                        return;
                    }
                }
                ev.send(Ev::CallsClosed);
            })?;
    }
    std::thread::Builder::new()
        .name("tetituts-engine".into())
        .spawn(move || engine.run())?;
    Ok((handle, out_rx))
}

/// Bangun aktor beserta adaptornya tanpa menjalankan utas aktor (tes memanggil metodenya langsung).
fn build(
    cfg: EngineConfig,
    identity: Identity,
    adapters: Adapters,
    store: Box<dyn Store>,
    env: EngineEnv,
) -> io::Result<(Engine, EvTx, Receiver<EngineEvent>)> {
    let persisted = store.load()?;
    let (out_tx, out_rx) = mpsc::channel::<EngineEvent>();

    let (trust, dropped) = load_trust(&persisted.peers);
    if dropped > 0 {
        let _ = out_tx.send(EngineEvent::Notice {
            code: notice::PEERS_CORRUPT,
            message: format!("Removed {dropped} invalid device entries from the trusted list."),
        });
    }
    let settings = effective_settings(persisted.settings, &cfg);
    let layout = persisted.layout.unwrap_or_else(LayoutDoc::empty);

    let id = identity.fingerprint();
    let identity = Arc::new(identity);
    let (ev, ev_rx) = EvTx::channel();
    let clock = env.clock;
    {
        let waker = ev.waker();
        clock.on_advance(Box::new(move || waker()));
    }

    let Adapters {
        sink,
        source,
        monitors,
        clipboard,
        session,
        permissions,
        power,
        ble,
    } = adapters;

    // Watcher OS lewat thread penerus (adaptor menulis ke `Sender`, kita meneruskan ke aktor).
    {
        let (tx, rx) = mpsc::channel::<()>();
        monitors.watch(tx);
        let ev = ev.clone();
        std::thread::Builder::new()
            .name("tetituts-watch-mon".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    if !ev.os(OsEvent::MonitorsChanged) {
                        break;
                    }
                }
            })?;
    }
    {
        let (tx, rx) = mpsc::channel::<SessionEvent>();
        session.watch(tx);
        let ev = ev.clone();
        std::thread::Builder::new()
            .name("tetituts-watch-sess".into())
            .spawn(move || {
                while let Ok(e) = rx.recv() {
                    if !ev.os(OsEvent::Session(e)) {
                        break;
                    }
                }
            })?;
    }

    let mut local_monitors = monitors.monitors().unwrap_or_default();
    local_monitors.truncate(MAX_MONITORS);
    clamp_monitor_ids(&mut local_monitors);

    #[cfg(feature = "dev-hooks")]
    let (watchdog, latency) = (
        cfg.hooks.capture_max_secs.map(Duration::from_secs),
        cfg.hooks
            .latency_log
            .as_deref()
            .and_then(|p| control::LatencyLog::open(p).ok()),
    );
    #[cfg(not(feature = "dev-hooks"))]
    let (watchdog, latency) = (None, None);

    let ctl = Control::spawn(ControlInit {
        self_id: id,
        sink,
        source,
        local_monitors: local_monitors.clone(),
        chord: settings.chord.clone(),
        watchdog,
        latency,
        start_source: source_runs(&settings),
        shared_pointer: shared_mode(&settings),
        shared_only: shared_only(&settings),
        ev: ev.clone(),
    })?;

    let gate = PairAcceptGate::default();
    let advert_name = advert_name(&settings.name, &cfg.profile);
    let backoff_cfg = env.net.backoff;
    let net_tuning = env.net;
    let mut net = Net::new(NetInit {
        identity: identity.clone(),
        trust: trust.clone(),
        gate: gate.clone(),
        advert_name,
        own_id8: crate::discovery::id8_of(&id),
        tuning: net_tuning.clone(),
        ev: ev.clone(),
    });
    if let Some(b) = ble {
        net.attach_ble(b);
    }
    let mut pairing = PairingFlow::new(&identity, settings.name.clone(), gate.clone());
    pairing.set_tuning(&net_tuning);

    // Entri peer hidup dari trust; alamat tersimpan ke RouteBook.
    let now = clock.now();
    let unix_secs = clock.unix_ms() / 1000;
    let mut peers = BTreeMap::new();
    for (pid, tp) in trust.snapshot().iter() {
        net.restore_addresses(*pid, &tp.addresses);
        let mut entry = new_entry(*pid, backoff_cfg);
        if tp.pending {
            let age = Duration::from_secs(unix_secs.saturating_sub(tp.added_at));
            entry.pending_since = Some(now.checked_sub(age).unwrap_or(now));
        }
        peers.insert(*pid, entry);
    }

    // Pengikatan pendengar: kegagalan = Notice, bukan Err.
    if settings.listening {
        match net.set_listening(true, settings.port) {
            Ok(_) => net.refresh_local_addresses(),
            Err(e) => {
                let _ = out_tx.send(EngineEvent::Notice {
                    code: notice::LISTEN_FAILED,
                    message: format!(
                        "Could not start listening on the configured port: {:?}",
                        e.kind()
                    ),
                });
            }
        }
    }

    let (jobs_tx, jobs_rx) = mpsc::channel();
    let os_status = permissions.status();
    // T1: produksi memasang kait berbagi (tes tetap boleh mengganti lewat env).
    let sharing = true;
    let hooks = env
        .hooks
        .unwrap_or_else(|| Box::new(sharing::Sharing::new(id, &cfg, &settings)));
    let mut core = Core {
        settings_rev: (0, None),
        share: None,
        cfg,
        env_takeover_pause: env.takeover_pause,
        os: env.os.unwrap_or_else(local_os),
        swap_default: BTreeSet::new(),
        holder: None,
        id,
        identity,
        clock,
        ev: ev.clone(),
        out: out_tx,
        store,
        trust,
        settings,
        layout,
        peers,
        net,
        pairing,
        ctl,
        clipboard,
        monitors,
        _session: session,
        permissions,
        power,
        power_guard: None,
        local_monitors,
        local_addresses: Vec::new(),
        focus: FocusView::Local,
        broadcast: None,
        incoming: None,
        shared_incoming: BTreeMap::new(),
        controlled_by: None,
        session_blocks: SessionBlocks::default(),
        takeover_until: None,
        roster: Vec::new(),
        snapshot: SnapshotGate::default(),
        hook_workers: Vec::new(),
        jobs_tx,
        jobs_rx,
        last_os_poll: None,
        ts_next: None,
        ts_misses: 0,
        shutting_down: false,
        gate,
        backoff_cfg,
        os_status,
        source_perm_lost: false,
        source_recovering: false,
        outgoing: BTreeMap::new(),
        peers_dirty: true,
        last_hook_tick: None,
        sharing,
        pair_peers: BTreeMap::new(),
        pair_targets: BTreeMap::new(),
    };
    core.snapshot.mark();
    let engine = Engine {
        epoch: 0,
        fenced: false,
        pending_fence: None,
        deferred_monitors: false,
        stop_reply: None,
        core,
        hooks,
        rx: ev_rx,
    };
    Ok((engine, ev, out_rx))
}

fn new_entry(id: DeviceId, backoff: BackoffCfg) -> PeerEntry {
    PeerEntry {
        id,
        live: None,
        dial: DialState {
            backoff: Backoff::new(backoff),
            inflight: false,
            forced: false,
            hold: false,
        },
        last_hello: None,
        last_error: None,
        pending_since: None,
        roster_sent: None,
    }
}

// ------------------------------------------------------------------ kanal aktor

/// Kapasitas kanal aktor. Penuh = pengirim (pump sesi, pekerja) menunggu:
/// backpressure disengaja. Aktor TIDAK pernah mengirim ke kanalnya sendiri
/// secara blocking (pakai `EvTx::wake` yang `try_send`).
pub(crate) const EV_CAPACITY: usize = 1024;

/// Ppengamatan OS yang diteruskan thread penerus watcher.
pub(crate) enum OsEvent {
    Session(SessionEvent),
    /// `MonitorProvider::watch` memberi tahu; aktor membaca `monitors()` ulang.
    MonitorsChanged,
}

/// Satu-satunya kanal masuk aktor.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Ev {
    Call(Call),
    /// Semua `EngineHandle` dijatuhkan: aktor berhenti rapi (sama dengan `Shutdown`).
    CallsClosed,
    Net(NetEvent),
    Session(SessionUp),
    Ctl(CtlEvent),
    Os(OsEvent),
    /// Bangun aktor (kemajuan jam, `JobTx::send`, permintaan `tick`); isinya tak berarti.
    Wake,
}

/// Pengirim ke aktor. Murah di-klon; dipegang semua thread pembantu.
#[derive(Clone)]
pub(crate) struct EvTx {
    tx: SyncSender<Ev>,
}

impl EvTx {
    pub fn channel() -> (EvTx, Receiver<Ev>) {
        let (tx, rx) = mpsc::sync_channel(EV_CAPACITY);
        (EvTx { tx }, rx)
    }

    /// Blocking bila kanal penuh. `false` bila aktor sudah berhenti.
    pub fn send(&self, ev: Ev) -> bool {
        self.tx.send(ev).is_ok()
    }
    pub fn net(&self, ev: NetEvent) -> bool {
        self.send(Ev::Net(ev))
    }
    pub fn ctl(&self, ev: CtlEvent) -> bool {
        self.send(Ev::Ctl(ev))
    }
    pub fn session(&self, up: SessionUp) -> bool {
        self.send(Ev::Session(up))
    }
    pub fn os(&self, ev: OsEvent) -> bool {
        self.send(Ev::Os(ev))
    }

    /// Tidak memblokir; kanal penuh berarti aktor toh akan berputar lagi.
    pub fn wake(&self) {
        let _ = self.tx.try_send(Ev::Wake);
    }

    /// Klosur pembangun untuk `JobTx::new` dan `EngineClock::on_advance`.
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let tx = self.clone();
        Arc::new(move || tx.wake())
    }
}

/// Penghubung pump sesi ke aktor dan thread kendali (implementasi [`SessionHost`]).
pub(crate) struct Wiring {
    pub ev: EvTx,
    pub ctl: control::ControlHandle,
}

impl SessionHost for Wiring {
    fn up(&self, up: SessionUp) {
        self.ev.session(up);
    }
    fn to_controller(&self, peer: DeviceId, gen: u64, item: LeaseItem) {
        self.ctl.to_controller(peer, gen, item);
    }
    fn to_target(&self, peer: DeviceId, gen: u64, item: LeaseItem) {
        self.ctl.to_target(peer, gen, item);
    }
}

// ------------------------------------------------------------------ snapshot <= 10 Hz

/// Selang minimum antar `EngineEvent::State` (<= 10 Hz).
pub(crate) const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(100);

/// Penahan laju snapshot: tandai kotor di tiap perubahan, terbitkan paling cepat
/// tiap [`SNAPSHOT_INTERVAL`]. Murni.
#[derive(Debug, Default)]
pub(crate) struct SnapshotGate {
    dirty: bool,
    last: Option<Instant>,
}

impl SnapshotGate {
    pub fn mark(&mut self) {
        self.dirty = true;
    }

    /// `true` bila kotor dan (belum pernah terbit atau sudah >= interval).
    pub fn due(&self, now: Instant) -> bool {
        self.dirty && self.last.is_none_or(|t| now >= t + SNAPSHOT_INTERVAL)
    }

    /// Catat penerbitan.
    pub fn emitted(&mut self, now: Instant) {
        self.dirty = false;
        self.last = Some(now);
    }

    /// Kapan aktor harus bangun untuk menerbitkan (`None` bila tidak kotor).
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if !self.dirty {
            return None;
        }
        Some(self.last.map_or(now, |t| (t + SNAPSHOT_INTERVAL).max(now)))
    }
}

// ------------------------------------------------------------------ state aktor

/// Keadaan dial sesi satu peer tepercaya.
pub(crate) struct DialState {
    pub backoff: Backoff,
    /// Ada pekerja dial berjalan.
    pub inflight: bool,
    /// `Connect` eksplisit menunggu giliran (melewati backoff sekali).
    pub forced: bool,
    /// `Disconnect` eksplisit: tahan sesi sampai pengguna menyambungkannya kembali.
    pub hold: bool,
}

/// Satu sesi kendali hidup ke peer.
pub(crate) struct LiveSession {
    /// `ControlBinding::generation()`; kunci pencocokan semua laporan sesi.
    pub gen: u64,
    pub mux: MuxHandle,
    /// Kita klien TLS koneksi ini (pendial). Predikat `HookCtx::data_dialer`.
    pub dialer_is_local: bool,
    /// Target dial (bila kita pendial) atau `None`.
    pub dialed: Option<RouteTarget>,
    pub remote: Option<SocketAddr>,
    pub class: RouteClass,
    pub started: Instant,
    /// `Hello` lawan sah, duplikat teratasi, thread kendali/tujuan dan kait sudah diberi tahu.
    /// Kait dan thread kendali TIDAK melihat sesi sebelum ini `true` (erata m-2).
    pub exposed: bool,
    pub pump: Option<JoinHandle<()>>,
    /// `Hello.caps` yang KITA kirim di sesi ini (K30-43: sambung ulang bila berubah).
    pub sent_caps: Caps,
    /// `Hello.monitors` (lalu `MonitorsChanged`) terakhir yang KITA kirim di sesi ini.
    pub sent_monitors: Vec<MonitorInfo>,
    pub sent_controller: bool,
    /// Peringkat `LayoutSync` terakhir yang dikirim pada sesi ini (hindari loop/duplikat).
    pub layout_sent: Option<layout_sync::LayoutRank>,
}

/// Satu peer tepercaya (state hidup; data tetap ada di `TrustStore`).
pub(crate) struct PeerEntry {
    pub id: DeviceId,
    pub live: Option<LiveSession>,
    pub dial: DialState,
    /// `Hello` terakhir (tampilan caps/monitor/label tetap ada saat offline).
    pub last_hello: Option<HelloInfo>,
    pub last_error: Option<String>,
    /// Sejak kapan entri `pending` (kedaluwarsa 10 menit, waktu `EngineClock`).
    pub pending_since: Option<Instant>,
    /// `Roster` terakhir yang kita kirim ke peer ini (hub; hindari kiriman ganda).
    pub roster_sent: Option<Vec<RosterView>>,
}

/// Parameter Broadcast aktif (untuk `AppState.focus`).
pub(crate) struct BroadcastInfo {
    attempt: u64,
    pub members: Vec<(DeviceId, u16)>,
    pub mode: Mode,
    pub evicted: Vec<DeviceId>,
}

/// Lock and sleep notifications are independent and may be repeated.
#[derive(Default)]
struct SessionBlocks {
    screen_locked: bool,
    asleep: bool,
}

impl SessionBlocks {
    fn blocked(&self) -> bool {
        self.screen_locked || self.asleep
    }

    fn update(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Locked => self.screen_locked = true,
            SessionEvent::Unlocked => self.screen_locked = false,
            SessionEvent::WillSleep => self.asleep = true,
            SessionEvent::DidWake => self.asleep = false,
        }
    }
}

/// Kedaluwarsa entri `pending`.
pub(crate) const PENDING_TTL: Duration = Duration::from_secs(600);
/// Selang polling `OsPermissions::status` untuk `AppState.os_permissions`.
pub(crate) const OS_PERM_POLL: Duration = Duration::from_secs(2);
/// Selang `SharingHooks::tick` selagi ada sesi hidup.
pub(crate) const HOOK_TICK: Duration = Duration::from_millis(250);
/// Batas menunggu thread pembantu saat berhenti.
const JOIN_BUDGET: Duration = Duration::from_secs(2);

/// Seluruh state aktor kecuali kait.
pub(crate) struct Core {
    /// Revisi pengaturan untuk `AppState.settings_rev` dan pengaturan saat revisi terakhir.
    pub settings_rev: (u64, Option<Settings>),
    /// T2: tampilan berbagi terakhir dari kait (`transfers`, `clipboard`).
    pub share: Option<(Vec<api::TransferView>, api::ClipboardView)>,
    pub cfg: EngineConfig,
    pub env_takeover_pause: Duration,
    /// OS perangkat ini seperti diumumkan di `Hello`.
    pub os: Os,
    /// Peer yang BARU dipasangkan dan `swap_ctrl_cmd`-nya belum diberi bawaan:
    /// diisi pada `Hello` pertama (OS lawan baru diketahui di sana), dibatalkan
    /// oleh pilihan pengguna.
    // ponytail: hanya di memori; restart sebelum `Hello` pertama = bawaan mati.
    // Simpan penanda di `peers.json` bila itu ternyata sering terjadi.
    pub swap_default: BTreeSet<DeviceId>,
    /// Pemegang pointer bersama menurut thread pengendali (`CtlEvent::Holder`).
    pub holder: Option<DeviceId>,
    pub id: DeviceId,
    pub identity: Arc<Identity>,
    pub clock: Arc<dyn EngineClock>,
    pub ev: EvTx,
    pub out: mpsc::Sender<EngineEvent>,
    pub store: Box<dyn Store>,
    pub trust: TrustStore,
    pub settings: Settings,
    pub layout: LayoutDoc,
    pub peers: BTreeMap<DeviceId, PeerEntry>,
    pub net: Net,
    pub pairing: PairingFlow,
    pub ctl: Control,
    pub clipboard: Box<dyn ClipboardBackend>,
    pub monitors: Box<dyn MonitorProvider>,
    pub _session: Box<dyn SessionWatch>,
    pub permissions: Box<dyn OsPermissions>,
    pub power: Box<dyn PowerHint>,
    /// Penjaga aktivitas OS: dipegang selagi ada sesi terbuka, lease masuk, atau mengendalikan.
    pub power_guard: Option<Box<dyn Send>>,
    pub local_monitors: Vec<crate::proto::MonitorInfo>,
    pub local_addresses: Vec<String>,
    pub focus: FocusView,
    pub broadcast: Option<BroadcastInfo>,
    /// Lease masuk aktif di tujuan (peer, generasi, tujuan).
    pub incoming: Option<(DeviceId, u64, LeasePurpose)>,
    /// Lease masuk pointer bersama (peer -> generasi, tujuan): bisa beberapa
    /// serentak. Tidak mengisi `controlled_by` dan tidak memunculkan Notice;
    /// dihitung untuk power guard dan `lease_active`.
    pub shared_incoming: BTreeMap<DeviceId, (u64, LeasePurpose)>,
    pub controlled_by: Option<ControlledBy>,
    session_blocks: SessionBlocks,
    /// Grant ditolak (`TakenOver`) sampai waktu ini.
    pub takeover_until: Option<Instant>,
    /// `Roster` dari hub yang mengendalikan kita (tujuan) atau hitungan lokal (hub).
    pub roster: Vec<RosterView>,
    pub snapshot: SnapshotGate,
    hook_workers: Vec<JoinHandle<()>>,
    pub jobs_tx: mpsc::Sender<Box<dyn Any + Send>>,
    pub jobs_rx: mpsc::Receiver<Box<dyn Any + Send>>,
    pub last_os_poll: Option<Instant>,
    /// Probe Tailscale otomatis berikutnya; `None` = segera (saat start).
    pub ts_next: Option<Instant>,
    /// Probe berturut-turut yang tidak `Running` (backoff selang probe otomatis).
    pub ts_misses: u32,
    pub shutting_down: bool,
    /// Gerbang transport `pair/1`, disinkronkan dengan jendela WS-11 (K30-16).
    pub gate: PairAcceptGate,
    pub backoff_cfg: BackoffCfg,
    /// Status izin OS terakhir (dipoll tiap [`OS_PERM_POLL`]).
    pub os_status: PermStatus,
    /// Sumber capture berhenti karena izin hilang; mulai ulang saat izin pulih.
    pub source_perm_lost: bool,
    source_recovering: bool,
    /// Active leases by peer, session generation and request id.
    pub outgoing: BTreeMap<DeviceId, (u64, u64)>,
    /// Daftar peer berubah: hitung ulang dan kirim `Roster`.
    pub peers_dirty: bool,
    pub last_hook_tick: Option<Instant>,
    /// Ada kait berbagi sungguhan terpasang (menentukan `FILE_*` di `Hello.caps`).
    pub sharing: bool,
    /// Percobaan pairing -> id lawan (dari `PairingPrompt.fingerprint`).
    pub pair_peers: BTreeMap<u64, DeviceId>,
    /// Percobaan `PairWith` -> alamat yang diketik (untuk batas alamat Manual).
    pub pair_targets: BTreeMap<u64, RouteTarget>,
}

/// Aktor: state + kait + kanal masuk.
struct PendingFence {
    until: Instant,
    ack: Receiver<(u64, bool)>,
    reply: api::ReplyTx,
}

pub(crate) struct Engine {
    epoch: u64,
    fenced: bool,
    pending_fence: Option<PendingFence>,
    deferred_monitors: bool,
    stop_reply: Option<api::ReplyTx>,
    pub core: Core,
    pub hooks: Box<dyn SharingHooks>,
    pub rx: Receiver<Ev>,
}

/// Sisi engine dari `HookCtx`. Meminjam `Core` selama satu panggilan kait.
/// Aturan: `send` -> `LiveSession.mux.send_msg` (hanya sesi `exposed`; selain itu
/// `Err(Closed)`); `data_dialer` `Some` HANYA bila `dialer_is_local` (predikat arah,
/// B-1) -> `net.data_dialer`; `binding` = `mux.binding()`; `route_class` =
/// `net.route_class`; `emit` -> `Core::out` (dan, selama `on_command(SendFiles)`,
/// menangkap `EngineEvent::Transfer.offer` pertama sebagai balasan `Reply::Offer`;
/// lihat desain "Kesenjangan balasan SendFiles"); `perms` dari `TrustStore`
/// (milik saya, milik lawan = `Hello.perms`); `peers` = peer `exposed`;
/// `lease_active` = `incoming` atau lease pengendali aktif; `spawn` = thread
/// bernama dengan `JobTx::new(core.jobs_tx.clone(), core.ev.waker())`.
pub(crate) struct HostView<'a> {
    pub core: &'a mut Core,
    /// Offer pertama yang di-emit kait selama panggilan ini (balasan `SendFiles`).
    pub first_offer: Option<OfferId>,
}

impl HostView<'_> {
    /// Sesi hidup yang sudah terbuka (Hello sah, duplikat teratasi).
    fn exposed(&self, peer: &DeviceId) -> Option<&LiveSession> {
        self.core
            .peers
            .get(peer)
            .and_then(|e| e.live.as_ref())
            .filter(|l| l.exposed)
    }
}

impl HookHost for HostView<'_> {
    fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), crate::link::SendError> {
        match self.exposed(&peer) {
            Some(live) => live.mux.send_msg(msg),
            None => Err(crate::link::SendError::Closed),
        }
    }
    fn data_dialer(&self, peer: DeviceId) -> Option<api::DataDialer> {
        let live = self.exposed(&peer)?;
        if !live.dialer_is_local {
            return None;
        }
        self.core
            .net
            .data_dialer(peer, live.mux.binding(), live.class)
    }
    fn binding(&self, peer: DeviceId) -> Option<crate::link::ControlBinding> {
        self.exposed(&peer).map(|l| l.mux.binding())
    }
    fn negotiated_caps(&self, peer: DeviceId) -> Caps {
        self.exposed(&peer)
            .and_then(|l| {
                self.core
                    .peers
                    .get(&peer)?
                    .last_hello
                    .as_ref()
                    .map(|h| l.sent_caps & h.caps)
            })
            .unwrap_or_default()
    }
    fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
        let live = self.exposed(&peer)?;
        Some(self.core.net.route_class(peer).unwrap_or(live.class))
    }
    fn emit(&mut self, ev: EngineEvent) {
        // T2: `State` dari kait = tampilan parsial; masuk snapshot engine, bukan ke UI.
        if let EngineEvent::State(st) = ev {
            self.core.share = Some((st.transfers, st.clipboard));
            self.core.snapshot.mark();
            return;
        }
        if self.first_offer.is_none() {
            if let EngineEvent::Transfer { offer, .. } = &ev {
                self.first_offer = Some(*offer);
            }
        }
        let _ = self.core.out.send(ev);
    }
    fn perms(&self, peer: DeviceId) -> Option<(crate::proto::Perms, crate::proto::Perms)> {
        self.exposed(&peer)?;
        let mine = self.core.trust.get(&peer)?.perms;
        let theirs = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.last_hello.as_ref())
            .map(|h| h.perms)
            .unwrap_or_default();
        Some((mine, theirs))
    }
    fn peers(&self) -> Vec<DeviceId> {
        self.core
            .peers
            .iter()
            .filter(|(_, e)| e.live.as_ref().is_some_and(|l| l.exposed))
            .map(|(id, _)| *id)
            .collect()
    }
    fn focus(&self) -> FocusView {
        self.core.focus.clone()
    }
    fn is_controller(&self) -> bool {
        self.core.settings.controller
    }
    fn lease_active(&self, peer: DeviceId) -> bool {
        self.core.incoming.is_some_and(|(p, _, _)| p == peer)
            || self.core.shared_incoming.contains_key(&peer)
            || self.core.outgoing.contains_key(&peer)
    }
    fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
        &mut *self.core.clipboard
    }
    fn spawn(&mut self, name: &str, job: Box<dyn FnOnce(JobTx) + Send>) {
        let tx = JobTx::new(self.core.jobs_tx.clone(), self.core.ev.waker());
        // Gagal membuat thread: pekerja tidak jalan; kait menerima kehilangan hasil
        // seperti pekerja yang mati (tidak ada `on_job`).
        self.core.hook_workers.retain(|h| !h.is_finished());
        if let Ok(handle) = std::thread::Builder::new()
            .name(format!("tetituts-job-{name}"))
            .spawn(move || job(tx))
        {
            self.core.hook_workers.push(handle);
        }
    }
    fn now(&self) -> Instant {
        self.core.clock.now()
    }
    fn close_peer(&mut self, peer: DeviceId) {
        if let Some(live) = self.exposed(&peer) {
            live.mux.close();
        }
    }
}

// ------------------------------------------------------------------ fungsi murni

fn clamp_monitor_ids(list: &mut [MonitorInfo]) {
    for m in list {
        m.id = clamp_bytes(&m.id, MAX_MONITOR_ID_BYTES);
    }
}

/// Nama iklan mDNS: nama perangkat, ditambah profil bila bukan bawaan, dipotong ke batas
/// 63 byte nama instans DNS-SD (lebih panjang = iklan ditolak tanpa suara).
fn advert_name(name: &str, profile: &str) -> String {
    let full = if profile.is_empty() || profile == "default" {
        name.to_owned()
    } else {
        format!("{name} ({profile})")
    };
    clamp_bytes(&full, 63)
}

/// Potong ke paling banyak `max` byte pada batas karakter.
pub(crate) fn clamp_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// `InputSink` dapat dipakai sebagai tujuan kendali.
pub(crate) fn sink_usable(c: SinkCaps) -> bool {
    c.keyboard || c.buttons || c.pointer_absolute || c.scroll
}

/// `Hello.caps` kita. `sharing` = kait berbagi sungguhan terpasang dan folder terima ada.
pub(crate) fn compute_caps(
    sink: SinkCaps,
    source: SourceCaps,
    clip: ClipCaps,
    sharing: bool,
) -> Caps {
    let mut caps = Caps::empty();
    if sink_usable(sink) {
        caps |= Caps::CONTROL_TARGET;
        if sink.pointer_absolute {
            caps |= Caps::POINTER_ABSOLUTE | Caps::BROADCAST_TARGET;
        }
    }
    if source.pointer_observe || source.barriers {
        caps |= Caps::CONTROL_SOURCE;
    }
    if clip.text {
        caps |= Caps::CLIP_TEXT;
    }
    if clip.files {
        caps |= Caps::CLIP_FILES;
    }
    if sharing {
        caps |= Caps::FILE_RECEIVE | Caps::FILE_SEND | Caps::CLIP_PREPARE_PROGRESS;
    }
    if sink_usable(sink) || source.pointer_observe || source.barriers {
        caps |= Caps::LAYOUT_SYNC;
    }
    caps
}

/// Mode pointer bersama berlaku di host ini. Linux tidak pernah mengiklankan
/// cap-nya (lihat `shared_pointer_cap`), jadi di sana setelan itu tidak
/// menyalakan apa pun di thread kendali.
pub(crate) fn shared_mode(s: &Settings) -> bool {
    s.shared_pointer && !cfg!(target_os = "linux")
}

/// Sumber capture berjalan: pengendali klasik ATAU mode pointer bersama (yang
/// sengaja tidak mensyaratkan `controller`: dua pengendali merusak peran clipboard).
pub(crate) fn source_runs(s: &Settings) -> bool {
    s.controller || shared_mode(s)
}

/// Sumber berjalan HANYA karena pointer bersama: perangkat yang setelan
/// pengendalinya mati hanya boleh menyeberang/fokus ke peer bersama.
pub(crate) fn shared_only(s: &Settings) -> bool {
    shared_mode(s) && !s.controller
}

/// `Caps::SHARED_POINTER` diiklankan: pengaturan hidup, sumber dapat mengamati
/// pointer, sink dapat menempatkan pointer secara absolut.
// ponytail: Linux dikecualikan dulu. Pengikut X11 menahan grab root tanpa batas
// (mematikan pengunci layar); Wayland tak bisa grab sesuai permintaan. Jalur
// naik: ScreenSaverNotify -> Locked.
pub(crate) fn shared_pointer_cap(on: bool, sink: SinkCaps, source: SourceCaps) -> bool {
    on && source.pointer_observe && sink.pointer_absolute && !cfg!(target_os = "linux")
}

/// Sisa umur `pending` (detik) berdasarkan `added_at` (detik epoch) dan jam dinding;
/// dipakai saat start agar restart tidak memperpanjang 10 menit.
#[cfg(test)]
pub(crate) fn pending_age(added_at_secs: u64, now_secs: u64) -> Duration {
    Duration::from_secs(now_secs.saturating_sub(added_at_secs))
}

/// `true` bila entri `pending` sejak `since` sudah melewati [`PENDING_TTL`].
pub(crate) fn pending_expired(since: Instant, now: Instant) -> bool {
    now >= since + PENDING_TTL
}

/// Tampilan IPC dari fokus router (+ parameter Broadcast bila ada).
pub(crate) fn focus_state(view: &FocusView, bc: Option<&BroadcastInfo>) -> FocusState {
    match view {
        FocusView::Local => FocusState::local(),
        FocusView::Peer(p) => FocusState::remote(*p),
        FocusView::Broadcast { members } => FocusState {
            mode: FocusMode::Broadcast,
            peer: None,
            members: Some(
                members
                    .iter()
                    .map(|m| api::BroadcastMember {
                        peer: *m,
                        monitor: bc
                            .and_then(|b| b.members.iter().find(|(p, _)| p == m))
                            .map_or(0, |(_, mon)| *mon),
                    })
                    .collect(),
            ),
            broadcast_mode: bc.map(|b| b.mode.into()),
            evicted: bc.map(|b| b.evicted.clone()).unwrap_or_default(),
        },
    }
}

/// Roster untuk `target`: entri hub sendiri lebih dulu (`hub`, agar tujuan dapat
/// mengirim berkas ke hub; tiket WS-52), lalu semua peer terbuka lain, urutan id,
/// dibatasi `MAX_ROSTER`.
pub(crate) fn roster_for(
    target: Option<DeviceId>,
    open: &[(DeviceId, HelloInfo)],
    hub: Option<RosterView>,
) -> Vec<RosterView> {
    hub.into_iter()
        .chain(
            open.iter()
                .filter(|(id, _)| Some(*id) != target)
                .map(|(id, h)| RosterView {
                    id: *id,
                    name: clamp_bytes(&h.name, MAX_NAME_BYTES),
                    files_receive: h.caps.contains(Caps::FILE_RECEIVE) && h.perms.files_receive,
                    receive_label: clamp_bytes(&h.receive_label, MAX_LABEL_BYTES),
                }),
        )
        .take(MAX_ROSTER)
        .collect()
}

/// Alamat Manual peer sudah penuh dan `target` bukan salah satunya (WS-53:
/// engine menolak, bukan mengusir diam-diam).
pub(crate) fn manual_full(addresses: &[String], target: &RouteTarget) -> bool {
    let canon = target.to_string();
    let manual = addresses
        .iter()
        .filter(|a| !a.starts_with(REMEMBERED_PREFIX))
        .collect::<Vec<_>>();
    !manual.iter().any(|a| **a == canon) && manual.len() >= MAX_MANUAL_TARGETS
}

fn roster_wire(list: &[RosterView]) -> Vec<RosterEntry> {
    list.iter()
        .map(|r| RosterEntry {
            id: r.id,
            name: r.name.clone(),
            files_receive: r.files_receive,
            receive_label: r.receive_label.clone(),
        })
        .collect()
}

/// (label lokal, label per peer, jumlah total) hasil [`identify_plan`].
pub(crate) type IdentifyPlan = (Vec<(u16, u16)>, BTreeMap<DeviceId, Vec<(u16, u16)>>, u32);

/// Penomoran global `Identify`: monitor lokal 1..n, lalu tiap peer (urutan id)
/// melanjutkan. Mengembalikan (label lokal, label per peer, jumlah total).
pub(crate) fn identify_plan(local: usize, peers: &[(DeviceId, usize)]) -> IdentifyPlan {
    let mut next: u16 = 1;
    let mut take = |n: usize| -> Vec<(u16, u16)> {
        (0..n.min(MAX_MONITORS))
            .map(|i| {
                let l = (i as u16, next);
                next = next.saturating_add(1);
                l
            })
            .collect()
    };
    let mine = take(local);
    let mut per = BTreeMap::new();
    for (id, n) in peers {
        per.insert(*id, take(*n));
    }
    let total = u32::from(next - 1);
    (mine, per, total)
}

/// Validasi `Settings` dari UI sebelum dipakai.
pub(crate) fn validate_settings(s: &Settings) -> Result<(), EngineError> {
    if s.name.trim().is_empty() {
        return Err(invalid("The device name cannot be empty."));
    }
    if s.name.len() > MAX_NAME_BYTES {
        return Err(invalid("The device name is too long."));
    }
    if !s.chord.is_valid() {
        return Err(invalid(
            "The shortcut for returning control here is invalid.",
        ));
    }
    Ok(())
}

/// Bawaan `swap_ctrl_cmd` entri peer baru: tukar hanya bila tepat satu sisi macOS
/// (Cmd di Mac = Ctrl di Windows/Linux).
pub(crate) fn swap_default(me: Os, peer: Os) -> bool {
    (me == Os::Macos) != (peer == Os::Macos)
}

/// Waktu lease sesi kendali yang tahan terhadap perbedaan kelas rute antar-perangkat
/// (mis. satu sisi Tailscale `Slow` dan sisi lain `Fast`, atau Tailscale beralih antara
/// jalur langsung dan DERP di tengah sesi).
///
/// - Pada rute Tailscale (`RouteKind::Tailscale` atau IP peer Tailscale), gunakan masa
///   lease `Slow` (bawaan 1500 ms, tetap memenuhi batas lepas <= 2 detik D-05) agar tujuan
///   tetap menerima heartbeat pengendali `Slow`/lama dan tahan lonjakan DERP.
/// - Selang heartbeat dibatasi tidak lebih lambat dari `cfg.lease_fast.1` (bila keduanya
///   valid), sehingga pengendali yang mengira rutenya `Slow` tetap mampu memperbarui
///   tujuan `Fast` (2 * 200 ms < 750 ms, tidak seperti 2 * 400 ms > 750 ms). Bila RTT >
///   heartbeat, `ControllerLease` tetap mengirim paling banyak satu `Response` per
///   `Challenge`.
pub(crate) fn session_lease_timing(
    cfg: &EngineConfig,
    route_kind: Option<RouteKind>,
    class: RouteClass,
    remote: Option<SocketAddr>,
) -> LeaseTiming {
    let tailscale = route_kind == Some(RouteKind::Tailscale)
        || remote.is_some_and(|addr| is_tailscale_addr(addr.ip()));
    let effective_class = if tailscale { RouteClass::Slow } else { class };
    let base = cfg.lease_timing(effective_class);
    let fast = cfg.lease_timing(RouteClass::Fast);
    if !base.0.is_zero()
        && !base.1.is_zero()
        && base.1 < base.0
        && !fast.1.is_zero()
        && fast.1 < base.0
    {
        (base.0, base.1.min(fast.1), base.2)
    } else {
        base
    }
}

fn local_os() -> Os {
    if cfg!(target_os = "macos") {
        Os::Macos
    } else if cfg!(target_os = "windows") {
        Os::Windows
    } else {
        Os::Linux
    }
}

fn deny_text(why: DenyReason) -> &'static str {
    match why {
        DenyReason::NoPermission => "permission denied",
        DenyReason::Busy => "device is busy",
        DenyReason::Locked => "screen is locked",
        DenyReason::TakenOver => "control was recently taken back",
        DenyReason::Unsupported => "unsupported",
    }
}

fn unavailable_text(reason: crate::router::UnavailableReason) -> &'static str {
    use crate::router::UnavailableReason as R;
    match reason {
        R::NoSource => "The input capture source does not support switching devices.",
        R::NoActivation => "The compositor has not activated input capture yet.",
        R::PeerOffline => "The destination device is offline.",
        R::NoGeometry => "The destination device is not in the layout yet.",
        R::Held => "A key or mouse button is still held down, so control did not switch.",
        R::Busy => "A device switch or broadcast is already in progress.",
        R::NoMembers => "No devices are ready to join Broadcast.",
    }
}

fn end_text(why: EndReason) -> &'static str {
    match why {
        EndReason::Released => "control was released",
        EndReason::Takeover => "control was taken back",
        EndReason::Locked => "screen is locked",
        EndReason::Sleep => "device went to sleep",
        EndReason::MonitorsChanged => "monitor arrangement changed",
        EndReason::Revoked => "permission was revoked",
        EndReason::Expired => "control lease expired",
        EndReason::Error => "could not apply input",
    }
}

/// Teks pendek `PeerView.last_error` untuk sebab sesi berakhir (tanpa data pribadi);
/// `None` = akhir normal.
fn close_error(why: &CloseWhy) -> Option<String> {
    match why {
        CloseWhy::Local => None,
        CloseWhy::PeerBye(ByeReason::Shutdown) => Some("the other device shut down".into()),
        CloseWhy::PeerBye(ByeReason::Duplicate) => None,
        CloseWhy::PeerBye(ByeReason::Revoked) => Some("the other device revoked trust".into()),
        CloseWhy::PeerBye(ByeReason::VersionMismatch) | CloseWhy::VersionMismatch(_) => {
            Some("protocol versions differ".into())
        }
        CloseWhy::Transport(kind) => Some(format!("connection dropped ({kind:?})")),
        CloseWhy::HelloTimeout => Some("the other device did not send a Hello message".into()),
        CloseWhy::Protocol(_) => Some("protocol violation".into()),
    }
}

fn min_opt(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

/// Tunggu `h` selesai paling lama sampai `deadline`; setelahnya dilepas (detach).
fn join_until(h: JoinHandle<()>, deadline: Instant) -> bool {
    while !h.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    h.is_finished() && h.join().is_ok()
}

// ------------------------------------------------------------------ loop aktor

impl Engine {
    /// Loop aktor sampai `Shutdown`/`CallsClosed`. Kerangka iterasi (lihat dokumentasi modul):
    /// `rx.recv_timeout(deadline - now)` -> `handle_ev` -> kuras `jobs_rx` -> `tick`
    /// -> `maybe_snapshot`. Saat berhenti: `Net::shutdown`, `PairingFlow::shutdown`,
    /// `Control::shutdown`, tutup semua mux (`Bye { Shutdown }` lalu `close`), lepas
    /// power guard, join thread dengan batas waktu.
    pub fn run(mut self) {
        self.core.snapshot.mark();
        loop {
            let now = self.core.clock.now();
            let got = match self.next_deadline(now) {
                Some(d) => self.rx.recv_timeout(d.saturating_duration_since(now)),
                None => self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match got {
                Ok(ev) => {
                    self.handle_ev(ev);
                    // Kuras antrean yang sudah menumpuk sebelum tick/snapshot (batas agar tenggat tetap jalan).
                    for _ in 0..256 {
                        if self.core.shutting_down {
                            break;
                        }
                        match self.rx.try_recv() {
                            Ok(e) => self.handle_ev(e),
                            Err(_) => break,
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.core.shutting_down = true,
            }
            self.drain_jobs();
            let now = self.core.clock.now();
            self.tick(now);
            self.maybe_snapshot(now);
            if self.core.shutting_down {
                break;
            }
        }
        // Release blocked event producers before joining them.
        drop(std::mem::replace(&mut self.rx, mpsc::channel().1));
        let clean = self.finish();
        let reply = self.stop_reply.take();
        drop(self);
        if let Some(reply) = reply {
            let _ = reply.send(if clean {
                Ok(Reply::Done)
            } else {
                Err(engine_err(
                    "shutdown_incomplete",
                    "Workers have not finished shutting down. Close Tetituts manually.",
                ))
            });
        }
    }

    /// Tenggat terdekat aktor (tanpa memanggil jam di dalam).
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let c = &self.core;
        let mut d = min_opt(c.pairing.next_deadline(), c.snapshot.next_deadline(now));
        d = min_opt(d, Some(c.last_os_poll.map_or(now, |t| t + OS_PERM_POLL)));
        if c.net.tailscale_auto().is_some() {
            d = min_opt(d, Some(c.ts_next.unwrap_or(now)));
        }
        let mut any_live = false;
        for e in c.peers.values() {
            if let Some(s) = e.pending_since {
                d = min_opt(d, Some(s + PENDING_TTL));
            }
            any_live |= e.live.is_some();
            if self.dial_candidate(e) {
                let at = if e.dial.forced {
                    now
                } else {
                    e.dial.backoff.next_at().unwrap_or(now)
                };
                d = min_opt(d, Some(at));
            }
        }
        if self.pending_fence.is_some() {
            d = min_opt(d, Some(now + Duration::from_millis(10)));
        }
        if !self.fenced && (any_live || self.hooks.lifecycle_busy()) {
            d = min_opt(d, Some(c.last_hook_tick.map_or(now, |t| t + HOOK_TICK)));
        }
        d
    }

    /// Peer yang boleh di-dial (terlepas dari backoff).
    fn dial_candidate(&self, e: &PeerEntry) -> bool {
        if self.fenced || e.dial.hold || e.live.is_some() || e.dial.inflight {
            return false;
        }
        e.dial.forced
            || self.core.net.has_control_route(e.id)
                && self
                    .core
                    .trust
                    .get(&e.id)
                    .is_some_and(|p| p.options.auto_connect)
    }

    fn handle_ev(&mut self, ev: Ev) {
        match ev {
            Ev::Call(call) => self.handle_call(call),
            Ev::CallsClosed => self.core.shutting_down = true,
            Ev::Net(e) => self.handle_net(e),
            Ev::Session(up) => self.handle_session(up),
            Ev::Ctl(e) => self.handle_ctl(e),
            Ev::Os(e) => self.handle_os(e),
            Ev::Wake => {}
        }
    }

    /// Balas `call.reply` dengan hasil `dispatch`. Perintah yang gagal divalidasi tidak
    /// pernah menyentuh kait.
    fn handle_call(&mut self, call: Call) {
        let Call { cmd, reply } = call;
        if cmd == Cmd::AcquireLifecycle {
            self.acquire_lifecycle(reply);
            return;
        }
        if let Cmd::ShutdownLifecycle(epoch) = cmd {
            if self.fenced && self.pending_fence.is_none() && self.epoch == epoch {
                self.core.shutting_down = true;
                self.stop_reply = Some(reply);
                return;
            }
        }
        let result = self.dispatch(cmd);
        let _ = reply.send(result);
    }

    fn lifecycle_busy_reason(&self) -> Option<&'static str> {
        let c = &self.core;
        if c.source_recovering {
            Some("Local input release is still unconfirmed. Wait for capture to recover before continuing.")
        } else if !c.shared_incoming.is_empty() {
            Some("Another device is following this pointer. Turn off “Share one pointer across devices” in Settings before continuing.")
        } else if c
            .holder
            .is_some_and(|id| id != c.id && self.is_shared_peer(id))
        {
            Some("This computer is following another device’s pointer. Turn off “Share one pointer across devices” in Settings before continuing.")
        } else if c.focus != FocusView::Local
            || c.incoming.is_some()
            || !c.outgoing.is_empty()
            || c.broadcast.is_some()
        {
            Some("End the device control or broadcast session before continuing.")
        } else if c.pairing.lifecycle_busy() || c.peers.values().any(|p| p.pending_since.is_some())
        {
            Some("Finish pairing or close the pairing window before continuing.")
        } else if self.hooks.lifecycle_busy() || !c.hook_workers.is_empty() {
            Some("Finish or cancel pending transfers in Files and wait for background work to finish.")
        } else if c.shutting_down {
            Some("The application is shutting down.")
        } else {
            None
        }
    }

    fn acquire_lifecycle(&mut self, reply: api::ReplyTx) {
        // Once every producer finished, drain its final messages before testing idle.
        self.core.hook_workers.retain(|h| !h.is_finished());
        self.drain_jobs();
        if let Some(reason) = self.lifecycle_busy_reason().or(self
            .fenced
            .then_some("Restart or installation is in progress."))
        {
            let _ = reply.send(Err(engine_err("sesi_aktif", reason)));
            return;
        }
        self.epoch += 1;
        self.fenced = true;
        let until = Instant::now() + Duration::from_secs(2);
        let (ack, rx) = mpsc::channel();
        self.ctl_cmd(CtlCmd::Fence {
            epoch: self.epoch,
            until,
            ack,
        });
        self.pending_fence = Some(PendingFence {
            until,
            ack: rx,
            reply,
        });
    }

    fn poll_fence(&mut self) {
        let Some(pending) = &self.pending_fence else {
            return;
        };
        let result = pending.ack.try_recv();
        let in_time = Instant::now() < pending.until;
        if in_time && matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return;
        }
        let pending = self.pending_fence.take().unwrap();
        let reason = self.lifecycle_busy_reason();
        if in_time && result == Ok((self.epoch, true)) && reason.is_none() {
            if pending
                .reply
                .send(Ok(Reply::LifecyclePermit { epoch: self.epoch }))
            {
                return;
            }
        } else {
            let _ = pending.reply.send(Err(engine_err(
                "sesi_aktif",
                reason.unwrap_or(
                    "Device control is busy or the engine did not confirm idle in time.",
                ),
            )));
        }
        // Dropping a timed-out caller must also restore admission.
        self.unfence();
    }

    fn unfence(&mut self) {
        self.ctl_cmd(CtlCmd::Unfence(self.epoch));
        self.fenced = false;
        if std::mem::take(&mut self.deferred_monitors) {
            self.handle_os(OsEvent::MonitorsChanged);
        }
    }

    /// Satu `EngineCommand` -> satu metode `cmd_*` -> `Reply`. Pemetaan tetap
    /// (dokumen desain, tabel perintah). Kait (`SharingHooks::on_command`) dipanggil
    /// di dalam metode yang berhak (lihat [`Engine::forward_to_hooks`]).
    fn dispatch(&mut self, cmd: Cmd) -> Result<Reply, EngineError> {
        if self.fenced
            && !matches!(
                cmd,
                Cmd::ReleaseLifecycle(_)
                    | Cmd::Shutdown
                    | Cmd::ShutdownLifecycle(_)
                    | Cmd::TakeOver
                    | Cmd::Focus(api::FocusTarget::Local)
                    | Cmd::BroadcastStop
                    | Cmd::GetLayout
            )
        {
            return Err(engine_err(
                "sesi_aktif",
                "Restart or installation is in progress.",
            ));
        }
        match cmd {
            Cmd::ReleaseLifecycle(epoch)
                if self.fenced && self.epoch == epoch && self.pending_fence.is_none() =>
            {
                self.unfence();
                Ok(Reply::Done)
            }
            Cmd::ReleaseLifecycle(_) | Cmd::AcquireLifecycle | Cmd::ShutdownLifecycle(_) => Err(
                engine_err("sesi_aktif", "Lifecycle permission is unavailable."),
            ),
            Cmd::SetListening(on) => self.cmd_set_listening(on),
            Cmd::OpenPairing => self.cmd_open_pairing(),
            Cmd::ClosePairing => self.cmd_close_pairing(),
            Cmd::PairWith { endpoint } => self.cmd_pair_with(endpoint),
            Cmd::ConfirmPairing {
                attempt,
                accept,
                perms,
                make_controller,
            } => self.cmd_confirm_pairing(attempt, accept, perms, make_controller),
            Cmd::Connect { peer } => self.cmd_connect(peer),
            Cmd::Disconnect { peer } => self.cmd_disconnect(peer),
            Cmd::Forget { peer } => self.cmd_forget(peer),
            Cmd::SetPerms { peer, perms } => self.cmd_set_perms(peer, perms),
            Cmd::SetPeerOptions {
                peer,
                auto_connect,
                swap_ctrl_cmd,
            } => self.cmd_set_peer_options(peer, auto_connect, swap_ctrl_cmd),
            Cmd::SetController(on) => self.cmd_set_controller(on),
            Cmd::GetLayout => self.cmd_get_layout(),
            Cmd::PreviewLayout { req, doc } => self.cmd_preview_layout(req, doc),
            Cmd::ApplyLayout(doc) => self.cmd_apply_layout(doc),
            Cmd::ApplyLayoutIfCurrent {
                base,
                base_detected,
                doc,
            } => {
                if base != self.core.layout
                    || base_detected.is_some_and(|seen| seen != self.layout_view(&base).detected)
                {
                    return Err(engine_err(
                        "layout_conflict",
                        "The layout changed while you were editing. Review the latest layout before applying your draft.",
                    ));
                }
                self.cmd_apply_layout(doc)
            }
            Cmd::Identify => self.cmd_identify(),
            Cmd::Focus(target) => self.cmd_focus(target),
            Cmd::TakeOver => self.cmd_take_over(),
            Cmd::BroadcastStart { members, mode } => self.cmd_broadcast_start(members, mode),
            Cmd::BroadcastStop => self.cmd_broadcast_stop(),
            Cmd::BrowseLan(on) => self.cmd_browse_lan(on),
            Cmd::BrowseBle(on) => self.cmd_browse_ble(on),
            Cmd::ProbeTailscale => self.cmd_probe_tailscale(),
            Cmd::Diagnose { endpoint } => self.cmd_diagnose(endpoint),
            Cmd::UpdateSettings(settings) => self.cmd_update_settings(settings),
            Cmd::Shutdown => self.cmd_shutdown(),
            // Subsistem berbagi: hanya validasi dasar di engine, selebihnya kait.
            sharing @ (Cmd::ClipboardSend { .. }
            | Cmd::ClipboardPause(_)
            | Cmd::SendFiles { .. }
            | Cmd::AnswerTransfer { .. }
            | Cmd::ResolveTransfer { .. }
            | Cmd::CancelTransfer { .. }) => self.cmd_sharing(sharing),
        }
    }

    // ---- bantuan kecil ----

    fn now(&self) -> Instant {
        self.core.clock.now()
    }

    fn dirty(&mut self) {
        self.core.snapshot.mark();
    }

    fn notice(&self, code: &'static str, message: impl Into<String>) {
        let _ = self.core.out.send(EngineEvent::Notice {
            code,
            message: message.into(),
        });
    }

    fn ctl_cmd(&self, cmd: CtlCmd) {
        let _ = self.core.ctl.handle().controller(cmd);
    }

    fn tgt_cmd(&self, cmd: TgtCmd) {
        let _ = self.core.ctl.handle().target(cmd);
    }

    fn require_peer(&self, peer: &DeviceId) -> Result<TrustedPeer, EngineError> {
        self.core.trust.get(peer).ok_or_else(|| {
            engine_err(
                api::codes::UNKNOWN_PEER,
                "This device is unknown or has been forgotten.",
            )
        })
    }

    fn require_live(&self, peer: &DeviceId) -> Result<(), EngineError> {
        self.require_peer(peer)?;
        let up = self
            .core
            .peers
            .get(peer)
            .and_then(|e| e.live.as_ref())
            .is_some_and(|l| l.exposed);
        if up {
            Ok(())
        } else {
            Err(engine_err(err::OFFLINE, "The device is not connected."))
        }
    }

    fn require_controller(&self) -> Result<(), EngineError> {
        if self.core.settings.controller {
            Ok(())
        } else {
            Err(engine_err(
                api::codes::NOT_CONTROLLER,
                "This device is not a controller.",
            ))
        }
    }

    fn unix_secs(&self) -> u64 {
        self.core.clock.unix_ms() / 1000
    }

    /// Peer terbuka (sesi hidup + `Hello` ada), urutan id.
    fn open_peers(&self) -> Vec<(DeviceId, HelloInfo)> {
        self.core
            .peers
            .iter()
            .filter_map(|(id, e)| {
                e.live.as_ref().filter(|l| l.exposed)?;
                Some((*id, e.last_hello.clone()?))
            })
            .collect()
    }

    fn local_caps(&self) -> Caps {
        let c = &self.core;
        let (sink, source) = (c.ctl.sink_caps(), c.ctl.source_caps());
        let mut caps = compute_caps(
            sink,
            source,
            c.clipboard.caps(),
            c.sharing && !c.settings.receive_dir.as_os_str().is_empty(),
        );
        // Tanpa izin capture host ini tidak bisa mengikuti, dan pointer yang
        // diserahkan ke sini tidak bisa didorong keluar lagi (tepi dinilai router
        // pemegang, yang butuh sumber berjalan): jangan mengaku peer bersama.
        // Izin kembali -> cap berubah -> sesi tersambung ulang (`poll_os`).
        // ponytail: hanya kegagalan izin; sumber yang mati karena sebab lain
        // tetap mengiklankan cap (kembali lewat chord/baki). Lacak "sumber
        // berjalan" bila itu ternyata terjadi di lapangan.
        if shared_pointer_cap(c.settings.shared_pointer, sink, source) && !c.source_perm_lost {
            caps |= Caps::SHARED_POINTER;
        }
        caps
    }

    /// Peer ikut mode pointer bersama: setelan sendiri masih hidup, cap
    /// ternegosiasi di sesi INI (yang kita kirim dan yang ia kirim) serta izin
    /// kendali dua arah.
    fn is_shared_peer(&self, peer: DeviceId) -> bool {
        if !shared_mode(&self.core.settings) {
            return false;
        }
        let Some(e) = self.core.peers.get(&peer) else {
            return false;
        };
        let (Some(live), Some(h)) = (e.live.as_ref(), e.last_hello.as_ref()) else {
            return false;
        };
        (live.sent_caps & h.caps).contains(Caps::SHARED_POINTER)
            && h.perms.control
            && self.core.trust.get(&peer).is_some_and(|t| t.perms.control)
    }

    /// `Hello` kita untuk `peer`; `caps()` clipboard dibaca ULANG tiap sesi (K30-43).
    fn hello_info(&self, peer: DeviceId) -> HelloInfo {
        let c = &self.core;
        let perms = c.trust.get(&peer).map(|t| t.perms).unwrap_or_default();
        let label = c
            .settings
            .receive_dir
            .file_name()
            .map(|n| clamp_bytes(&n.to_string_lossy(), MAX_LABEL_BYTES))
            .unwrap_or_default();
        HelloInfo {
            name: clamp_bytes(&c.settings.name, MAX_NAME_BYTES),
            os: c.os,
            caps: self.local_caps(),
            controller: c.settings.controller,
            monitors: c.local_monitors.clone(),
            perms,
            receive_label: label,
        }
    }

    /// Simpan `peers.json` (alamat dari `RouteBook` disalin ke `TrustStore` dulu).
    fn persist_peers(&mut self) -> io::Result<()> {
        let ids: Vec<DeviceId> = self.core.trust.snapshot().keys().copied().collect();
        for id in ids {
            let addrs = self.core.net.persisted_addresses(id);
            if self.core.trust.get(&id).map(|p| p.addresses) != Some(addrs.clone()) {
                let _ = self.core.trust.update(&id, |p| p.addresses = addrs);
            }
        }
        self.core.store.save_peers(&self.core.trust.to_records())
    }

    fn trusted_id8(&self) -> BTreeMap<String, DeviceId> {
        self.core
            .trust
            .snapshot()
            .keys()
            .map(|id| (crate::discovery::id8_of(id), *id))
            .collect()
    }

    fn entry_mut(&mut self, peer: DeviceId) -> &mut PeerEntry {
        let cfg = self.core.backoff_cfg;
        self.core
            .peers
            .entry(peer)
            .or_insert_with(|| new_entry(peer, cfg))
    }

    // ---- tata letak ----

    fn layout_inputs(&self) -> (BTreeSet<DeviceId>, BTreeMap<DeviceId, Vec<MonitorInfo>>) {
        let mut online = BTreeSet::new();
        let mut detected = BTreeMap::new();
        detected.insert(self.core.id, self.core.local_monitors.clone());
        for (id, h) in self.open_peers() {
            online.insert(id);
            detected.insert(id, h.monitors);
        }
        (online, detected)
    }

    fn layout_view(&self, doc: &LayoutDoc) -> LayoutView {
        let (online, detected) = self.layout_inputs();
        let (geometry, conflicts) = doc.to_geometry(self.core.id, &online, &detected);
        let routes = route_views(&geometry, self.core.id);
        let mut det = vec![DetectedMonitors {
            device: DeviceRef::SelfDevice,
            monitors: self.core.local_monitors.clone(),
        }];
        for (id, m) in detected.iter().filter(|(id, _)| **id != self.core.id) {
            det.push(DetectedMonitors {
                device: DeviceRef::Peer(*id),
                monitors: m.clone(),
            });
        }
        LayoutView {
            doc: doc.clone(),
            detected: det,
            routes,
            conflicts,
        }
    }

    /// Kirim geometri terbaru ke thread pengendali (`RouterIn::LayoutApplied`).
    fn push_layout(&mut self) {
        let (online, mut detected) = self.layout_inputs();
        let (geometry, _) = self
            .core
            .layout
            .to_geometry(self.core.id, &online, &detected);
        detected.remove(&self.core.id);
        self.ctl_cmd(CtlCmd::LayoutApplied {
            geometry,
            local_monitors: self.core.local_monitors.clone(),
            peer_monitors: detected,
        });
    }

    fn is_layout_sync_peer(&self, peer: DeviceId) -> bool {
        let Some(e) = self.core.peers.get(&peer) else {
            return false;
        };
        let exposed = e.live.as_ref().is_some_and(|l| l.exposed);
        let Some(h) = e.last_hello.as_ref() else {
            return false;
        };
        let has_cap = h.caps.contains(Caps::LAYOUT_SYNC);
        let ctrl_perm = self
            .core
            .trust
            .get(&peer)
            .is_some_and(|tp| tp.perms.control)
            || h.perms.control;
        exposed && has_cap && ctrl_perm
    }

    fn send_layout_sync_to(&mut self, peer: DeviceId) {
        if !self.is_layout_sync_peer(peer) {
            return;
        }
        let rank = layout_sync::layout_rank(&self.core.layout, self.core.id);
        if rank.tier == 0 {
            return;
        }
        let already_sent = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .is_some_and(|l| l.layout_sent == Some(rank));
        if already_sent {
            return;
        }
        let msg = layout_sync::to_wire(&self.core.layout, self.core.id);
        let sent_ok = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .is_some_and(|l| l.mux.send_msg(msg).is_ok());
        if sent_ok {
            if let Some(live) = self.core.peers.get_mut(&peer).and_then(|e| e.live.as_mut()) {
                live.layout_sent = Some(rank);
            }
        }
    }

    fn broadcast_layout_sync(&mut self, exclude: Option<DeviceId>) {
        let peers: Vec<DeviceId> = self.core.peers.keys().copied().collect();
        for id in peers {
            if exclude == Some(id) {
                continue;
            }
            self.send_layout_sync_to(id);
        }
    }

    fn reconcile_layout(&mut self, broadcast: bool) -> bool {
        let (online, detected) = self.layout_inputs();
        if online.is_empty() && self.core.layout.devices.is_empty() {
            return false;
        }
        let Some(mut next) =
            layout_sync::smart_reconcile(&self.core.layout, self.core.id, &online, &detected)
        else {
            return false;
        };
        let now_ms = self.core.clock.unix_ms();
        let had_manual_devices = !self.core.layout.devices.is_empty()
            && !self.core.layout.sync.as_ref().is_some_and(|s| s.auto);
        // Pemulihan otomatis tata letak MANUAL (tier 3) bukan suntingan pengguna:
        // revisi tetap, hanya `updated_at_ms` yang maju, supaya suntingan sengaja
        // di perangkat lain (revisi + 1) selalu menang atas berapa pun pemulihan.
        let (revision, updated_at_ms) = match &self.core.layout.sync {
            Some(s) if had_manual_devices && s.revision > 0 => {
                (s.revision, now_ms.max(s.updated_at_ms.saturating_add(1)))
            }
            s => (
                s.as_ref()
                    .map_or(1, |s| s.revision.saturating_add(1).max(1)),
                now_ms,
            ),
        };
        next.sync = Some(LayoutSyncMeta {
            revision,
            updated_at_ms,
            origin: self.core.id,
            auto: !had_manual_devices,
        });
        if self.core.store.save_layout(&next).is_err() {
            self.notice(notice::STORE_FAILED, "Could not save the layout.");
        }
        self.core.layout = next;
        self.push_layout();
        self.dirty();
        if broadcast {
            self.broadcast_layout_sync(None);
        }
        true
    }

    fn push_peer_params(&mut self, peer: DeviceId) {
        let Some(e) = self.core.peers.get(&peer) else {
            return;
        };
        let (Some(live), Some(h)) = (e.live.as_ref().filter(|l| l.exposed), e.last_hello.as_ref())
        else {
            return;
        };
        let Some(tp) = self.core.trust.get(&peer) else {
            return;
        };
        let cmd = CtlCmd::PeerParams {
            peer,
            gen: live.gen,
            pointer_absolute: h.caps.contains(Caps::POINTER_ABSOLUTE),
            swap_ctrl_cmd: tp.options.swap_ctrl_cmd,
            broadcast_approved: h.perms.broadcast && h.perms.control,
            monitors: h.monitors.clone(),
            shared: self.is_shared_peer(peer),
        };
        self.ctl_cmd(cmd);
    }

    // ---- perintah (satu metode per perintah; urutan rinci di dokumen desain) ----

    fn cmd_set_listening(&mut self, on: bool) -> Result<Reply, EngineError> {
        let mut s = self.core.settings.clone();
        if on && s.listening {
            self.apply_listening()?;
            self.dirty();
            return Ok(Reply::Done);
        }
        s.listening = on;
        self.apply_settings(s)?;
        Ok(Reply::Done)
    }

    fn cmd_open_pairing(&mut self) -> Result<Reply, EngineError> {
        if !self.core.settings.listening || self.core.net.listening_port().is_none() {
            return Err(invalid(
                "Enable incoming connections before allowing pairing.",
            ));
        }
        let now = self.now();
        self.core.pairing.open(now)?;
        // Jaring pengaman K30-16: gerbang transport selalu bertenggat sama dengan jendela.
        if !self.core.gate.is_open() {
            let unix = self.core.clock.unix_ms();
            if let Some(until) = self.core.pairing.view(now, unix).open_until {
                let left = Duration::from_millis(until.saturating_sub(unix));
                self.core.gate.open_until(Instant::now() + left);
            }
        }
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_close_pairing(&mut self) -> Result<Reply, EngineError> {
        let now = self.now();
        let outs = self.core.pairing.close(now);
        self.apply_pairing(outs);
        self.core.gate.close();
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_pair_with(&mut self, endpoint: api::Endpoint) -> Result<Reply, EngineError> {
        let target = match &endpoint {
            api::Endpoint::Ip(s) => Some(
                RouteTarget::parse_input(s, api::DEFAULT_PORT)
                    .map_err(|e| invalid(e.to_string()))?,
            ),
            api::Endpoint::Ble(_) => None,
        };
        let now = self.now();
        let attempt = self.core.pairing.next_attempt();
        self.core.pairing.expect_outbound(attempt, now)?;
        if let Err(e) = self.core.net.start_pair_outbound(&endpoint, attempt) {
            // Lepas penantian lewat jalur normal, tanpa `PairingResult` ke UI (perintah sendiri gagal).
            let outs = self.core.pairing.on_net(
                PairNetEvent::OutboundFailed {
                    attempt,
                    error: DialError {
                        kind: io::ErrorKind::Other,
                        unknown_ca: false,
                        duplicate: false,
                        detail: e.code.clone(),
                    },
                },
                now,
            );
            let outs = outs
                .into_iter()
                .filter(|o| !matches!(o, PairingOut::Result { .. }))
                .collect();
            self.apply_pairing(outs);
            return Err(e);
        }
        if let Some(t) = target {
            self.core.pair_targets.insert(attempt, t);
        }
        self.dirty();
        Ok(Reply::Attempt { attempt })
    }

    fn cmd_confirm_pairing(
        &mut self,
        attempt: u64,
        accept: bool,
        perms: crate::proto::Perms,
        make_controller: bool,
    ) -> Result<Reply, EngineError> {
        let now = self.now();
        // Alamat Manual ke-9 ditolak, bukan mengusir yang lama: pairing
        // dibatalkan lewat jalur penolakan biasa lalu perintah ini gagal.
        let full = accept
            && match (
                self.core.pair_peers.get(&attempt),
                self.core.pair_targets.get(&attempt),
            ) {
                (Some(peer), Some(target)) => {
                    manual_full(&self.core.net.persisted_addresses(*peer), target)
                }
                _ => false,
            };
        if full {
            let outs = self
                .core
                .pairing
                .confirm(attempt, false, perms, false, now)?;
            self.apply_pairing(outs);
            return Err(engine_err(
                err::MANUAL_FULL,
                "This device already has 8 manual addresses. Remove one before adding another.",
            ));
        }
        let outs = self
            .core
            .pairing
            .confirm(attempt, accept, perms, make_controller, now)?;
        self.apply_pairing(outs);
        Ok(Reply::Done)
    }

    fn cmd_connect(&mut self, peer: DeviceId) -> Result<Reply, EngineError> {
        self.require_peer(&peer)?;
        let e = self.entry_mut(peer);
        if e.live.is_none() {
            e.dial.hold = false;
            e.dial.forced = true;
            e.dial.backoff.reset();
        }
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_disconnect(&mut self, peer: DeviceId) -> Result<Reply, EngineError> {
        self.require_peer(&peer)?;
        let e = self.entry_mut(peer);
        e.dial.hold = true;
        e.dial.forced = false;
        self.end_session(peer, Some(ByeReason::Shutdown), CloseWhy::Local);
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_forget(&mut self, peer: DeviceId) -> Result<Reply, EngineError> {
        self.require_peer(&peer)?;
        let remaining: Vec<api::PeerRecord> = self
            .core
            .trust
            .to_records()
            .into_iter()
            .filter(|r| r.id != peer)
            .collect();
        self.core
            .store
            .save_peers(&remaining)
            .map_err(|e| storage_err(&e))?;
        // T5: kait membatalkan transfer + melepas clipboard sebelum keadaan peer dibuang.
        self.forward_to_hooks(&Cmd::Forget { peer });
        self.core.trust.remove(&peer);
        self.remove_peer_state(peer, ByeReason::Revoked);
        Ok(Reply::Done)
    }

    /// Cabut seluruh state hidup peer yang kepercayaannya sudah dihapus: lease
    /// berakhir `Revoked`, sesi ditutup dengan `Bye`, rute dan entri dibuang.
    fn remove_peer_state(&mut self, peer: DeviceId, bye: ByeReason) {
        self.tgt_cmd(TgtCmd::EndPeer {
            peer,
            why: EndReason::Revoked,
        });
        self.end_session(peer, Some(bye), CloseWhy::Local);
        self.core.net.forget(peer);
        self.core.peers.remove(&peer);
        self.core.outgoing.remove(&peer);
        self.maybe_clear_target_roster();
        self.core.peers_dirty = true;
        self.push_layout();
        self.dirty();
    }

    fn cmd_set_perms(
        &mut self,
        peer: DeviceId,
        perms: crate::proto::Perms,
    ) -> Result<Reply, EngineError> {
        let old = self.require_peer(&peer)?.perms;
        self.core
            .trust
            .update(&peer, |p| p.perms = perms)
            .map_err(|e| storage_err(&e))?;
        if let Err(e) = self.persist_peers() {
            let _ = self.core.trust.update(&peer, |p| p.perms = old);
            return Err(storage_err(&e));
        }
        if let Some(live) = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .filter(|l| l.exposed)
        {
            let _ = live.mux.send_msg(Message::PermsChanged { perms });
        }
        let broadcast_lease = matches!(
            self.core.incoming,
            Some((p, _, LeasePurpose::Broadcast { .. })) if p == peer
        );
        if (old.control && !perms.control) || (old.broadcast && !perms.broadcast && broadcast_lease)
        {
            self.tgt_cmd(TgtCmd::EndPeer {
                peer,
                why: EndReason::Revoked,
            });
        }
        // `perms.control` saya ikut menentukan `shared` peer ini.
        self.push_peer_params(peer);
        // T5: kait membaca ulang izin (peer tersambung maupun terputus).
        self.forward_to_hooks(&Cmd::SetPerms { peer, perms });
        if !old.control && perms.control && !self.reconcile_layout(true) {
            self.send_layout_sync_to(peer);
        }
        // Roster tujuan memuat `files_receive` hub dari izin ini.
        self.core.peers_dirty = true;
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_set_peer_options(
        &mut self,
        peer: DeviceId,
        auto_connect: bool,
        swap_ctrl_cmd: bool,
    ) -> Result<Reply, EngineError> {
        let old = self.require_peer(&peer)?.options;
        let new = PeerOptions {
            auto_connect,
            swap_ctrl_cmd,
        };
        // Pilihan pengguna menang atas bawaan `swap_ctrl_cmd` yang masih menunggu `Hello`.
        self.core.swap_default.remove(&peer);
        self.core
            .trust
            .update(&peer, |p| p.options = new)
            .map_err(|e| storage_err(&e))?;
        if let Err(e) = self.persist_peers() {
            let _ = self.core.trust.update(&peer, |p| p.options = old);
            return Err(storage_err(&e));
        }
        if auto_connect && !old.auto_connect {
            let e = self.entry_mut(peer);
            e.dial.hold = false;
            e.dial.backoff.reset();
        }
        self.push_peer_params(peer);
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_set_controller(&mut self, on: bool) -> Result<Reply, EngineError> {
        let mut s = self.core.settings.clone();
        s.controller = on;
        self.apply_settings(s)?;
        Ok(Reply::Done)
    }

    fn cmd_get_layout(&mut self) -> Result<Reply, EngineError> {
        let v = self.layout_view(&self.core.layout);
        Ok(Reply::Layout {
            doc: v.doc,
            detected: v.detected,
            routes: v.routes,
            conflicts: v.conflicts,
        })
    }

    fn cmd_preview_layout(&mut self, req: u64, doc: LayoutDoc) -> Result<Reply, EngineError> {
        let v = self.layout_view(&doc);
        let _ = self.core.out.send(EngineEvent::LayoutPreview {
            req,
            routes: v.routes,
            conflicts: v.conflicts,
        });
        Ok(Reply::Done)
    }

    fn cmd_apply_layout(&mut self, mut doc: LayoutDoc) -> Result<Reply, EngineError> {
        let prev_rev = self.core.layout.sync.as_ref().map_or(0, |s| s.revision);
        let doc_rev = doc.sync.as_ref().map_or(0, |s| s.revision);
        doc.sync = Some(LayoutSyncMeta {
            revision: prev_rev.max(doc_rev).saturating_add(1),
            updated_at_ms: self.core.clock.unix_ms(),
            origin: self.core.id,
            auto: false,
        });
        self.core
            .store
            .save_layout(&doc)
            .map_err(|e| storage_err(&e))?;
        self.core.layout = doc;
        self.push_layout();
        self.broadcast_layout_sync(None);
        self.dirty();
        let v = self.layout_view(&self.core.layout);
        Ok(Reply::Layout {
            doc: v.doc,
            detected: v.detected,
            routes: v.routes,
            conflicts: v.conflicts,
        })
    }

    fn cmd_identify(&mut self) -> Result<Reply, EngineError> {
        let open = self.open_peers();
        let counts: Vec<(DeviceId, usize)> =
            open.iter().map(|(id, h)| (*id, h.monitors.len())).collect();
        let (mine, per, total) = identify_plan(self.core.local_monitors.len(), &counts);
        self.notice(notice::IDENTIFY, identify_text(IDENTIFY_SECS, &mine));
        for (id, labels) in per {
            if labels.is_empty() {
                continue;
            }
            if let Some(live) = self
                .core
                .peers
                .get(&id)
                .and_then(|e| e.live.as_ref())
                .filter(|l| l.exposed)
            {
                let _ = live.mux.send_msg(Message::Identify {
                    secs: IDENTIFY_SECS,
                    labels,
                });
            }
        }
        Ok(Reply::Count { count: total })
    }

    fn cmd_focus(&mut self, target: api::FocusTarget) -> Result<Reply, EngineError> {
        // Pointer bersama: non-pengendali pun boleh menarik fokus kembali ke lokal.
        if !(shared_mode(&self.core.settings) && matches!(target, api::FocusTarget::Local)) {
            self.require_controller()?;
        }
        if let api::FocusTarget::Peer(p) = &target {
            self.require_peer(p)?;
        }
        self.ctl_cmd(CtlCmd::Focus(target));
        Ok(Reply::Done)
    }

    fn cmd_take_over(&mut self) -> Result<Reply, EngineError> {
        self.core.takeover_until = Some(self.now() + self.core.env_takeover_pause);
        self.tgt_cmd(TgtCmd::End {
            why: EndReason::Takeover,
        });
        Ok(Reply::Done)
    }

    fn cmd_broadcast_start(
        &mut self,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    ) -> Result<Reply, EngineError> {
        self.require_controller()?;
        if members.is_empty() {
            return Err(invalid("Select at least one device to start Broadcast."));
        }
        for (p, _) in &members {
            self.require_peer(p)?;
        }
        self.ctl_cmd(CtlCmd::BroadcastStart { members, mode });
        Ok(Reply::Done)
    }

    fn cmd_broadcast_stop(&mut self) -> Result<Reply, EngineError> {
        self.ctl_cmd(CtlCmd::BroadcastStop);
        Ok(Reply::Done)
    }

    fn cmd_browse_lan(&mut self, on: bool) -> Result<Reply, EngineError> {
        self.core
            .net
            .browse_lan(on || self.core.net.background_lan())?;
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_browse_ble(&mut self, on: bool) -> Result<Reply, EngineError> {
        self.core.net.browse_ble(on)?;
        self.dirty();
        Ok(Reply::Done)
    }

    fn cmd_probe_tailscale(&mut self) -> Result<Reply, EngineError> {
        self.core.net.probe_tailscale();
        Ok(Reply::Done)
    }

    fn cmd_diagnose(&mut self, endpoint: String) -> Result<Reply, EngineError> {
        if endpoint.trim().is_empty() {
            return Err(invalid("Enter an address to check the connection."));
        }
        // Diteruskan apa adanya: `Diagnosis.endpoint` memantulkan string yang sama.
        self.core.net.diagnose(endpoint);
        Ok(Reply::Done)
    }

    fn cmd_update_settings(&mut self, settings: Settings) -> Result<Reply, EngineError> {
        let previous = self.core.settings.clone();
        let listener_error = match self.apply_settings(settings) {
            Err(e) if e.code == err::LISTEN => Some(e),
            result => {
                result?;
                None
            }
        };
        if previous != self.core.settings {
            self.forward_to_hooks(&Cmd::UpdateSettings(self.core.settings.clone()));
        }
        if let Some(error) = listener_error {
            self.notice(notice::LISTEN_FAILED, error.message);
        }
        // Revisi ditetapkan saat perubahan diterapkan, bukan saat snapshot berikutnya dibangun:
        // UI menahan nilai hasil Simpan sampai snapshot mencapai revisi ini.
        Ok(Reply::Settings {
            settings_rev: self.settings_rev(),
        })
    }

    /// Revisi pengaturan efektif; naik sekali untuk setiap perubahan `core.settings`.
    fn settings_rev(&mut self) -> u64 {
        let (rev, seen) = &mut self.core.settings_rev;
        if seen.as_ref() != Some(&self.core.settings) {
            *rev += 1;
            *seen = Some(self.core.settings.clone());
        }
        *rev
    }

    fn cmd_shutdown(&mut self) -> Result<Reply, EngineError> {
        self.core.shutting_down = true;
        Ok(Reply::Done)
    }

    fn cmd_sharing(&mut self, cmd: Cmd) -> Result<Reply, EngineError> {
        match &cmd {
            Cmd::ClipboardSend { peer } => {
                self.require_controller()?;
                self.require_live(peer)?;
            }
            Cmd::ClipboardPause(on) => {
                let mut s = self.core.settings.clone();
                s.clipboard_paused = *on;
                self.apply_settings(s)?;
            }
            Cmd::SendFiles { peer, paths } => {
                if paths.is_empty() {
                    return Err(invalid("There are no files to send."));
                }
                // T4: peer yang hanya ada di roster hub = zona drop B -> C lewat hub.
                if !self.core.roster.iter().any(|r| r.id == *peer) {
                    self.require_live(peer)?;
                }
            }
            Cmd::AnswerTransfer { .. }
            | Cmd::ResolveTransfer { .. }
            | Cmd::CancelTransfer { .. } => {}
            _ => return Err(invalid("This is not a sharing command.")),
        }
        let offer = self.forward_to_hooks(&cmd);
        match cmd {
            Cmd::SendFiles { .. } => match offer {
                Some(offer) => Ok(Reply::Offer { offer }),
                None => Err(engine_err(
                    api::codes::NOT_AVAILABLE,
                    "File transfer is unavailable or was declined.",
                )),
            },
            _ => Ok(Reply::Done),
        }
    }

    /// Panggil `SharingHooks::on_command(&cmd)` dengan `HostView` baru. Mengembalikan
    /// offer pertama yang di-emit kait selama panggilan (untuk `SendFiles`).
    fn forward_to_hooks(&mut self, cmd: &Cmd) -> Option<OfferId> {
        self.call_hooks(|h, cx| h.on_command(cx, cmd))
    }

    /// Jalankan satu panggilan kait dengan `HookCtx` nyata; offer pertama yang di-emit
    /// dikembalikan.
    fn call_hooks(
        &mut self,
        f: impl FnOnce(&mut dyn SharingHooks, &mut HookCtx<'_>),
    ) -> Option<OfferId> {
        let mut host = HostView {
            core: &mut self.core,
            first_offer: None,
        };
        let mut cx = HookCtx::new(&mut host);
        f(&mut *self.hooks, &mut cx);
        host.first_offer
    }

    fn drain_jobs(&mut self) {
        while let Ok(job) = self.core.jobs_rx.try_recv() {
            self.call_hooks(|h, cx| h.on_job(cx, job));
        }
    }

    // ---- pengaturan ----

    /// Validasi, simpan, lalu terapkan efek samping perubahan `Settings`. Gagal simpan =
    /// tidak ada perubahan. Galat pengikatan pendengar dikembalikan SETELAH pengaturan tersimpan.
    fn apply_settings(&mut self, new: Settings) -> Result<(), EngineError> {
        validate_settings(&new)?;
        let mut new = new;
        new.version = api::SETTINGS_VERSION;
        if new == self.core.settings {
            return Ok(());
        }
        self.core
            .store
            .save_settings(&new)
            .map_err(|e| storage_err(&e))?;
        self.apply_committed_settings(new)
    }

    fn apply_committed_settings(&mut self, new: Settings) -> Result<(), EngineError> {
        let old = std::mem::replace(&mut self.core.settings, new.clone());
        if new.name != old.name {
            self.core.pairing.set_name(new.name.clone());
            let advert = advert_name(&new.name, &self.core.cfg.profile);
            self.core.net.set_advert_name(advert);
        }
        let mut result = Ok(());
        if new.listening != old.listening || new.port != old.port {
            result = self.apply_listening();
        }
        if shared_mode(&new) != shared_mode(&old) {
            self.ctl_cmd(CtlCmd::SetShared(shared_mode(&new)));
            if !shared_mode(&new) {
                // Dimatikan: lepas segera (keyakinan sudah mati, jadi ini bukan
                // klaim); perubahan caps menyambung ulang sesi.
                self.ctl_cmd(CtlCmd::ReturnLocal);
                // Pemegang yang mematikan: pengikutnya dilepas sekarang juga, bukan
                // baru saat sesi tersambung ulang (polling caps, sampai 2 s).
                self.tgt_cmd(TgtCmd::EndShared {
                    ack: mpsc::channel().0,
                });
            }
        }
        if shared_only(&new) != shared_only(&old) {
            self.ctl_cmd(CtlCmd::SharedOnly(shared_only(&new)));
        }
        if source_runs(&new) != source_runs(&old) {
            self.ctl_cmd(CtlCmd::SetController(source_runs(&new)));
            if source_runs(&new) {
                self.push_layout();
            }
        }
        if old.controller && !new.controller {
            self.maybe_clear_target_roster();
        }
        // Roster tujuan memuat nama hub dan label folder terima hub (`sync_rosters`); ia
        // hanya mengirim bila daftar berubah, jadi menandai kotor tiap perubahan itu murah.
        self.core.peers_dirty = true;
        if new.chord != old.chord {
            self.ctl_cmd(CtlCmd::SetChord(new.chord.clone()));
        }
        self.dirty();
        result
    }

    fn apply_listening(&mut self) -> Result<(), EngineError> {
        let (on, port) = (self.core.settings.listening, self.core.settings.port);
        if !on {
            let _ = self.core.net.set_listening(false, port);
            let now = self.now();
            let outs = self.core.pairing.close(now);
            self.apply_pairing(outs);
            self.core.gate.close();
            return Ok(());
        }
        match self.core.net.set_listening(true, port) {
            Ok(_) => {
                self.core.net.refresh_local_addresses();
                Ok(())
            }
            Err(e) => Err(engine_err(
                err::LISTEN,
                format!(
                    "Could not listen on port {port} ({:?}). Free the port and retry the listener, or choose another port in Settings.",
                    e.kind(),
                ),
            )),
        }
    }

    // ---- pairing ----

    /// Terapkan keluaran `PairingFlow` secara berurutan.
    fn apply_pairing(&mut self, outs: Vec<PairingOut>) {
        let now = self.now();
        let mut save_failed: Option<u64> = None;
        for out in outs {
            match out {
                PairingOut::Prompt {
                    attempt,
                    name,
                    code,
                    fingerprint,
                    initiator,
                } => {
                    if let Ok(id) = api::hexid::decode::<32>(&fingerprint) {
                        self.core.pair_peers.insert(attempt, id);
                    }
                    let _ = self.core.out.send(EngineEvent::PairingPrompt {
                        attempt,
                        name,
                        code,
                        fingerprint,
                        initiator,
                    });
                }
                PairingOut::Paired(p) => {
                    let attempt = p.attempt;
                    if !p.initiator {
                        self.core.gate.close();
                    }
                    if self.store_paired(p, now).is_err() {
                        save_failed = Some(attempt);
                    }
                }
                PairingOut::Result {
                    attempt,
                    ok,
                    peer,
                    why,
                } => {
                    self.core.pair_peers.remove(&attempt);
                    self.core.pair_targets.remove(&attempt);
                    let (ok, why) = if ok && save_failed == Some(attempt) {
                        (false, Some(notice::STORE_FAILED.to_string()))
                    } else {
                        (ok, why)
                    };
                    let _ = self.core.out.send(EngineEvent::PairingResult {
                        attempt,
                        ok,
                        peer,
                        why,
                    });
                }
                PairingOut::WindowClosed(_) => {
                    self.core.gate.close();
                    self.dirty();
                }
                PairingOut::Dirty => self.dirty(),
            }
        }
        self.dirty();
    }

    /// Simpan hasil pairing: entri kepercayaan + izin + peran + (pemrakarsa) alamat,
    /// Publikasikan trust hanya setelah store menyimpan peers, serta peran controller
    /// dalam transaksi yang sama bila peran berubah.
    fn store_paired(&mut self, p: PairedPeer, now: Instant) -> Result<(), EngineError> {
        let id = p.paired.fingerprint;
        if id == self.core.id {
            return Err(invalid("You cannot pair this device with itself."));
        }
        let mut tp = TrustedPeer::new(
            p.paired.peer_cert.clone(),
            clamp_bytes(&p.paired.name, MAX_NAME_BYTES),
            p.perms,
        )
        .map_err(|e| invalid(format!("Invalid certificate: {:?}", e.kind())))?;
        if tp.id != id {
            return Err(invalid("The fingerprint does not match the certificate."));
        }
        tp.pending = p.paired.pending;
        tp.added_at = self.unix_secs();
        let old = self.core.trust.get(&id);
        if let Some(o) = &old {
            tp.options = o.options;
            tp.addresses = o.addresses.clone();
            // pairing ulang peer yang sudah terkonfirmasi tidak turun ke `pending`
            // (dengan `added_at` lama entri itu langsung kedaluwarsa setelah restart).
            tp.pending &= o.pending;
            if !tp.pending {
                tp.added_at = o.added_at;
            }
        }
        let new_settings = (p.make_controller && !self.core.settings.controller).then(|| {
            let mut s = self.core.settings.clone();
            s.version = api::SETTINGS_VERSION;
            s.controller = true;
            s
        });
        if let Some(settings) = &new_settings {
            validate_settings(settings)?;
        }
        // `add_manual` memutasi `net` sebelum simpan; dipulihkan bila simpan gagal.
        let routes_before = self.core.net.checkpoint_routes();
        if let (true, Some(target)) = (p.initiator, &p.dialed) {
            let have = self.core.net.persisted_addresses(id);
            let manual = have
                .iter()
                .filter(|a| !a.starts_with(REMEMBERED_PREFIX))
                .count();
            if have.iter().any(|a| *a == target.to_string()) || manual < MAX_MANUAL_TARGETS {
                self.core.net.add_manual(id, target.clone());
            } else {
                self.notice(
                    notice::MANUAL_FULL,
                    "This device has reached its manual address limit. The new address was not added.",
                );
            }
        }
        tp.addresses = self.core.net.persisted_addresses(id);
        let pending = tp.pending;
        // Network handshake workers read the shared trust map concurrently. Prepare
        // the candidate records privately until storage commits the new decision.
        let mut records = self.core.trust.to_records();
        records.retain(|record| record.id != id);
        for record in &mut records {
            record.addresses = self.core.net.persisted_addresses(record.id);
        }
        records.push(tp.to_record());
        records.sort_unstable_by_key(|record| record.id);
        let saved = match &new_settings {
            Some(settings) => self.core.store.save_pairing(&records, settings),
            None => self.core.store.save_peers(&records),
        };
        if let Err(error) = saved {
            self.core.net.rollback_routes(routes_before);
            self.notice(notice::STORE_FAILED, "Could not save the pairing.");
            return Err(storage_err(&error));
        }
        self.core.trust.insert(tp);
        for record in records {
            if record.id != id
                && self
                    .core
                    .trust
                    .get(&record.id)
                    .is_some_and(|p| p.addresses != record.addresses)
            {
                let _ = self
                    .core
                    .trust
                    .update(&record.id, |p| p.addresses = record.addresses);
            }
        }
        if let Some(settings) = new_settings {
            self.apply_committed_settings(settings)?;
        }
        self.core
            .net
            .refresh_lan_routes(id, &crate::discovery::id8_of(&id));
        if old.is_none() {
            self.core.swap_default.insert(id);
        }
        let e = self.entry_mut(id);
        e.pending_since = pending.then_some(now);
        e.last_error = None;
        e.dial.hold = false;
        e.dial.forced = p.initiator && e.live.is_none();
        e.dial.backoff.reset();
        // Pairing ulang peer yang sedang tersambung mengganti izin saya: `shared`
        // (dan parameter lain) di thread pengendali harus ikut.
        self.push_peer_params(id);
        self.core.peers_dirty = true;
        self.dirty();
        Ok(())
    }

    /// Hapus entri `pending`: ditolak `unknown_ca` atau kedaluwarsa 10 menit.
    fn remove_pending(&mut self, peer: DeviceId, message: &str) {
        let Some(tp) = self.core.trust.get(&peer) else {
            return;
        };
        if !tp.pending {
            return;
        }
        let remaining: Vec<api::PeerRecord> = self
            .core
            .trust
            .to_records()
            .into_iter()
            .filter(|r| r.id != peer)
            .collect();
        // Kepercayaan dicabut di memori apa pun hasil simpan (lebih aman).
        self.core.trust.remove(&peer);
        if self.core.store.save_peers(&remaining).is_err() {
            self.notice(
                notice::STORE_FAILED,
                "Could not save the removal of the pending pairing.",
            );
        }
        self.remove_peer_state(peer, ByeReason::Revoked);
        self.notice(notice::PAIR_INCOMPLETE, message);
    }

    fn expire_pending(&mut self, now: Instant) {
        let expired: Vec<DeviceId> = self
            .core
            .peers
            .iter()
            .filter(|(_, e)| {
                e.live.is_none() && e.pending_since.is_some_and(|s| pending_expired(s, now))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.remove_pending(
                id,
                "Pairing was not confirmed within 10 minutes. The entry was removed.",
            );
        }
    }

    // ---- event masuk ----

    /// `Incoming`, `Dialed`, `DialFailed`, `DataConn`, `Pair`, `Lan`, `Tailscale`,
    /// `Diagnosis`, `LocalAddresses`, `ListenFailed`.
    fn handle_net(&mut self, ev: NetEvent) {
        let now = self.now();
        match ev {
            NetEvent::Incoming { .. } | NetEvent::DataConn { .. } if self.fenced => {}
            NetEvent::Dialed { peer, .. } if self.fenced => {
                if let Some(e) = self.core.peers.get_mut(&peer) {
                    e.dial.inflight = false;
                }
            }
            NetEvent::ListenFailed { error, detail } => {
                self.notice(
                    notice::LISTEN_FAILED,
                    format!("The connection listener failed ({error:?}): {detail}"),
                );
                // Pendengar sudah berhenti: status harus jujur dan pengaktifan ulang harus
                // mengikat ulang, bukan menganggap port lama masih hidup.
                let _ = self.core.net.set_listening(false, 0);
                self.dirty();
            }
            NetEvent::Incoming { conn, peer, remote } => self.on_incoming(conn, peer, remote),
            NetEvent::Dialed {
                peer,
                target,
                conn,
                first,
                remote,
            } => self.on_dialed(peer, target, conn, first, remote),
            NetEvent::DialFailed { peer, errors } => self.on_dial_failed(peer, errors),
            NetEvent::DataConn { peer, offer, conn } => self.on_data_conn(peer, offer, conn),
            NetEvent::Pair(
                PairNetEvent::Inbound { link, .. } | PairNetEvent::Outbound { link, .. },
            ) if self.fenced => link.close(),
            NetEvent::Pair(p) => {
                let outs = self.core.pairing.on_net(p, now);
                self.apply_pairing(outs);
            }
            NetEvent::Lan(change) => {
                let ids = self.trusted_id8();
                let peer = match &change {
                    crate::discovery::DiscoveryChange::Upsert(found) => {
                        found.id8.as_ref().and_then(|id| ids.get(id)).copied()
                    }
                    crate::discovery::DiscoveryChange::Removed(_) => None,
                };
                if self.core.net.apply_lan_change(change, &ids) {
                    if let Some(e) = peer.and_then(|id| self.core.peers.get_mut(&id)) {
                        e.dial.backoff.reset();
                    }
                    self.dirty();
                }
            }
            NetEvent::LanStopped(_) => {
                // Langganan mDNS berakhir: bersihkan agar `BrowseLan(true)` berikutnya
                // memulai ulang alih-alih dianggap masih berjalan.
                let _ = self.core.net.browse_lan(false);
                self.dirty();
            }
            NetEvent::Tailscale(status) => {
                self.core.ts_misses = if status.state == api::TailscaleState::Running {
                    0
                } else {
                    self.core.ts_misses.saturating_add(1)
                };
                if let Some(every) = self.core.net.tailscale_auto() {
                    self.core.ts_next =
                        Some(self.now() + every * (1 << self.core.ts_misses.min(4)));
                }
                self.core.net.apply_tailscale(status);
                self.dirty();
            }
            NetEvent::Diagnosis { endpoint, steps } => {
                let _ = self
                    .core
                    .out
                    .send(EngineEvent::Diagnosis { endpoint, steps });
            }
            NetEvent::LocalAddresses(addresses) => {
                self.core.local_addresses = addresses;
                self.dirty();
            }
            NetEvent::BleFound(found) => {
                self.core.net.apply_ble_found(found);
                self.dirty();
            }
            NetEvent::BleStopped(_) => {
                self.core.net.apply_ble_stopped();
                self.dirty();
            }
        }
    }

    /// Putusan duplikat untuk koneksi baru. `true` = koneksi baru dipertahankan
    /// (yang lama sudah ditutup); `false` = koneksi baru harus ditolak.
    fn resolve_duplicate(&mut self, peer: DeviceId, new_dialer_is_local: bool) -> bool {
        let Some(existing) = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .map(|l| l.dialer_is_local)
        else {
            return true;
        };
        let verdict = duplicate_verdict(
            self.core.id,
            peer,
            ConnInfo {
                dialer_is_local: existing,
            },
            ConnInfo {
                dialer_is_local: new_dialer_is_local,
            },
        );
        match verdict {
            DuplicateVerdict::KeepExisting => false,
            DuplicateVerdict::KeepNew => {
                self.end_session(peer, Some(ByeReason::Duplicate), CloseWhy::Local);
                true
            }
            DuplicateVerdict::ReplaceStale => {
                self.end_session(peer, None, CloseWhy::Local);
                true
            }
        }
    }

    fn on_incoming(&mut self, conn: Connection, peer: DeviceId, remote: SocketAddr) {
        if !self.core.trust.contains(&peer) {
            self.core.net.reject_incoming(conn, ByeReason::Revoked);
            return;
        }
        if self.entry_mut(peer).dial.hold {
            self.core.net.reject_incoming(conn, ByeReason::Shutdown);
            return;
        }
        if !self.resolve_duplicate(peer, false) {
            self.core.net.reject_incoming(conn, ByeReason::Duplicate);
            return;
        }
        self.setup_session(peer, conn, false, None, Some(remote), None);
    }

    fn on_dialed(
        &mut self,
        peer: DeviceId,
        target: RouteTarget,
        conn: Connection,
        first: Message,
        remote: Option<SocketAddr>,
    ) {
        if !self.core.trust.contains(&peer) {
            return; // dicabut selama dial: `conn` dijatuhkan.
        }
        let now = self.now();
        let e = self.entry_mut(peer);
        e.dial.inflight = false;
        e.dial.forced = false;
        if e.dial.hold {
            self.core.net.reject_incoming(conn, ByeReason::Shutdown);
            return;
        }
        if let Message::Bye { why } = first {
            let note = match why {
                ByeReason::VersionMismatch => {
                    self.notice(
                        notice::VERSION_MISMATCH,
                        "The other device uses a different protocol version.",
                    );
                    Some("protocol versions differ".to_string())
                }
                ByeReason::Revoked => Some("the other device revoked trust".to_string()),
                ByeReason::Shutdown => Some("the other device shut down".to_string()),
                ByeReason::Duplicate => None,
            };
            let e = self.entry_mut(peer);
            e.last_error = note;
            e.dial.backoff.on_failure(now);
            self.dirty();
            return;
        }
        if !self.resolve_duplicate(peer, true) {
            self.core.net.reject_incoming(conn, ByeReason::Duplicate);
            return;
        }
        self.setup_session(peer, conn, true, Some(target), remote, Some(first));
    }

    fn on_dial_failed(&mut self, peer: DeviceId, errors: Vec<(RouteTarget, DialError)>) {
        let now = self.now();
        let Some(e) = self.core.peers.get_mut(&peer) else {
            return;
        };
        e.dial.inflight = false;
        e.dial.forced = false;
        if e.dial.hold || e.live.is_some() {
            // `PeerView.connecting` ikut berubah walau tidak ada galat baru.
            self.dirty();
            return;
        }
        self.core.net.note_dial_failed(peer, &errors);
        if errors.iter().any(|(_, e)| e.unknown_ca) {
            // Lawan tidak mengenal sertifikat kita: entri `pending` dihapus (K30-15).
            let pending = self.core.trust.get(&peer).is_some_and(|t| t.pending);
            if pending {
                self.remove_pending(
                    peer,
                    "The other device rejected the pairing because it did not recognize the certificate. The pairing entry was removed.",
                );
                return;
            }
            self.entry_mut(peer).last_error =
                Some("rejected by the other device (unknown certificate)".into());
        } else if errors.iter().all(|(_, e)| e.duplicate) && !errors.is_empty() {
            self.entry_mut(peer).last_error = None;
        } else {
            let text = errors
                .last()
                .map(|(_, e)| e.detail.clone())
                .unwrap_or_else(|| "no reachable addresses".to_string());
            self.entry_mut(peer).last_error = Some(text);
        }
        self.entry_mut(peer).dial.backoff.on_failure(now);
        self.dirty();
    }

    /// Koneksi data masuk (K30-04): sesi kendali terbuka, kita BUKAN pendialnya,
    /// pemilik sertifikat = peer, kepercayaan masih ada. Selain itu koneksi ditutup.
    fn on_data_conn(&mut self, peer: DeviceId, offer: OfferId, conn: Connection) {
        let session_ok = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .is_some_and(|l| l.exposed && !l.dialer_is_local && l.mux.binding().is_alive());
        let cert_ok = conn.peer_device().is_ok_and(|d| d == peer);
        if !(session_ok && cert_ok && self.core.trust.contains(&peer)) {
            return;
        }
        self.call_hooks(|h, cx| h.on_data_connection(cx, peer, offer, conn));
    }

    /// Dari koneksi kendali yang sudah ada menjadi sesi: `Mux` + pump. Sesi BELUM
    /// terbuka (`exposed = false`) sampai `Hello` lawan sah.
    fn setup_session(
        &mut self,
        peer: DeviceId,
        conn: Connection,
        dialer_is_local: bool,
        dialed: Option<RouteTarget>,
        remote: Option<SocketAddr>,
        preread: Option<Message>,
    ) {
        let now = self.now();
        self.core.net.note_connected(
            peer,
            dialed.as_ref(),
            if dialed.is_none() { remote } else { None },
        );
        let class = self.core.net.route_class(peer).unwrap_or(RouteClass::Fast);
        // Generasi `ControlBinding` berasal dari penghitung global monoton di
        // `into_nonblocking`, jadi tiap sesi baru per peer otomatis lebih tinggi (K30-06).
        let spawned = conn.into_nonblocking().and_then(|nb| {
            let gen = nb.binding.generation();
            Mux::spawn(nb, MuxConfig::for_route(class)).map(|(mux, inbound)| (gen, mux, inbound))
        });
        let (gen, mux, inbound) = match spawned {
            Ok(t) => t,
            Err(e) => {
                self.session_setup_failed(peer, dialed.as_ref(), e.kind());
                return;
            }
        };
        let hello = self.hello_info(peer);
        let sent_caps = hello.caps;
        let sent_monitors = hello.monitors.clone();
        let sent_controller = hello.controller;
        let host = Arc::new(Wiring {
            ev: self.core.ev.clone(),
            ctl: self.core.ctl.handle(),
        });
        let pump = spawn_pump(PumpParams {
            peer,
            gen,
            mux: mux.clone(),
            inbound,
            hello,
            preread,
            host,
        });
        let pump = match pump {
            Ok(h) => h,
            Err(e) => {
                mux.close();
                self.session_setup_failed(peer, dialed.as_ref(), e.kind());
                return;
            }
        };
        self.entry_mut(peer).live = Some(LiveSession {
            gen,
            mux,
            dialer_is_local,
            dialed,
            remote,
            class,
            started: now,
            exposed: false,
            pump: Some(pump),
            sent_caps,
            sent_monitors,
            sent_controller,
            layout_sent: None,
        });
        self.update_power_guard();
        self.dirty();
    }

    fn session_setup_failed(
        &mut self,
        peer: DeviceId,
        dialed: Option<&RouteTarget>,
        kind: io::ErrorKind,
    ) {
        let now = self.now();
        self.core.net.note_disconnected(peer, dialed);
        let e = self.entry_mut(peer);
        e.last_error = Some(format!("could not establish the session ({kind:?})"));
        e.dial.backoff.on_failure(now);
        self.dirty();
    }

    /// Akhiri sesi hidup `peer` (bila ada): `Bye` opsional, tutup mux, beri tahu
    /// thread kendali/tujuan dan kait (hanya bila sudah terbuka), catat rute dan galat,
    /// jadwalkan sambung ulang. Mengembalikan thread pump agar pemanggil dapat join.
    fn end_session(
        &mut self,
        peer: DeviceId,
        bye: Option<ByeReason>,
        why: CloseWhy,
    ) -> Option<JoinHandle<()>> {
        let now = self.now();
        let live = self.core.peers.get_mut(&peer)?.live.take()?;
        if let Some(b) = bye {
            let _ = live.mux.send_msg(Message::Bye { why: b });
        }
        live.mux.close();
        if live.exposed {
            self.ctl_cmd(CtlCmd::PeerDown {
                peer,
                gen: live.gen,
            });
            self.tgt_cmd(TgtCmd::PeerDown {
                peer,
                gen: live.gen,
            });
            if self
                .core
                .incoming
                .is_some_and(|(p, g, _)| p == peer && g == live.gen)
            {
                self.core.incoming = None;
                self.core.controlled_by = None;
                self.call_hooks(|h, cx| h.on_target_lease_changed(cx, None));
            }
            self.end_shared_incoming(peer, live.gen);
            if self
                .core
                .outgoing
                .get(&peer)
                .is_some_and(|(gen, _)| *gen == live.gen)
            {
                self.core.outgoing.remove(&peer);
            }
            self.call_hooks(|h, cx| h.on_peer_gone(cx, peer));
        }
        let graceful = matches!(
            why,
            CloseWhy::Local | CloseWhy::PeerBye(ByeReason::Shutdown | ByeReason::Duplicate)
        );
        let failed = live.dialed.as_ref().filter(|_| !graceful);
        self.core.net.note_disconnected(peer, failed);
        if matches!(
            why,
            CloseWhy::VersionMismatch(_) | CloseWhy::PeerBye(ByeReason::VersionMismatch)
        ) {
            self.notice(
                notice::VERSION_MISMATCH,
                "The other device uses a different protocol version.",
            );
        }
        let lived = now.saturating_duration_since(live.started);
        if let Some(e) = self.core.peers.get_mut(&peer) {
            e.last_error = close_error(&why);
            // Sambung ulang segera bila sesi sempat stabil; selain itu backoff
            // (cegah putaran sambung-putus dengan lawan yang menolak terus).
            if lived >= Duration::from_secs(10) {
                e.dial.backoff.reset();
            } else {
                e.dial.backoff.on_failure(now);
            }
            e.roster_sent = None;
        }
        self.maybe_clear_target_roster();
        self.core.peers_dirty = true;
        self.update_power_guard();
        self.push_layout();
        self.dirty();
        live.pump
    }

    /// `Hello` (ekspos sesi), `Msg` (engine + kait), `LeaseRequest` (kebijakan grant),
    /// `Closed` (teardown). Laporan dengan `gen` bukan sesi hidup peer dibuang.
    fn handle_session(&mut self, up: SessionUp) {
        let SessionUp { peer, gen, what } = up;
        let current = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.live.as_ref())
            .map(|l| l.gen);
        if current != Some(gen) {
            return;
        }
        match what {
            Upward::Hello(_) | Upward::Msg(_) if self.fenced => {
                self.end_session(peer, Some(ByeReason::Shutdown), CloseWhy::Local);
            }
            Upward::Hello(info) => self.on_hello(peer, gen, info),
            Upward::Msg(msg) => self.on_peer_msg(peer, msg),
            Upward::LeaseRequest(purpose) => self.on_lease_request(peer, gen, purpose),
            Upward::Closed(why) => {
                self.end_session(peer, None, why);
            }
        }
    }

    fn on_hello(&mut self, peer: DeviceId, gen: u64, mut info: HelloInfo) {
        if !self.core.trust.contains(&peer) {
            self.end_session(peer, Some(ByeReason::Revoked), CloseWhy::Local);
            return;
        }
        clamp_monitor_ids(&mut info.monitors);
        let peer_os = info.os;
        let (mux, class, remote) = {
            let Some(e) = self.core.peers.get_mut(&peer) else {
                return;
            };
            let Some(live) = e.live.as_mut() else {
                return;
            };
            if live.exposed {
                return;
            }
            live.exposed = true;
            // Monitor berubah antara `Hello` terkirim dan sesi terbuka: `handle_os`
            // melewatkan sesi ini, jadi susulkan daftar terbaru sekarang.
            if live.sent_monitors != self.core.local_monitors {
                live.sent_monitors = self.core.local_monitors.clone();
                let _ = live.mux.send_msg(Message::MonitorsChanged {
                    monitors: live.sent_monitors.clone(),
                });
            }
            e.last_hello = Some(info);
            e.last_error = None;
            e.dial.backoff.reset();
            (live.mux.clone(), live.class, live.remote)
        };
        // Koneksi kendali berhasil = pairing terkonfirmasi.
        let mut changed = false;
        if self.core.trust.get(&peer).is_some_and(|t| t.pending) {
            let _ = self.core.trust.update(&peer, |p| p.pending = false);
            if let Some(e) = self.core.peers.get_mut(&peer) {
                e.pending_since = None;
            }
            changed = true;
        }
        let addrs = self.core.net.persisted_addresses(peer);
        if self.core.trust.get(&peer).map(|p| p.addresses) != Some(addrs) {
            changed = true;
        }
        // Entri BARU: bawaan `swap_ctrl_cmd` baru bisa dihitung sekarang (OS lawan
        // ada di `Hello`). Entri lama dan pilihan pengguna tidak pernah disentuh.
        if self.core.swap_default.remove(&peer) && swap_default(self.core.os, peer_os) {
            let _ = self
                .core
                .trust
                .update(&peer, |p| p.options.swap_ctrl_cmd = true);
            changed = true;
        }
        if changed && self.persist_peers().is_err() {
            self.notice(notice::STORE_FAILED, "Could not save the device list.");
        }
        let route_kind = self.core.net.active_route(peer).map(|r| r.kind);
        let timing = session_lease_timing(&self.core.cfg, route_kind, class, remote);
        let up = self.core.peers.get(&peer).and_then(|e| {
            let h = e.last_hello.as_ref()?;
            let tp = self.core.trust.get(&peer)?;
            Some(control::PeerUp {
                peer,
                gen,
                mux: mux.clone(),
                class,
                timing,
                pointer_absolute: h.caps.contains(Caps::POINTER_ABSOLUTE),
                swap_ctrl_cmd: tp.options.swap_ctrl_cmd,
                broadcast_approved: h.perms.broadcast && h.perms.control,
                monitors: h.monitors.clone(),
                shared: self.is_shared_peer(peer),
            })
        });
        if let Some(up) = up {
            self.ctl_cmd(CtlCmd::PeerUp(up));
            self.tgt_cmd(TgtCmd::PeerUp { peer, gen, mux });
        }
        // T3: kait melihat Hello lawan (nama, caps, peran pengendali).
        if let Some(msg) = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.last_hello.as_ref())
            .map(HelloInfo::to_message)
        {
            self.call_hooks(|h, cx| h.on_message(cx, peer, &msg));
        }
        self.core.peers_dirty = true;
        if !self.reconcile_layout(true) {
            self.push_layout();
            self.send_layout_sync_to(peer);
        }
        self.update_power_guard();
        self.dirty();
    }

    fn on_peer_msg(&mut self, peer: DeviceId, msg: Message) {
        match msg {
            Message::MonitorsChanged { monitors } => {
                if let Some(h) = self
                    .core
                    .peers
                    .get_mut(&peer)
                    .and_then(|e| e.last_hello.as_mut())
                {
                    h.monitors = monitors;
                }
                self.push_peer_params(peer);
                if self.is_layout_sync_peer(peer) {
                    // Rekan mendukung LAYOUT_SYNC dan segera mengirim LayoutSync hasil pemulihan
                    // sendiri; hindari balapan revisi ganda, cukup perbarui router lokal dulu.
                    self.push_layout();
                } else if !self.reconcile_layout(true) {
                    self.push_layout();
                }
                self.core.peers_dirty = true;
                self.dirty();
            }
            Message::PermsChanged { perms } => {
                if let Some(h) = self
                    .core
                    .peers
                    .get_mut(&peer)
                    .and_then(|e| e.last_hello.as_mut())
                {
                    h.perms = perms;
                }
                self.push_peer_params(peer);
                if perms.control && !self.reconcile_layout(true) {
                    self.send_layout_sync_to(peer);
                }
                self.maybe_clear_target_roster();
                self.core.peers_dirty = true;
                self.dirty();
            }
            Message::Roster { peers } => {
                let from_hub = self
                    .core
                    .peers
                    .get(&peer)
                    .and_then(|e| e.last_hello.as_ref())
                    .is_some_and(|h| h.controller)
                    && self.core.trust.get(&peer).is_some_and(|t| t.perms.control);
                if from_hub {
                    self.core.roster = peers
                        .into_iter()
                        .map(|r| RosterView {
                            id: r.id,
                            name: r.name,
                            files_receive: r.files_receive,
                            receive_label: r.receive_label,
                        })
                        .collect();
                    self.dirty();
                }
            }
            Message::Identify { secs, labels } => {
                if self.core.trust.get(&peer).is_some_and(|t| t.perms.control) {
                    self.notice(notice::IDENTIFY, identify_text(secs, &labels));
                }
            }
            msg @ Message::LayoutSync { .. } => {
                if !self.is_layout_sync_peer(peer) {
                    return;
                }
                let Some(incoming) = layout_sync::from_wire(&msg, self.core.id) else {
                    return;
                };
                let local_rank = layout_sync::layout_rank(&self.core.layout, self.core.id);
                let in_rank = layout_sync::layout_rank(&incoming, self.core.id);
                if in_rank > local_rank {
                    let (online, detected) = self.layout_inputs();
                    let merged = layout_sync::smart_merge_incoming(
                        &self.core.layout,
                        &incoming,
                        self.core.id,
                        &online,
                        &detected,
                    );
                    let new_rank = layout_sync::layout_rank(&merged, self.core.id);
                    if self.core.store.save_layout(&merged).is_err() {
                        self.notice(notice::STORE_FAILED, "Could not save the layout.");
                    }
                    self.core.layout = merged;
                    if new_rank == in_rank {
                        if let Some(live) =
                            self.core.peers.get_mut(&peer).and_then(|e| e.live.as_mut())
                        {
                            live.layout_sent = Some(new_rank);
                        }
                    }
                    self.push_layout();
                    self.broadcast_layout_sync(if new_rank == in_rank {
                        Some(peer)
                    } else {
                        None
                    });
                    self.dirty();
                } else if in_rank < local_rank {
                    self.send_layout_sync_to(peer);
                } else if let Some(live) =
                    self.core.peers.get_mut(&peer).and_then(|e| e.live.as_mut())
                {
                    live.layout_sent = Some(local_rank);
                }
            }
            other => {
                self.call_hooks(|h, cx| h.on_message(cx, peer, &other));
            }
        }
    }

    fn on_lease_request(&mut self, peer: DeviceId, gen: u64, purpose: LeasePurpose) {
        let now = self.now();
        // Peer bersama meminta `Focus`/`Follow`: aktor hanya menilai kebijakan
        // statis; "host ini sedang Local?" diputuskan thread pengendali, pemilik
        // router (bendera `controlling` berpacu), dan ia selalu menjawab.
        let shared =
            !matches!(purpose, LeasePurpose::Broadcast { .. }) && self.is_shared_peer(peer);
        let perms = self.core.trust.get(&peer).map(|t| t.perms);
        let sink = self.core.ctl.sink_caps();
        let ctx = GrantCtx {
            session_ready: self
                .core
                .peers
                .get(&peer)
                .and_then(|e| e.live.as_ref())
                .is_some_and(|l| l.exposed && l.gen == gen),
            allow_control: perms.is_some_and(|p| p.control),
            allow_broadcast: perms.is_some_and(|p| p.broadcast),
            purpose,
            sink_usable: sink_usable(sink),
            local_monitor_count: self.core.local_monitors.len(),
            locked: self.core.session_blocks.blocked(),
            takeover_pause: self.core.takeover_until.is_some_and(|t| now < t),
            controlling_others: self.core.ctl.handle().is_controlling(),
            shared,
        };
        match if self.fenced {
            Err(crate::proto::DenyReason::Busy)
        } else {
            grant_policy(&ctx)
        } {
            Ok(()) if shared => self.ctl_cmd(CtlCmd::SharedGrant { peer, gen, purpose }),
            Ok(()) => self.tgt_cmd(TgtCmd::Grant {
                peer,
                gen,
                purpose,
                shared: false,
            }),
            Err(why) => {
                if let Some(live) = self.core.peers.get(&peer).and_then(|e| e.live.as_ref()) {
                    let _ = live.mux.send_msg(Message::LeaseDenied { why });
                }
            }
        }
    }

    /// `Focus` (kait `on_focus_changed`), `LeaseOutcome`, `Unavailable`, `Source`,
    /// `LinkFault`, `Target` (kait `on_target_lease_changed`, `controlled_by`).
    fn handle_ctl(&mut self, ev: CtlEvent) {
        match ev {
            CtlEvent::BroadcastStarted {
                attempt,
                members,
                mode,
            } => {
                self.core.broadcast = Some(BroadcastInfo {
                    attempt,
                    members,
                    mode,
                    evicted: Vec::new(),
                });
                self.dirty();
            }
            CtlEvent::BroadcastEnded(attempt) => {
                if self
                    .core
                    .broadcast
                    .as_ref()
                    .is_some_and(|bc| bc.attempt == attempt)
                {
                    self.core.broadcast = None;
                    self.dirty();
                }
            }
            CtlEvent::Focus(view) => {
                let old = std::mem::replace(&mut self.core.focus, view.clone());
                if let (
                    FocusView::Broadcast { members: prev },
                    FocusView::Broadcast { members: next },
                ) = (&old, &view)
                {
                    if let Some(bc) = self.core.broadcast.as_mut() {
                        bc.evicted.retain(|p| !next.contains(p));
                        for p in prev {
                            if !next.contains(p)
                                && bc.members.iter().any(|(m, _)| m == p)
                                && !bc.evicted.contains(p)
                            {
                                bc.evicted.push(*p);
                            }
                        }
                    }
                }
                if old != view {
                    self.call_hooks(|h, cx| h.on_focus_changed(cx, old, view));
                }
                self.update_power_guard();
                self.dirty();
            }
            CtlEvent::LeaseOutcome {
                peer,
                gen,
                req,
                outcome,
                quiet,
            } => {
                let current = self
                    .core
                    .peers
                    .get(&peer)
                    .and_then(|e| e.live.as_ref())
                    .is_some_and(|l| l.gen == gen);
                if !current {
                    return;
                }
                let id = (gen, req);
                if outcome == LeaseOutcome::Granted {
                    self.core.outgoing.insert(peer, id);
                } else if self.core.outgoing.get(&peer) == Some(&id) {
                    self.core.outgoing.remove(&peer);
                }
                match outcome {
                    LeaseOutcome::Granted => {}
                    // `quiet` (pointer bersama): thread pengendali mencoba lagi
                    // sendiri; pembukuan tetap, tanpa Notice.
                    LeaseOutcome::Denied(_) if quiet => {}
                    LeaseOutcome::Denied(why) => {
                        self.note_broadcast_evicted(peer);
                        self.notice(
                            notice::FOCUS_UNAVAILABLE,
                            format!("The destination device denied control: {}.", deny_text(why)),
                        );
                    }
                    LeaseOutcome::Expired => {
                        if !quiet {
                            self.note_broadcast_evicted(peer);
                            self.notice(
                                notice::LEASE_ENDED,
                                "Control ended because the destination device stopped responding.",
                            );
                        }
                    }
                    LeaseOutcome::Ended(why) => {
                        if why != EndReason::Released && !quiet {
                            self.note_broadcast_evicted(peer);
                            self.notice(
                                notice::LEASE_ENDED,
                                format!("Control ended: {}.", end_text(why)),
                            );
                        }
                    }
                }
                self.update_power_guard();
                self.dirty();
            }
            CtlEvent::Unavailable { action, reason } => {
                let message = match action {
                    crate::router::UnavailableAction::Broadcast => {
                        format!("Could not start Broadcast. {}", unavailable_text(reason))
                    }
                    crate::router::UnavailableAction::Focus(_) => {
                        unavailable_text(reason).to_owned()
                    }
                };
                self.notice(notice::FOCUS_UNAVAILABLE, message);
                self.dirty();
            }
            CtlEvent::Source(state) => match state {
                SourceState::Recovering => {
                    self.core.source_recovering = true;
                    self.notice(notice::SOURCE_RECOVERY, "Waiting for local input to be released. Retrying automatically. Device control is paused.");
                }
                SourceState::Recovered => {
                    self.core.source_recovering = false;
                    self.notice(notice::SOURCE_RECOVERY, "Local input is available again.");
                }
                SourceState::Started(_) => {
                    self.core.source_perm_lost = false;
                    self.push_layout();
                    self.dirty();
                }
                SourceState::Stopped(reason) => {
                    self.core.source_perm_lost = reason == StopReason::PermissionLost;
                    self.notice(notice::SOURCE_STOPPED, "Input capture stopped.");
                    self.dirty();
                }
                SourceState::StartFailed(kind) => {
                    if kind == io::ErrorKind::PermissionDenied {
                        self.core.source_perm_lost = true;
                    }
                    let msg = if kind == io::ErrorKind::PermissionDenied {
                        "Enable Input Monitoring in System permissions.".to_string()
                    } else if self.core.source_recovering {
                        "Input capture did not restart. Turn off device control and pointer sharing in Settings, then enable them again to retry.".to_string()
                    } else {
                        format!("Could not start input capture ({kind:?}).")
                    };
                    self.notice(notice::SOURCE_STOPPED, msg);
                    self.dirty();
                }
                SourceState::Off => self.dirty(),
            },
            CtlEvent::LinkFault { peer, gen, fault } => {
                let current = self
                    .core
                    .peers
                    .get(&peer)
                    .and_then(|e| e.live.as_ref())
                    .is_some_and(|l| l.gen == gen);
                if !current {
                    return;
                }
                match fault {
                    LinkFault::Redial => {
                        self.end_session(peer, None, CloseWhy::Protocol("lease"));
                    }
                    LinkFault::Overflow => {
                        self.notice(
                            notice::LINK_STALLED,
                            "Control ended because the connection to the destination device stalled.",
                        );
                    }
                }
            }
            CtlEvent::Target(t) => self.on_target_event(t),
            // Keyakinannya milik thread pengendali; di sini hanya untuk `AppState`.
            CtlEvent::Holder(h) => {
                if self.core.holder != h {
                    self.core.holder = h;
                    self.dirty();
                }
            }
        }
    }

    /// Lease bersama `peer` pada sesi `gen` berakhir (atau sesinya putus).
    fn end_shared_incoming(&mut self, peer: DeviceId, gen: u64) {
        if self
            .core
            .shared_incoming
            .get(&peer)
            .is_none_or(|(g, _)| *g != gen)
        {
            return;
        }
        let purpose = self.core.shared_incoming.remove(&peer).map(|(_, p)| p);
        if purpose == Some(LeasePurpose::Focus) && self.core.incoming.is_none() {
            self.call_hooks(|h, cx| h.on_target_lease_changed(cx, None));
        }
    }

    fn on_target_event(&mut self, ev: TargetEvent) {
        match ev {
            TargetEvent::LeaseStarted {
                peer,
                gen,
                purpose,
                shared,
            } => {
                let current = self
                    .core
                    .peers
                    .get(&peer)
                    .and_then(|e| e.live.as_ref())
                    .is_some_and(|l| l.gen == gen);
                if !current {
                    return;
                }
                if shared {
                    // Pointer bersama: tanpa `controlled_by`, tanpa Notice.
                    // Kait `on_target_lease_changed` berslot tunggal dan berarti
                    // "fokus pengendali P pindah ke saya": hanya lease `Focus`
                    // (pointer diserahkan ke sini) yang dilaporkan, dan hanya
                    // selagi tidak ada lease klasik; lease `Follow` (N serentak)
                    // tak terlihat kait. Pengikut tetap melihat `on_focus_changed`.
                    self.core.shared_incoming.insert(peer, (gen, purpose));
                    if purpose == LeasePurpose::Focus && self.core.incoming.is_none() {
                        self.call_hooks(|h, cx| {
                            h.on_target_lease_changed(cx, Some((peer, purpose)))
                        });
                    }
                    self.update_power_guard();
                    self.dirty();
                    return;
                }
                self.core.incoming = Some((peer, gen, purpose));
                self.core.controlled_by = Some(ControlledBy {
                    peer,
                    broadcast: matches!(purpose, LeasePurpose::Broadcast { .. }),
                });
                self.call_hooks(|h, cx| h.on_target_lease_changed(cx, Some((peer, purpose))));
            }
            TargetEvent::LeaseEnded {
                peer, gen, shared, ..
            } if shared => self.end_shared_incoming(peer, gen),
            TargetEvent::LeaseEnded { peer, gen, why, .. } => {
                if self
                    .core
                    .incoming
                    .is_some_and(|(p, g, _)| p == peer && g == gen)
                {
                    self.core.incoming = None;
                    self.core.controlled_by = None;
                    self.call_hooks(|h, cx| h.on_target_lease_changed(cx, None));
                    if why != EndReason::Released {
                        self.notice(
                            notice::LEASE_ENDED,
                            format!(
                                "This device is no longer controlled remotely: {}.",
                                end_text(why)
                            ),
                        );
                    }
                }
            }
            TargetEvent::ApplyFailed(kind) => {
                self.notice(
                    notice::LEASE_ENDED,
                    format!("Could not apply input from the controller ({kind:?})."),
                );
            }
            TargetEvent::ReleaseFailed(kind) => {
                self.notice(
                    notice::LEASE_ENDED,
                    format!("Could not release held keys ({kind:?}). Tetituts will retry."),
                );
            }
        }
        self.update_power_guard();
        self.dirty();
    }

    /// `Locked/WillSleep` -> `TgtCmd::End(Locked/Sleep)`; unblock only once both clear.
    /// `MonitorsChanged` -> baca ulang monitor, `TgtCmd::MonitorsChanged`, `CtlCmd::LayoutApplied`,
    /// kirim `Message::MonitorsChanged` ke semua sesi `exposed`.
    fn handle_os(&mut self, ev: OsEvent) {
        match ev {
            OsEvent::Session(event) => {
                let before = self.core.session_blocks.blocked();
                self.core.session_blocks.update(event);
                let blocked = self.core.session_blocks.blocked();
                if before != blocked {
                    self.ctl_cmd(CtlCmd::SetLocked(blocked));
                    if blocked {
                        let why = if event == SessionEvent::Locked {
                            EndReason::Locked
                        } else {
                            EndReason::Sleep
                        };
                        self.tgt_cmd(TgtCmd::End { why });
                    }
                }
            }
            OsEvent::MonitorsChanged if self.fenced => self.deferred_monitors = true,
            OsEvent::MonitorsChanged => {
                let Ok(mut list) = self.core.monitors.monitors() else {
                    return;
                };
                list.truncate(MAX_MONITORS);
                clamp_monitor_ids(&mut list);
                if list == self.core.local_monitors {
                    return;
                }
                self.core.local_monitors = list.clone();
                self.tgt_cmd(TgtCmd::MonitorsChanged(list.clone()));
                for e in self.core.peers.values() {
                    if let Some(live) = e.live.as_ref().filter(|l| l.exposed) {
                        let _ = live.mux.send_msg(Message::MonitorsChanged {
                            monitors: list.clone(),
                        });
                    }
                }
                if !self.reconcile_layout(true) {
                    self.push_layout();
                }
            }
        }
        self.dirty();
    }

    // ---- tick ----

    fn tick(&mut self, now: Instant) {
        let outs = self.core.pairing.tick(now);
        if !outs.is_empty() {
            self.apply_pairing(outs);
        }
        self.expire_pending(now);
        self.maybe_dial(now);
        self.poll_os(now);
        self.auto_probe_tailscale(now);
        let any_live = self.core.peers.values().any(|e| e.live.is_some());
        self.poll_fence();
        if !self.fenced
            && (any_live || self.hooks.lifecycle_busy())
            && self
                .core
                .last_hook_tick
                .is_none_or(|t| now >= t + HOOK_TICK)
        {
            self.core.last_hook_tick = Some(now);
            self.call_hooks(|h, cx| h.tick(cx, now));
        }
        if self.core.peers_dirty {
            self.core.peers_dirty = false;
            self.sync_rosters();
        }
    }

    /// Sambungkan peer tepercaya yang memiliki rute, tanpa bergantung pada peran input.
    fn maybe_dial(&mut self, now: Instant) {
        if self.core.shutting_down {
            return;
        }
        let due: Vec<DeviceId> = self
            .core
            .peers
            .values()
            .filter(|e| self.dial_candidate(e) && (e.dial.forced || e.dial.backoff.due(now)))
            .map(|e| e.id)
            .collect();
        for id in due {
            if !self.core.trust.contains(&id) {
                continue;
            }
            if let Some(e) = self.core.peers.get_mut(&id) {
                e.dial.forced = false;
            }
            if self.core.net.dial_control(id) {
                if let Some(e) = self.core.peers.get_mut(&id) {
                    e.dial.inflight = true;
                }
            } else if let Some(e) = self.core.peers.get_mut(&id) {
                e.dial.inflight = false;
                e.dial.backoff.on_failure(now);
                self.core.snapshot.mark(); // `PeerView.connecting` dapat berubah
            }
        }
    }

    /// Probe Tailscale otomatis: saat start lalu tiap `tailscale_auto`; selang
    /// digandakan (maks x16) selama Tailscale tidak `Running` (CLI tidak ada, mati, belum masuk).
    /// Jadwal pasti dihitung saat hasil tiba (`NetEvent::Tailscale`); di sini jadwal sementara
    /// agar probe yang tidak pernah menjawab tidak diulang tiap tick.
    fn auto_probe_tailscale(&mut self, now: Instant) {
        let Some(every) = self.core.net.tailscale_auto() else {
            return;
        };
        if self.core.ts_next.is_some_and(|t| now < t) {
            return;
        }
        self.core.ts_next = Some(now + every * (1 << self.core.ts_misses.min(4)));
        self.core.net.probe_tailscale();
    }

    /// Polling izin OS dan pemeriksaan `caps()` (K30-43).
    fn poll_os(&mut self, now: Instant) {
        if self
            .core
            .last_os_poll
            .is_some_and(|t| now < t + OS_PERM_POLL)
        {
            return;
        }
        self.core.last_os_poll = Some(now);
        if self.core.net.background_lan() {
            let _ = self.core.net.browse_lan(true);
        }
        let st = self.core.permissions.status();
        if st != self.core.os_status {
            self.core.os_status = st;
            self.dirty();
            let granted = |s: PermState| matches!(s, PermState::Granted | PermState::NotApplicable);
            if self.core.source_perm_lost && granted(st.listen_events) {
                self.core.source_perm_lost = false;
                self.ctl_cmd(CtlCmd::RestartSource);
            }
        }
        // Beri tahu lawan bila kemampuan atau peran lokal berubah sejak `Hello`.
        let caps = self.local_caps();
        let stale: Vec<DeviceId> = self
            .core
            .peers
            .iter()
            .filter(|(_, e)| {
                e.live.as_ref().is_some_and(|l| {
                    l.exposed
                        && (l.sent_caps != caps
                            || l.sent_controller != self.core.settings.controller)
                })
            })
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            self.end_session(id, None, CloseWhy::Local);
            if let Some(e) = self.core.peers.get_mut(&id) {
                e.dial.backoff.reset();
            }
        }
    }

    /// Kosongkan roster tujuan bila tidak lagi menjadi controller maupun terhubung ke hub aktif.
    fn maybe_clear_target_roster(&mut self) {
        if self.core.settings.controller {
            return;
        }
        let has_hub = self.core.peers.iter().any(|(id, e)| {
            e.live.as_ref().is_some_and(|l| l.exposed)
                && e.last_hello.as_ref().is_some_and(|h| h.controller)
                && self.core.trust.get(id).is_some_and(|t| t.perms.control)
        });
        if !has_hub && !self.core.roster.is_empty() {
            self.core.roster.clear();
            self.dirty();
        }
    }

    fn note_broadcast_evicted(&mut self, peer: DeviceId) {
        if let Some(bc) = self.core.broadcast.as_mut() {
            if bc.members.iter().any(|(m, _)| *m == peer) && !bc.evicted.contains(&peer) {
                bc.evicted.push(peer);
            }
        }
    }

    /// Hub: hitung ulang roster dan kirim ke tiap tujuan bila berubah.
    fn sync_rosters(&mut self) {
        if !self.core.settings.controller {
            return;
        }
        let open = self.open_peers();
        let local = roster_for(None, &open, None);
        let hub_name = clamp_bytes(&self.core.settings.name, MAX_NAME_BYTES);
        let hub_label = self.hello_info(self.core.id).receive_label;
        let hub_can_receive = self.local_caps().contains(Caps::FILE_RECEIVE);
        if local != self.core.roster {
            self.core.roster = local;
            self.dirty();
        }
        for (id, hello) in &open {
            if !hello.caps.contains(Caps::CONTROL_TARGET) {
                continue;
            }
            // Hub ikut tampil sebagai tujuan kiriman; izin = `files_receive` hub untuk peer itu.
            let allow = self
                .core
                .trust
                .get(id)
                .is_some_and(|t| t.perms.files_receive);
            let hub = RosterView {
                id: self.core.id,
                name: hub_name.clone(),
                files_receive: hub_can_receive && allow,
                receive_label: hub_label.clone(),
            };
            let list = roster_for(Some(*id), &open, Some(hub));
            let Some(e) = self.core.peers.get_mut(id) else {
                continue;
            };
            if e.roster_sent.as_ref() == Some(&list) {
                continue;
            }
            let sent = e.live.as_ref().is_some_and(|l| {
                l.mux
                    .send_msg(Message::Roster {
                        peers: roster_wire(&list),
                    })
                    .is_ok()
            });
            if sent {
                e.roster_sent = Some(list);
            }
        }
    }

    // ---- bantuan ----

    /// `AppState.pointer_on`: pemegang yang BENAR-BENAR berlaku di sini. Diri
    /// sendiri hanya selagi fokus lokal dan ada peer bersama tersambung; peer
    /// hanya selagi perangkat ini mengikutinya (gagal-terbuka ke lokal = `None`).
    fn pointer_on(&self) -> Option<DeviceId> {
        let h = self.core.holder?;
        let ok = match &self.core.focus {
            FocusView::Local => {
                h == self.core.id
                    && self.core.broadcast.is_none()
                    && self.core.peers.keys().any(|p| self.is_shared_peer(*p))
            }
            FocusView::Peer(p) => *p == h && self.is_shared_peer(*p),
            FocusView::Broadcast { .. } => false,
        };
        ok.then_some(h)
    }

    /// `AppState` penuh dari `Core` (`peers` dari `TrustStore` + `PeerEntry`).
    fn build_state(&mut self) -> AppState {
        let now = self.now();
        let unix = self.core.clock.unix_ms();
        let snap = self.core.trust.snapshot();
        let mut peers = Vec::with_capacity(snap.len());
        for (id, tp) in snap.iter() {
            let e = self.core.peers.get(id);
            let live = e.and_then(|e| e.live.as_ref()).filter(|l| l.exposed);
            let h = e.and_then(|e| e.last_hello.as_ref());
            peers.push(PeerView {
                id: *id,
                name: tp.name.clone(),
                online: live.is_some(),
                pending_pair: tp.pending,
                route: live.and_then(|_| self.core.net.active_route(*id)),
                addresses: self.core.net.persisted_addresses(*id),
                my_perms: tp.perms,
                their_perms: h.map(|h| h.perms).unwrap_or_default(),
                options: tp.options,
                caps: h.map_or(Caps::empty(), |h| h.caps),
                monitors: h.map(|h| h.monitors.clone()).unwrap_or_default(),
                receive_label: h.map(|h| h.receive_label.clone()).unwrap_or_default(),
                last_error: e.and_then(|e| e.last_error.clone()),
                os: h.map(|h| h.os),
                // `hold` (Hentikan) menang atas dial yang masih berjalan: UI tidak boleh
                // menampilkan percobaan yang sudah dihentikan pengguna.
                connecting: live.is_none()
                    && e.is_some_and(|e| {
                        !e.dial.hold
                            && (e.live.is_some() || e.dial.inflight || self.dial_candidate(e))
                    }),
            });
        }
        let listening_port = self.core.net.listening_port();
        let me = MeView {
            name: self.core.settings.name.clone(),
            id: self.core.id,
            listening: listening_port.is_some(),
            port: listening_port.unwrap_or(self.core.settings.port),
            controller: self.core.settings.controller,
            addresses: self.core.local_addresses.clone(),
            tailscale: self.core.net.tailscale_view(),
        };
        let ids = self.trusted_id8();
        let candidates = self.core.net.candidates(&ids);
        let layout = self.layout_view(&self.core.layout);
        let pairing: PairingView = self.core.pairing.view(now, unix);
        let mut st = AppState::new(me, self.core.os_status, self.core.settings.clone());
        st.settings_rev = self.settings_rev();
        st.peers = peers;
        st.roster = self.core.roster.clone();
        st.candidates = candidates;
        st.focus = focus_state(&self.core.focus, self.core.broadcast.as_ref());
        st.controlled_by = self.core.controlled_by;
        st.pointer_on = self.pointer_on();
        // T2: `transfers` dan `clipboard` dari kait WS-31; `paused` tetap dari settings.
        if let Some((t, c)) = &self.core.share {
            st.transfers = t.clone();
            st.refresh_answer_times(now);
            st.clipboard = api::ClipboardView {
                paused: st.clipboard.paused,
                ..c.clone()
            };
        }
        st.layout = layout;
        st.pairing = pairing;
        st.support = self.core.cfg.support.clone();
        st
    }

    /// Terbitkan `EngineEvent::State` bila `snapshot.due(now)`.
    fn maybe_snapshot(&mut self, now: Instant) {
        if !self.core.snapshot.due(now) {
            return;
        }
        let st = self.build_state();
        let _ = self.core.out.send(EngineEvent::State(st));
        self.core.snapshot.emitted(now);
    }

    /// Pasang/lepas power guard menurut keadaan.
    fn update_power_guard(&mut self) {
        let want = self.core.peers.values().any(|e| e.live.is_some())
            || self.core.incoming.is_some()
            || !self.core.shared_incoming.is_empty()
            || !self.core.outgoing.is_empty();
        match (want, self.core.power_guard.is_some()) {
            (true, false) => {
                self.core.power_guard =
                    Some(self.core.power.hold_active("Active Tetituts session"));
            }
            (false, true) => self.core.power_guard = None,
            _ => {}
        }
    }

    /// Berhenti rapi: pairing, sesi (`Bye { Shutdown }`), jaringan, thread kendali,
    /// power guard; thread pump di-join dengan batas waktu.
    fn finish(&mut self) -> bool {
        self.core.pairing.shutdown();
        self.core.gate.close();
        let live: Vec<DeviceId> = self
            .core
            .peers
            .iter()
            .filter(|(_, e)| e.live.is_some())
            .map(|(id, _)| *id)
            .collect();
        let mut pumps = Vec::new();
        for id in live {
            pumps.extend(self.end_session(id, Some(ByeReason::Shutdown), CloseWhy::Local));
        }
        self.core.net.shutdown();
        let mut clean = self.core.ctl.shutdown();
        self.core.power_guard = None;
        let deadline = Instant::now() + JOIN_BUDGET;
        for h in pumps.into_iter().chain(self.core.hook_workers.drain(..)) {
            clean &= join_until(h, deadline);
        }
        clean
    }
}

/// Lama tampil penandaan monitor (detik).
const IDENTIFY_SECS: u8 = 3;

/// Teks `Notice(identify)`: `"<detik>;<indeks>=<nomor>,..."` (UI desktop menggambar overlay).
pub(crate) fn identify_text(secs: u8, labels: &[(u16, u16)]) -> String {
    let body: Vec<String> = labels.iter().map(|(i, n)| format!("{i}={n}")).collect();
    format!("{secs};{}", body.join(","))
}

#[cfg(test)]
mod tests {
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

    /// simpan pairing gagal = alamat Manual hasil dial dikembalikan, baik peer
    /// baru (old=None) maupun peer yang sudah dipercaya (old=Some).
    #[test]
    fn failed_pairing_save_restores_manual_addresses() {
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
        let (mut eng, _ev, _out) = build(
            cfg,
            Identity::generate().unwrap(),
            fake_adapters(),
            Box::new(store),
            env,
        )
        .unwrap();
        let paired = |peer: &Identity, dialed: &str| PairedPeer {
            attempt: 0,
            paired: crate::pairing::Paired {
                peer_cert: peer.certificate().clone(),
                fingerprint: peer.fingerprint(),
                name: "lawan".into(),
                pending: false,
            },
            perms: Perms::default(),
            make_controller: false,
            initiator: true,
            dialed: Some(dialed.parse().unwrap()),
        };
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
        eng.persist_peers().unwrap();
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
        assert!(close_error(&CloseWhy::Transport(io::ErrorKind::TimedOut))
            .unwrap()
            .contains("TimedOut"));
        assert_eq!(deny_text(DenyReason::Locked), "screen is locked");
        assert_eq!(end_text(EndReason::Revoked), "permission was revoked");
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
        })
        .unwrap();
        b.call(Cmd::ConfirmPairing {
            attempt: attempt_b,
            accept: true,
            perms: Perms::default(),
            make_controller: true,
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
            EngineEvent::State(s) if s.peers.iter().all(|p| p.id != b_peer || !p.online) => {
                Some(())
            }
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
        let t0 = u64::MAX / 2;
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
}
