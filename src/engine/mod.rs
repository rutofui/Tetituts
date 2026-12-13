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
//! Aktor memiliki seluruh state non-jalur-panas (`Core`) dan kait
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

mod layout;
mod pairing;
mod peers;
mod sessions;
mod settings;
mod snapshots;

pub(crate) use peers::load_trust;
pub(crate) use settings::{
    effective_settings, shared_mode, shared_only, source_runs, validate_settings,
};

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
        pending_focus_request: None,
        focus_request_finished: None,
        broadcast: None,
        broadcast_finished: 0,
        incoming: None,
        shared_incoming: BTreeMap::new(),
        shared_focus: None,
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
    pending_focus_request: Option<u64>,
    focus_request_finished: Option<u64>,
    pub broadcast: Option<BroadcastInfo>,
    broadcast_finished: u64,
    /// Lease masuk aktif di tujuan (peer, generasi, tujuan).
    pub incoming: Option<(DeviceId, u64, LeasePurpose)>,
    /// Lease masuk pointer bersama (peer -> generasi): bisa beberapa
    /// serentak. Tidak mengisi `controlled_by` dan tidak memunculkan Notice;
    /// dihitung untuk power guard dan `lease_active`.
    pub shared_incoming: BTreeMap<DeviceId, u64>,
    /// The one shared Focus lease published to sharing hooks. Its rights
    /// can expire while the target is still retrying physical key releases.
    shared_focus: Option<(DeviceId, u64)>,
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
        caps |=
            Caps::FILE_RECEIVE | Caps::FILE_SEND | Caps::CLIP_PREPARE_PROGRESS | Caps::CLIP_MESH;
    }
    if sink_usable(sink) || source.pointer_observe || source.barriers {
        caps |= Caps::LAYOUT_SYNC;
    }
    caps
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
    // Surface Stop even while the router is retiring a previous remote lease.
    // Only confirmed grants count as recipients.
    let members: &[DeviceId] = match view {
        FocusView::Local | FocusView::Peer(_) if bc.is_some() => &[],
        FocusView::Local => return FocusState::local(),
        FocusView::Peer(p) => return FocusState::remote(*p),
        FocusView::Broadcast { members } => members,
    };
    FocusState {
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
            Cmd::Focus(target) => self.cmd_focus(target, None),
            Cmd::RequestFocus { peer, request_id } => {
                self.cmd_focus(api::FocusTarget::Peer(peer), Some(request_id))
            }
            Cmd::TakeOver => self.cmd_take_over(),
            Cmd::BroadcastStart { members, mode } => self.cmd_broadcast_start(members, mode),
            Cmd::BroadcastStop => self.cmd_broadcast_stop(),
            Cmd::BrowseLan(on) => self.cmd_browse_lan(on),
            Cmd::BrowseBle(on) => self.cmd_browse_ble(on),
            Cmd::ProbeTailscale => self.cmd_probe_tailscale(),
            Cmd::Diagnose { endpoint } => self.cmd_diagnose(endpoint),
            Cmd::UpdateSettings(settings) => self.cmd_update_settings(settings),
            Cmd::PatchSettings(patch) => self.cmd_patch_settings(*patch),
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

    // ---- perintah (satu metode per perintah; urutan rinci di dokumen desain) ----

    fn cmd_focus(
        &mut self,
        target: api::FocusTarget,
        request_id: Option<u64>,
    ) -> Result<Reply, EngineError> {
        // Pointer bersama: non-pengendali pun boleh menarik fokus kembali ke lokal.
        if !(shared_mode(&self.core.settings) && matches!(target, api::FocusTarget::Local)) {
            self.require_controller()?;
        }
        if let api::FocusTarget::Peer(p) = &target {
            self.require_peer(p)?;
        }
        if request_id.is_some() {
            self.core.pending_focus_request = request_id;
        }
        self.ctl_cmd(CtlCmd::Focus(target, request_id));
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

    fn cmd_shutdown(&mut self) -> Result<Reply, EngineError> {
        self.core.shutting_down = true;
        Ok(Reply::Done)
    }

    fn cmd_sharing(&mut self, cmd: Cmd) -> Result<Reply, EngineError> {
        match &cmd {
            Cmd::ClipboardSend { peer } => {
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
                self.core.broadcast_finished = self.core.broadcast_finished.max(attempt);
                if self
                    .core
                    .broadcast
                    .as_ref()
                    .is_some_and(|bc| bc.attempt == attempt)
                {
                    self.core.broadcast = None;
                }
                self.dirty();
            }
            CtlEvent::FocusRequestFinished(id) => {
                // Snapshots can combine a Busy denial with an older lease ending.
                if self.core.pending_focus_request == Some(id) {
                    self.core.pending_focus_request = None;
                    self.core.focus_request_finished = Some(id);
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
        if self.core.shared_incoming.get(&peer) == Some(&gen) {
            self.core.shared_incoming.remove(&peer);
            self.end_shared_focus(peer, gen);
        }
    }

    fn end_shared_focus(&mut self, peer: DeviceId, gen: u64) {
        if self.core.shared_focus == Some((peer, gen)) {
            self.core.shared_focus = None;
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
                    self.core.shared_incoming.insert(peer, gen);
                    if purpose == LeasePurpose::Focus && self.core.incoming.is_none() {
                        self.core.shared_focus = Some((peer, gen));
                        self.call_hooks(|h, cx| {
                            h.on_target_lease_changed(cx, Some((peer, purpose)))
                        });
                    }
                    self.update_power_guard();
                    self.dirty();
                    return;
                }
                self.core.shared_focus = None;
                self.core.incoming = Some((peer, gen, purpose));
                self.core.controlled_by = Some(ControlledBy {
                    peer,
                    broadcast: matches!(purpose, LeasePurpose::Broadcast { .. }),
                });
                self.call_hooks(|h, cx| h.on_target_lease_changed(cx, Some((peer, purpose))));
            }
            TargetEvent::SharedFocusEnded { peer, gen } => self.end_shared_focus(peer, gen),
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
mod tests;
