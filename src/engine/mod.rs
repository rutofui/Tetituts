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

pub mod api;
pub mod control;
pub mod diagnostics;
use diagnostics::{ConnectionEvent, Event as Diagnostic};
pub mod net;
pub mod sharing;

mod capabilities;
mod commands;
mod control_events;
mod folder_drag;
mod hooks;
mod layout;
mod layout_profiles;
mod lifecycle;
mod network_events;
mod pairing;
mod paths;
mod peers;
mod roster;
mod sessions;
mod settings;
mod snapshots;
mod startup;

use capabilities::{local_os, sink_usable};
use lifecycle::Lifecycle;
use snapshots::SnapshotGate;
use startup::build;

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
    pub const EDGE_FAILED: &str = "edge_failed";
    /// Lease tujuan ditolak/diakhiri (untuk UI tujuan).
    pub const LEASE_ENDED: &str = "lease_berakhir";
    pub const REMOTE_BUTTON_INTERRUPTED: &str = "remote_button_interrupted";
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
    // OS error messages can include private paths. Only expose recovery steps.
    use io::ErrorKind;
    let action = match e.kind() {
        ErrorKind::PermissionDenied => "Check that Tetituts can write to its settings folder.",
        ErrorKind::ReadOnlyFilesystem => "The storage location is read-only.",
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "Free up space and try again.",
        ErrorKind::WouldBlock | ErrorKind::ResourceBusy => "The file is busy. Try again shortly.",
        _ => "Check available storage and write access, then try again.",
    };
    EngineError::new(
        api::codes::STORAGE,
        format!("Could not save changes. {action}"),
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
    /// Test synchronisation only. Count complete peer confirmations received
    /// during a local dialog without exposing their contents or altering I/O.
    #[cfg(any(test, feature = "testkit"))]
    pub buffered_pair_confirms: Arc<std::sync::atomic::AtomicU64>,
}

impl Default for EngineEnv {
    fn default() -> Self {
        EngineEnv {
            clock: Arc::new(SystemClock),
            net: NetTuning::default(),
            hooks: None,
            takeover_pause: control::TAKEOVER_PAUSE,
            os: None,
            #[cfg(any(test, feature = "testkit"))]
            buffered_pair_confirms: Default::default(),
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
    crate::priority::spawn("tetituts-engine", move || engine.run())?;
    Ok((handle, out_rx))
}

// ------------------------------------------------------------------ kanal aktor

/// Kapasitas kanal aktor. Penuh = pengirim (pump sesi, pekerja) menunggu:
/// backpressure disengaja. Aktor TIDAK pernah mengirim ke kanalnya sendiri
/// secara blocking (pakai `EvTx::wake` yang `try_send`).
pub(crate) const EV_CAPACITY: usize = 1024;

/// Pengamatan OS yang diteruskan thread penerus watcher.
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
    #[cfg(any(test, feature = "testkit"))]
    buffered_pair_confirms: Arc<std::sync::atomic::AtomicU64>,
    diagnostics: diagnostics::Diagnostics,
    tx: SyncSender<Ev>,
}

impl EvTx {
    pub fn channel() -> (EvTx, Receiver<Ev>) {
        let (tx, rx) = mpsc::sync_channel(EV_CAPACITY);
        (
            EvTx {
                tx,
                #[cfg(any(test, feature = "testkit"))]
                buffered_pair_confirms: Default::default(),
                diagnostics: Default::default(),
            },
            rx,
        )
    }

    /// Blocking bila kanal penuh. `false` bila aktor sudah berhenti.
    pub fn send(&self, ev: Ev) -> bool {
        self.tx.send(ev).is_ok()
    }
    pub fn net(&self, ev: NetEvent) -> bool {
        self.send(Ev::Net(ev))
    }
    /// The actor joins listeners synchronously. A full actor queue must not
    /// keep a listener waiting for the very thread that is joining it.
    fn net_until_stopped(&self, event: NetEvent, stop: &std::sync::atomic::AtomicBool) {
        use std::sync::{atomic::Ordering, mpsc::TrySendError};
        let mut event = Ev::Net(event);
        while !stop.load(Ordering::Acquire) {
            match self.tx.try_send(event) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => return,
                Err(TrySendError::Full(pending)) => {
                    event = pending;
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    pub fn ctl(&self, ev: CtlEvent) -> bool {
        self.diagnostics.control(&ev);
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
    fn to_controller(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool {
        self.ctl.to_controller(peer, gen, item)
    }
    fn to_target(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool {
        self.ctl.to_target(peer, gen, item)
    }
}

// ------------------------------------------------------------------ state aktor

/// Keadaan dial sesi satu peer tepercaya.
pub(crate) struct DialState {
    pub backoff: Backoff,
    /// Only the matching worker may complete or clear this attempt.
    pub inflight: Option<net::DialAttempt>,
    /// `Connect` eksplisit menunggu giliran (melewati backoff sekali).
    pub forced: bool,
    /// `Disconnect` eksplisit: tahan sesi sampai pengguna menyambungkannya kembali.
    pub hold: bool,
}

impl DialState {
    fn stop_retries(&self) {
        if let Some(attempt) = &self.inflight {
            attempt.stop_retries();
        }
    }
}

impl Drop for DialState {
    fn drop(&mut self) {
        self.stop_retries();
    }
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
    pub lease_class: RouteClass,
    pub rtt_ms: Option<u32>,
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
    pub sent_metadata: (String, String),
    /// Owned by this session. A replacement connection cannot inherit routes.
    pub advertised_routes: Vec<RosterView>,
    /// Peringkat `LayoutSync` terakhir yang dikirim pada sesi ini (hindari loop/duplikat).
    pub layout_sent: Option<layout_sync::LayoutRank>,
}

/// Satu peer tepercaya (state hidup; data tetap ada di `TrustStore`).
pub(crate) struct PeerEntry {
    pub id: DeviceId,
    pub live: Option<LiveSession>,
    paths: paths::Paths,
    pub dial: DialState,
    /// `Hello` terakhir (tampilan caps/monitor/label tetap ada saat offline).
    pub last_hello: Option<HelloInfo>,
    pub last_error: Option<String>,
    /// Sejak kapan entri `pending` (kedaluwarsa 10 menit, waktu `EngineClock`).
    pub pending_deadline: Option<Instant>,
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
/// How long remote input keeps this computer awake. The OS cannot be relied on to
/// count it, since the controlling computer captures its own mouse and keyboard.
/// A shared pointer holds its leases all day, so a lease alone means nothing here.
pub(crate) const AWAKE_AFTER_INPUT: Duration = Duration::from_secs(10 * 60);

/// Seluruh state aktor kecuali kait.
pub(crate) struct Core {
    drags: folder_drag::Drags,
    /// Revisi pengaturan untuk `AppState.settings_rev` dan pengaturan saat revisi terakhir.
    pub settings_rev: (u64, Option<Settings>),
    /// T2: tampilan berbagi terakhir dari kait (`transfers`, `clipboard`).
    pub share: Option<(Vec<api::TransferView>, api::ClipboardView)>,
    pub cfg: EngineConfig,
    pub env_takeover_pause: Duration,
    /// OS perangkat ini seperti diumumkan di `Hello`.
    pub os: Os,
    /// Pemegang pointer bersama menurut thread pengendali (`CtlEvent::Holder`).
    pub holder: Option<DeviceId>,
    pub id: DeviceId,
    pub clock: Arc<dyn EngineClock>,
    pub ev: EvTx,
    pub out: mpsc::Sender<EngineEvent>,
    pub store: Box<dyn Store>,
    pub trust: TrustStore,
    pub settings: Settings,
    pub layout: LayoutDoc,
    layout_profiles: layout_profiles::Profiles,
    pub peers: BTreeMap<DeviceId, PeerEntry>,
    pub net: Net,
    pub pairing: PairingFlow,
    pub ctl: Control,
    pub clipboard: Box<dyn ClipboardBackend>,
    pub monitors: Box<dyn MonitorProvider>,
    pub _session: Box<dyn SessionWatch>,
    pub permissions: Box<dyn OsPermissions>,
    pub power: Box<dyn PowerHint>,
    /// Keeps the app responsive while a session is open or a lease is active.
    pub power_guard: Option<Box<dyn Send>>,
    /// Blocks idle sleep while remote input or a transfer uses this computer.
    pub awake_guard: Option<Box<dyn Send>>,
    /// Last time input crossed a session in either direction.
    pub input_at: Option<Instant>,
    pub local_monitors: Vec<crate::proto::MonitorInfo>,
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
    last_local_caps: Option<Caps>,
    /// Give the first background mDNS search a chance before auto-dialing Tailscale.
    lan_startup_until: Option<Instant>,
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
    /// The source can report static capabilities after its worker stops.
    capture: Option<api::CaptureStatus>,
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
pub(crate) struct Engine {
    lifecycle: Lifecycle,
    stop_reply: Option<api::ReplyTx>,
    pub core: Core,
    pub hooks: Box<dyn SharingHooks>,
    pub rx: Receiver<Ev>,
}

// ------------------------------------------------------------------ fungsi murni

fn clamp_monitor_ids(list: &mut [MonitorInfo]) {
    for m in list {
        m.id = clamp_bytes(&m.id, MAX_MONITOR_ID_BYTES);
    }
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

/// Sisa umur `pending` (detik) berdasarkan `added_at` (detik epoch) dan jam dinding;
/// dipakai saat start agar restart tidak memperpanjang 10 menit.
#[cfg(test)]
pub(crate) fn pending_age(added_at_secs: u64, now_secs: u64) -> Duration {
    Duration::from_secs(now_secs.saturating_sub(added_at_secs))
}

/// `true` bila entri `pending` sejak `since` sudah melewati [`PENDING_TTL`].
#[cfg(test)]
pub(crate) fn pending_expired(since: Instant, now: Instant) -> bool {
    now >= since + PENDING_TTL
}

/// Only addresses entered by the user count toward the manual limit.
pub(crate) fn manual_full(addresses: &[String], target: &RouteTarget) -> bool {
    if matches!(target, RouteTarget::Ble(_)) {
        return false;
    }
    let canon = target.to_string();
    let manual = addresses
        .iter()
        .filter(|a| {
            !a.starts_with("ble://")
                && !a
                    .strip_prefix(REMEMBERED_PREFIX)
                    .is_some_and(|rest| rest.parse::<RouteTarget>().is_ok())
        })
        .collect::<Vec<_>>();
    !manual.iter().any(|a| **a == canon) && manual.len() >= MAX_MANUAL_TARGETS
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

fn lease_class(
    kind: Option<RouteKind>,
    class: RouteClass,
    remote: Option<SocketAddr>,
) -> RouteClass {
    if kind == Some(RouteKind::Tailscale)
        || remote.is_some_and(|addr| is_tailscale_addr(addr.ip().to_canonical()))
    {
        RouteClass::Slow
    } else {
        class
    }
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
    let effective_class = lease_class(route_kind, class, remote);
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

fn min_opt(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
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
        if !self.lifecycle.fenced() {
            d = min_opt(d, c.net.ble_deadline());
        }
        d = min_opt(d, Some(c.last_os_poll.map_or(now, |t| t + OS_PERM_POLL)));
        if c.net.tailscale_auto().is_some() {
            d = min_opt(d, Some(c.ts_next.unwrap_or(now)));
        }
        let mut any_live = false;
        for e in c.peers.values() {
            if !self.lifecycle.fenced() {
                d = min_opt(d, e.paths.deadline());
            }
            if let Some(s) = e.pending_deadline {
                d = min_opt(d, Some(s));
            }
            any_live |= e.live.is_some();
            d = min_opt(d, self.next_dial_at(e, now));
        }
        if self.lifecycle.waiting() {
            d = min_opt(d, Some(now + Duration::from_millis(10)));
        }
        if !self.lifecycle.fenced() && (any_live || self.hooks.lifecycle_busy()) {
            d = min_opt(d, Some(c.last_hook_tick.map_or(now, |t| t + HOOK_TICK)));
        }
        d
    }

    /// Peer yang boleh di-dial (terlepas dari backoff).
    fn dial_candidate(&self, e: &PeerEntry) -> bool {
        if self.lifecycle.fenced()
            || e.dial.hold
            || e.live.is_some()
            || e.dial.inflight.is_some()
            || e.paths.recovering()
        {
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

    // The wake-up and the actual dial must respect the same deadline. In
    // particular, a forced reconnect waiting for discovery must not busy-loop.
    fn next_dial_at(&self, e: &PeerEntry, now: Instant) -> Option<Instant> {
        if !self.dial_candidate(e) {
            return None;
        }
        let (retry, startup) = if e.dial.forced || self.core.net.has_ble_hint(e.id) {
            (now, None)
        } else {
            (
                e.dial.backoff.next_at().unwrap_or(now),
                self.core.lan_startup_until,
            )
        };
        Some(retry.max(self.core.net.lan_ready_at(e.id, now, startup)))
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
                "This computer is not set to control other computers.",
            ))
        }
    }

    fn unix_secs(&self) -> u64 {
        self.core.clock.unix_ms() / 1000
    }

    // ---- tick ----

    fn tick(&mut self, now: Instant) {
        let outs = self.core.pairing.tick(now);
        if !outs.is_empty() {
            self.apply_pairing(outs);
        }
        self.expire_pending(now);
        self.poll_os(now);
        self.recover_bluetooth(now);
        self.manage_paths(now);
        self.maybe_dial(now);
        self.auto_probe_tailscale(now);
        let any_live = self.core.peers.values().any(|e| e.live.is_some());
        self.poll_fence();
        if !self.lifecycle.fenced()
            && (any_live || self.hooks.lifecycle_busy())
            && self
                .core
                .last_hook_tick
                .is_none_or(|t| now >= t + HOOK_TICK)
        {
            self.core.last_hook_tick = Some(now);
            self.call_hooks(|h, cx| h.tick(cx, now));
        }
        self.update_awake_guard(now);
        if self.core.peers_dirty {
            self.core.peers_dirty = false;
            self.sync_metadata();
            self.sync_rosters();
        }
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
