//! Tipe API engine dan bentuk IPC.
//!
//! Aturan serialisasi K-5 untuk semua tipe yang melintasi IPC: nama bidang
//! `snake_case`; enum bertanda `{ "type": "<varian_snake_case>", ... }`;
//! `DeviceId`/`OfferId` = string hex huruf kecil (64/32 karakter) lewat
//! [`hexid`]; `u64` ukuran/penghitung = angka JSON (< 2^53); tipe proto yang
//! externally tagged (postcard) dibungkus tipe view di sini.
//!
//! - `attempt` dan `req` adalah penghitung `u64` yang diterbitkan berurutan
//!   dari 1 dan dikirim sebagai angka JSON (< 2^53).
//! - Varian `Reply` bermuatan memakai bidang bernama (`Attempt { attempt }`,
//!   `Offer { offer }`) agar bentuk bertanda `type` sah; `Reply::Count` ditambah
//!   (aditif) untuk `identify_monitors -> { count }`.
//! - `EngineCommand` tidak ber-serde: lapisan `desktop/src/cmd_*.rs` memetakan
//!   argumen IPC ke perintah. Tipe argumen kecil (`Endpoint`, `EntryAction`,
//!   `ResolveAction` (argumen `transfer_resolve`), `FocusTarget`,
//!   `BroadcastMember`) ber-serde sesuai tabel K-5.
//! - `EngineEvent` hanya `Serialize` (`Notice.code` adalah `&'static str`).
//! - `TransferState::Done.entries` memakai `Vec<EntryResult>` (objek
//!   `{ entry, outcome }`) dengan `EntryOutcomeView` bertanda `type`.
//! - `RouteView`/`ConflictView` berasal dari `layout_doc` (`ConflictView` =
//!   alias `Conflict`).
//! - `EngineError` berbentuk `{ code, message }` dengan `code` string.

use crate::broadcast::Mode;
use crate::link::{ControlBinding, SendError};
use crate::ports::{ClipboardBackend, PermStatus};
use crate::proto::{
    Caps, DeviceId, EntryOutcome, LeasePurpose, Message, MonitorInfo, OfferId, Os, Perms,
};
use crate::router::EdgeHold;
use crate::transport::Connection;
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::any::Any;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod edge;
pub use edge::*;
mod file_edge;
pub use crate::layout_doc::hexid;
pub use crate::layout_doc::{
    Conflict, DeviceRef, LayoutDoc, LayoutSyncMeta, MonitorRef, RouteView, SideName,
};
pub use crate::ports::Chord;
pub use crate::proto::{
    FocusTarget, FocusView, LeaseTiming, Limits, RouteClass, RouteKind, LEASE_FAST_DEFAULT,
    LEASE_SLOW_DEFAULT,
};
pub use file_edge::{DragNotice, FileEdge, FileOptions};

/// The sender and the receiving file manager share a confirmation window
/// after button-up. A live preview has a shorter heartbeat timeout.
pub const FOLDER_DROP_WAIT: Duration = Duration::from_secs(5);
pub const FOLDER_PREVIEW_IDLE: Duration = Duration::from_secs(2);

/// Alias nama K-4: tampilan konflik = `layout_doc::Conflict`.
pub type ConflictView = Conflict;

/// Port bawaan (plan asal).
pub const DEFAULT_PORT: u16 = 24832;
/// Versi berkas `settings.json`.
pub const SETTINGS_VERSION: u32 = 1;

// ---------------------------------------------------------------- Caps (IPC)

/// `Caps` di IPC: larik nama huruf kecil (`["control_target", "clip_text"]`),
/// bukan string bitflags.
pub mod caps_names {
    use super::*;

    pub fn serialize<S: Serializer>(caps: &Caps, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(caps.iter_names().map(|(n, _)| n.to_ascii_lowercase()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Caps, D::Error> {
        let mut out = Caps::empty();
        for name in Vec::<String>::deserialize(d)? {
            let flag = Caps::from_name(&name.to_ascii_uppercase())
                .ok_or_else(|| de::Error::custom(format!("Unrecognized capability: {name}")))?;
            out |= flag;
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- konfigurasi

// `Chord` didefinisikan di `crate::ports` (murni, dipakai capture platform
// tanpa `net`; N-1) dan di-re-export di atas.

/// Satu sel matriks dukungan (`desktop/support-matrix.json`). Semua string
/// agar WS-02/WS-80 bebas menambah nilai (mis. status `pending-validation`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportCell {
    pub os: String,
    pub role: String,
    pub feature: String,
    pub route: String,
    pub status: String,
}

/// Kait uji engine. Kosong tanpa fitur `dev-hooks`.
#[cfg(not(feature = "dev-hooks"))]
#[derive(Clone, Debug, Default)]
pub struct DevHooks {}

/// Kait uji engine: hanya yang relevan bagi engine. Kait adaptor
/// (`TETITUTS_SINK`, `TETITUTS_CLIPBOARD`, `TETITUTS_SOURCE`) dipasang desktop
/// lewat `Adapters`; `TETITUTS_REQUIRE_TCC` dan `--self-test` milik desktop.
#[cfg(feature = "dev-hooks")]
#[derive(Clone, Debug, Default)]
pub struct DevHooks {
    /// `TETITUTS_LATENCY_LOG`: berkas log `(lease, seq, cap waktu monotonik ns)`.
    pub latency_log: Option<PathBuf>,
    /// `TETITUTS_CAPTURE_MAX_SECS`: watchdog capture. Nilai ini TIDAK dibaca
    /// capture platform sendiri: engine menyerahkannya lewat
    /// `ports::CaptureControl::set_watchdog` setiap kali `InputSource::start`
    /// berhasil. `tetituts-selftest` (tanpa engine) memanggil metode yang sama.
    pub capture_max_secs: Option<u64>,
}

/// An optional lazy factory. The returned transport opens radios only on
/// its own worker, never on the settings or UI thread.
pub type BleFactory = fn() -> io::Result<Box<dyn crate::ports::BleTransport>>;

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub diagnostics: super::diagnostics::Diagnostics,
    pub name: String,
    pub port: u16,
    pub profile: String,
    pub controller: bool,
    pub receive_dir: PathBuf,
    pub cache_dir: PathBuf,
    /// (masa, heartbeat, tenggat grant) per kelas rute.
    pub lease_fast: LeaseTiming,
    pub lease_slow: LeaseTiming,
    pub chord: Chord,
    pub edge_hold: EdgeHold,
    /// Termasuk batas file per kelas rute.
    pub limits: Limits,
    /// Dari `desktop/support-matrix.json`.
    pub support: Vec<SupportCell>,
    /// Graphical session selected by the desktop at startup. Independent of
    /// the WebView user agent and the saved preferences for the next launch.
    pub desktop: Option<DesktopBackend>,
    pub ble_factory: Option<BleFactory>,
    pub folder_drag: Option<mpsc::SyncSender<DragNotice>>,
    /// Kosong tanpa `dev-hooks`.
    pub hooks: DevHooks,
}

impl EngineConfig {
    /// Konfigurasi dengan nilai bawaan aman (pengendali mati, lease D-05).
    pub fn new(
        name: impl Into<String>,
        port: u16,
        profile: impl Into<String>,
        receive_dir: PathBuf,
        cache_dir: PathBuf,
    ) -> Self {
        EngineConfig {
            diagnostics: Default::default(),
            name: name.into(),
            port,
            profile: profile.into(),
            controller: false,
            receive_dir,
            cache_dir,
            lease_fast: LEASE_FAST_DEFAULT,
            lease_slow: LEASE_SLOW_DEFAULT,
            chord: Chord::default(),
            edge_hold: EdgeHold::default(),
            limits: Limits::default(),
            support: Vec::new(),
            desktop: None,
            ble_factory: None,
            folder_drag: None,
            hooks: DevHooks::default(),
        }
    }

    pub fn lease_timing(&self, class: RouteClass) -> LeaseTiming {
        match class {
            RouteClass::Fast => self.lease_fast,
            RouteClass::Slow => self.lease_slow,
        }
    }
}

// ---------------------------------------------------------------- persistensi

mod settings_patch;
pub use settings_patch::{SettingEdit, SettingsPatch};

/// Desktop integrations require an explicit choice on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Integrations {
    pub drag_native: bool,
    pub ble: bool,
    pub wayland: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopSession {
    Macos,
    Windows,
    X11,
    Wayland,
    Headless,
}

impl DesktopSession {
    /// Capture limitations, not restrictions on the wire key vocabulary.
    /// macOS emits Caps Lock as flagsChanged, not a normal key down.
    pub fn unsupported_return_keys(self) -> &'static [&'static str] {
        match self {
            Self::Macos => &[
                "CapsLock",
                "Pause",
                "PrintScreen",
                "ScrollLock",
                "F21",
                "F22",
                "F23",
                "F24",
            ],
            Self::Windows | Self::X11 | Self::Wayland | Self::Headless => &[],
        }
    }

    pub fn supports_return_chord(self, chord: &Chord) -> bool {
        chord.is_valid() && !self.unsupported_return_keys().contains(&chord.key.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopBackend {
    pub session: DesktopSession,
    pub wayland: bool,
    pub ble: bool,
}

/// Radio roles are independent. Only expose categories, never OS error
/// strings which can contain adapter addresses and system object paths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BleStatus {
    #[default]
    Idle,
    Starting,
    Active,
    Unsupported,
    PermissionDenied,
    Unavailable,
    Interrupted,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleView {
    pub scan: BleStatus,
    pub scan_id: u64,
    pub advertising: BleStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendView {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named_profile: bool,
    #[serde(flatten)]
    pub desktop: DesktopBackend,
    pub radio: Option<BleView>,
    #[serde(with = "caps_names")]
    pub caps: Caps,
}

/// Colours of this computer's own window. Never sent to another computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// Follow the operating system.
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    fn is_system(&self) -> bool {
        *self == Theme::System
    }
}

/// `settings.json`. Bidang yang hilang di berkas memakai nilai bawaan
/// keamanan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub name: String,
    pub port: u16,
    pub listening: bool,
    pub controller: bool,
    pub receive_dir: PathBuf,
    pub chord: Chord,
    pub clipboard_paused: bool,
    pub auto_accept_files: bool,
    #[serde(skip_serializing_if = "is_true")]
    pub diagnostics: bool,
    pub autostart: bool,
    // Preserve the settings.json and K-5 wire key so a rollback also keeps
    // all three choices. The key is not a release or capability status.
    #[serde(rename = "experimental", alias = "integrations")]
    pub integrations: Integrations,
    /// Mode pointer bersama: satu kursor terlihat di seluruh perangkat.
    /// Tidak diserialkan selagi mati agar berkas/fixture lama tetap identik.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared_pointer: bool,
    /// Left out while it follows the system, like the two choices above.
    #[serde(skip_serializing_if = "Theme::is_system")]
    pub theme: Theme,
}

fn is_true(on: &bool) -> bool {
    *on
}

impl Settings {
    /// Nilai bawaan keamanan: `listening` hidup; `controller`,
    /// `auto_accept_files`, `autostart`, `clipboard_paused`, `shared_pointer`
    /// dan semua integrasi mati.
    pub fn secure_defaults(name: impl Into<String>, port: u16, receive_dir: PathBuf) -> Self {
        Settings {
            version: SETTINGS_VERSION,
            name: name.into(),
            port,
            listening: true,
            controller: false,
            receive_dir,
            chord: Chord::default(),
            clipboard_paused: false,
            auto_accept_files: false,
            diagnostics: true,
            autostart: false,
            integrations: Integrations::default(),
            shared_pointer: false,
            theme: Theme::System,
        }
    }
}

impl Default for Settings {
    /// Nama dan folder penerimaan kosong (diisi pemanggil); sisanya bawaan.
    fn default() -> Self {
        Settings::secure_defaults(String::new(), DEFAULT_PORT, PathBuf::new())
    }
}

fn default_true() -> bool {
    true
}

/// Satu entri `peers.json`. Tidak ada rahasia. `perms` dan entri
/// kepercayaan disimpan atomik bersama.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRecord {
    #[serde(with = "hexid::id32")]
    pub id: DeviceId,
    pub name: String,
    /// Sertifikat DER, Base64 standar.
    pub cert_b64: String,
    pub perms: Perms,
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Bawaan peer baru: hidup.
    #[serde(default = "default_true")]
    pub auto_connect: bool,
    /// Bawaan: mati.
    #[serde(default)]
    pub swap_ctrl_cmd: bool,
    /// This new pairing has not received its first Hello or an explicit
    /// keyboard preference yet. Absent on older, already configured peers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_peer_os: bool,
    #[serde(default, skip_serializing_if = "FileOptions::disabled")]
    pub files: FileOptions,
    /// Kept outside the older, strict FileOptions structure. Older apps
    /// must ignore a release-only edge, never convert it to a contact send.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub release_at_edge: bool,
    /// Pairing belum selesai dikonfirmasi.
    #[serde(default)]
    pub pending: bool,
    /// Detik sejak epoch Unix.
    #[serde(default)]
    pub added_at: u64,
}

/// Maximum number of monitor combinations retained per application profile.
pub const MAX_LAYOUT_PROFILES: usize = 24;

/// Isi penyimpanan saat start. `None` = berkas belum ada.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Persisted {
    pub peers: Vec<PeerRecord>,
    pub layout: Option<LayoutDoc>,
    /// Local monitor combinations, oldest first. Never included in LayoutSync.
    pub layout_profiles: Vec<LayoutDoc>,
    pub settings: Option<Settings>,
}

/// Penyimpanan konfigurasi (implementasi nyata: `desktop/src/store.rs`;
/// uji: `testkit::MemoryStore`). Semua `save_*` atomik dan sinkron.
pub trait Store: Send {
    fn load(&self) -> io::Result<Persisted>;
    fn save_peers(&self, peers: &[PeerRecord]) -> io::Result<()>;
    fn save_layout(&self, layout: &LayoutDoc) -> io::Result<()>;
    /// Commit the active layout and its local profiles together. Legacy stores
    /// can continue to persist only the current layout.
    fn save_layout_state(&self, layout: &LayoutDoc, _profiles: &[LayoutDoc]) -> io::Result<()> {
        self.save_layout(layout)
    }
    fn save_settings(&self, settings: &Settings) -> io::Result<()>;
    /// Commit a pairing that also enables the controller role. Stores must make
    /// both changes atomically recoverable before returning success.
    fn save_pairing(&self, _peers: &[PeerRecord], _settings: &Settings) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "This store cannot atomically save a pairing and controller role.",
        ))
    }
}

// ---------------------------------------------------------------- galat dan balasan

/// Kode galat yang diketahui (K-5 mewajibkan `{ code, message }`).
pub mod codes {
    pub const NOT_AVAILABLE: &str = "belum_tersedia";
    pub const ENGINE_STOPPED: &str = "engine_berhenti";
    pub const NOT_CONTROLLER: &str = "bukan_pengendali";
    pub const UNKNOWN_PEER: &str = "peer_tidak_dikenal";
    pub const NOT_PERMITTED: &str = "tidak_diizinkan";
    pub const INVALID_ARGUMENT: &str = "argumen_tidak_valid";
    pub const SETTINGS_CONFLICT: &str = "settings_conflict";
    pub const TIMEOUT: &str = "waktu_habis";
    pub const STORAGE: &str = "gagal_simpan";
    /// Alamat Manual ke-9 untuk satu peer ditolak (batas G2→G3, ERATA WS-53).
    pub const MANUAL_FULL: &str = "alamat_manual_penuh";
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineError {
    pub code: String,
    pub message: String,
}

impl EngineError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        EngineError {
            code: code.into(),
            message: message.into(),
        }
    }
    /// Engine belum berjalan (kerangka WS-00 / `EngineHandle::disconnected`).
    pub fn not_available() -> Self {
        Self::new(codes::NOT_AVAILABLE, "The engine is unavailable.")
    }
    pub fn bluetooth_unavailable() -> Self {
        Self::new("ble", "Bluetooth could not start. Check the adapter and Bluetooth access, then choose Find computers in Connect a computer to retry.")
    }
    pub fn stopped() -> Self {
        Self::new(codes::ENGINE_STOPPED, "The engine has stopped.")
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for EngineError {}

/// Satu monitor terdeteksi per perangkat (balasan `layout_get`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedMonitors {
    pub device: DeviceRef,
    pub monitors: Vec<MonitorInfo>,
}

/// Hasil perintah ("hasil perintah berasal dari `Reply`").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    EdgeAttempts {
        attempts: Vec<EdgeAttempt>,
    },
    LifecyclePermit {
        epoch: u64,
    },
    Done,
    /// `UpdateSettings -> { settings_rev }`: revisi pengaturan efektif sesudah perubahan
    /// diterapkan (sama dengan `AppState.settings_rev` snapshot yang memuatnya). Aditif.
    Settings {
        settings_rev: u64,
    },
    /// Panel menerima hasil penggabungan yang benar-benar tersimpan.
    SettingsPatched {
        settings_rev: u64,
        settings: Settings,
    },
    /// `pair_with -> { attempt }`.
    Attempt {
        attempt: u64,
    },
    /// `files_send -> { offer }`.
    Offer {
        #[serde(with = "hexid::id16")]
        offer: OfferId,
    },
    /// `identify_monitors -> { count }` (tambahan aditif).
    Count {
        count: u32,
    },
    /// `layout_get -> { doc, detected, routes, conflicts }`; `layout_apply`
    /// memakai varian yang sama.
    Layout {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<LayoutProfileView>,
        doc: LayoutDoc,
        detected: Vec<DetectedMonitors>,
        routes: Vec<RouteView>,
        conflicts: Vec<ConflictView>,
    },
}

// `FocusView`/`FocusTarget` didefinisikan di `crate::proto` (murni, dipakai
// `Router` WS-13; N-2) dan di-re-export di atas.

/// IPC: `{ "type": "ip", "value": "..." }` atau `{ "type": "ble", "value": "..." }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Endpoint {
    Ip(String),
    /// Id kandidat buram dari platform.
    Ble(String),
}

/// IPC: `{ "type": "rename", "name": "..." }`, `{ "type": "skip" }`, `{ "type": "retry" }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "name", rename_all = "snake_case")]
pub enum EntryAction {
    Rename(String),
    Skip,
    Retry,
}

/// Argumen IPC `transfer_resolve` (K-D5): satu keputusan per entri yang gagal/
/// konflik. JSON `{ "entry": "...", "action": { "type": "rename", "name": "x" } }`.
/// `EngineCommand::TransferResolve` memakai `(String, EntryAction)`; pakai
/// `From`/[`ResolveAction::into_pair`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolveAction {
    pub entry: String,
    pub action: EntryAction,
}

impl ResolveAction {
    pub fn into_pair(self) -> (String, EntryAction) {
        (self.entry, self.action)
    }
}

impl From<ResolveAction> for (String, EntryAction) {
    fn from(r: ResolveAction) -> Self {
        r.into_pair()
    }
}

impl From<(String, EntryAction)> for ResolveAction {
    fn from((entry, action): (String, EntryAction)) -> Self {
        Self { entry, action }
    }
}

/// Anggota Broadcast di IPC (`{ peer, monitor }`); `EngineCommand` memakai
/// tuple `(DeviceId, u16)` sesuai K-4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroadcastMember {
    #[serde(with = "hexid::id32")]
    pub peer: DeviceId,
    pub monitor: u16,
}

/// The user reviewed this monitor on this connection. Only the existing
/// peer-local monitor index is transmitted to the receiving computer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayReview {
    pub session: String,
    pub monitor_id: String,
}

impl From<BroadcastMember> for (DeviceId, u16) {
    fn from(m: BroadcastMember) -> Self {
        (m.peer, m.monitor)
    }
}

impl From<(DeviceId, u16)> for BroadcastMember {
    fn from((peer, monitor): (DeviceId, u16)) -> Self {
        BroadcastMember { peer, monitor }
    }
}

/// `broadcast::Mode` di IPC: `"keyboard" | "pointer" | "both"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BroadcastModeView {
    Keyboard,
    Pointer,
    Both,
}

impl From<Mode> for BroadcastModeView {
    fn from(m: Mode) -> Self {
        match m {
            Mode::Keyboard => BroadcastModeView::Keyboard,
            Mode::Pointer => BroadcastModeView::Pointer,
            Mode::Both => BroadcastModeView::Both,
        }
    }
}

impl From<BroadcastModeView> for Mode {
    fn from(m: BroadcastModeView) -> Self {
        match m {
            BroadcastModeView::Keyboard => Mode::Keyboard,
            BroadcastModeView::Pointer => Mode::Pointer,
            BroadcastModeView::Both => Mode::Both,
        }
    }
}

/// Suggested uses sent by the initiator. These are never permission grants.
/// Clipboard text and file offers go from initiator to receiver. A `_return`
/// field asks for the opposite direction as well, never on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairingRequest {
    pub control: bool,
    pub clipboard: bool,
    pub files: bool,
    pub shared_pointer: bool,
    pub clipboard_return: bool,
    pub files_return: bool,
}

impl PairingRequest {
    /// One kind of control, and a return direction only next to its feature.
    pub(crate) fn is_consistent(&self) -> bool {
        !(self.control && self.shared_pointer)
            && (self.clipboard || !self.clipboard_return)
            && (self.files || !self.files_return)
    }
}

/// A desktop edit replaces only the group the user reviewed. Compare
/// against the actor's current copy before committing or changing access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerEdit {
    Permissions(SettingEdit<Perms>),
    Connection {
        auto_connect: SettingEdit<bool>,
        swap_ctrl_cmd: SettingEdit<bool>,
    },
    Files(SettingEdit<FileOptions>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    GetEdgeAttempts,
    /// Local desktop action. Mark the write as ours so automatic sharing ignores it.
    CopyDiagnostics(String),
    AcquireLifecycle,
    ReleaseLifecycle(u64),
    ShutdownLifecycle(u64),
    SetListening(bool),
    /// Retry the reviewed port only while incoming connections remain enabled.
    RetryListening(u16),
    /// Restart advertising on the active listener without rebinding TCP.
    RetryBluetooth,
    /// Jendela 60 detik, aksi eksplisit.
    OpenPairing,
    ClosePairing,
    /// Re-emit the current comparison and review to a reloaded local UI.
    RefreshPairing,
    PairWith {
        endpoint: Endpoint,
    },
    /// Local UI approval. A first pairing expects no saved permissions.
    /// A repeat pairing must include exactly the grants displayed for review.
    AcceptPairing {
        attempt: u64,
        before: Option<Perms>,
        perms: Perms,
        make_controller: bool,
        request: Option<PairingRequest>,
    },
    /// Disimpan atomik bersama entri kepercayaan.
    ConfirmPairing {
        attempt: u64,
        accept: bool,
        perms: Perms,
        make_controller: bool,
        request: Option<PairingRequest>,
    },
    Connect {
        peer: DeviceId,
    },
    Disconnect {
        peer: DeviceId,
    },
    Forget {
        peer: DeviceId,
    },
    EditPeer {
        peer: DeviceId,
        edit: PeerEdit,
    },
    SetPerms {
        peer: DeviceId,
        perms: Perms,
    },
    SetPeerOptions {
        peer: DeviceId,
        auto_connect: bool,
        swap_ctrl_cmd: bool,
    },
    SetFileOptions {
        peer: DeviceId,
        files: FileOptions,
    },
    SetController(bool),
    /// `GetLayout` dan `ApplyLayout` dibalas `Reply::Layout`.
    GetLayout,
    PreviewLayout {
        req: u64,
        doc: LayoutDoc,
    },
    ApplyLayout(LayoutDoc),
    /// Commit an editor draft only if the complete document it started from is still current.
    ApplyLayoutIfCurrent {
        base: LayoutDoc,
        base_detected: Option<Vec<DetectedMonitors>>,
        doc: LayoutDoc,
    },
    Identify,
    Focus(FocusTarget),
    /// Desktop request tracked through asynchronous grant, denial or cancellation.
    RequestFocus {
        peer: DeviceId,
        request_id: u64,
    },
    TakeOver,
    /// Restart only an enabled input adapter whose last attempt failed.
    RetryCapture,
    /// Request access again after the desktop closed or denied a session.
    RetryRemoteInput,
    /// `members`: (peer, indeks monitor tujuan).
    BroadcastStart {
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
    BroadcastReviewed {
        members: Vec<(BroadcastMember, DisplayReview)>,
        mode: Mode,
    },
    BroadcastStop,
    ClipboardSend {
        peer: DeviceId,
    },
    ClipboardSendOnSession {
        peer: DeviceId,
        session: u64,
    },
    /// Returns `SettingsPatched` with the revision of this clipboard policy.
    ClipboardPause(bool),
    SendFiles {
        peer: DeviceId,
        paths: Vec<PathBuf>,
    },
    /// The user reviewed a specific route. Reject a switch between direct
    /// delivery and a controller relay while that request was in flight.
    SendFilesOnRoute {
        peer: DeviceId,
        paths: Vec<PathBuf>,
        relayed: bool,
    },
    /// A desktop draft reviewed on one connection with a visible folder label.
    SendReviewedFiles {
        peer: DeviceId,
        paths: Vec<PathBuf>,
        via: Option<RelayRoute>,
        review: FileReview,
    },
    /// Local-only commands. No webview can provide a destination path.
    SendGesture {
        edge: Box<FileEdge>,
        offer: OfferId,
        event: crate::proto::FolderGesture,
    },
    AnswerGesture {
        notice: Box<DragNotice>,
        folder: Option<PathBuf>,
    },
    SendDroppedFiles {
        edge: Box<FileEdge>,
        offer: OfferId,
        paths: Vec<PathBuf>,
    },
    /// Only the local native drag adapter creates this command.
    SendEdgeFiles {
        edge: Box<FileEdge>,
        paths: Vec<PathBuf>,
    },
    /// Relay selected from a particular controller session, validated by the actor.
    SendFilesVia {
        peer: DeviceId,
        paths: Vec<PathBuf>,
        via: RelayRoute,
    },
    AnswerTransfer {
        offer: OfferId,
        token: String,
        accept: bool,
    },
    ResolveTransfer {
        offer: OfferId,
        actions: Vec<(String, EntryAction)>,
    },
    CancelTransfer {
        offer: OfferId,
    },
    BrowseLan(bool),
    /// Restart an empty search explicitly requested by the user.
    RefreshLan,
    BrowseBle(bool),
    ProbeTailscale,
    Diagnose {
        endpoint: String,
    },
    /// A desktop check that may overlap an earlier check of the same address.
    RequestDiagnosis {
        endpoint: String,
        request_id: u64,
    },
    UpdateSettings(Settings),
    PatchSettings(Box<SettingsPatch>),
    Shutdown,
}

// ---------------------------------------------------------------- transfer

/// `EntryOutcome` untuk IPC (enum proto externally tagged).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntryOutcomeView {
    Published { renamed: Option<String> },
    Skipped,
    Failed,
}

impl From<&EntryOutcome> for EntryOutcomeView {
    fn from(o: &EntryOutcome) -> Self {
        match o {
            EntryOutcome::Published { renamed } => EntryOutcomeView::Published {
                renamed: renamed.clone(),
            },
            EntryOutcome::Skipped => EntryOutcomeView::Skipped,
            EntryOutcome::Failed => EntryOutcomeView::Failed,
        }
    }
}

impl From<EntryOutcome> for EntryOutcomeView {
    fn from(o: EntryOutcome) -> Self {
        (&o).into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryResult {
    /// Path relatif entri tingkat atas.
    pub entry: String,
    pub outcome: EntryOutcomeView,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransferState {
    /// Waiting for a local transfer slot.
    Queued,
    /// The sender is scanning files before making an offer.
    Preparing,
    Offered,
    Accepted,
    Running,
    /// Putus, dapat dilanjutkan.
    Suspended,
    Verified,
    Conflict {
        entries: Vec<String>,
    },
    Done {
        entries: Vec<EntryResult>,
    },
    Failed {
        why: String,
    },
    Cancelled,
    /// An offer was turned down before any file data was sent.
    Declined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Send,
    Receive,
}

// ---------------------------------------------------------------- diagnosis

/// Kategori galat untuk UI dan saran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagCode {
    /// Tulisan endpoint tidak sah (format, port).
    InvalidEndpoint,
    /// Nama gagal diurai.
    NameNotResolved,
    /// Nama diurai tetapi tanpa alamat.
    NoAddresses,
    /// Habis waktu (urai nama, sambung, atau jabat tangan).
    Timeout,
    /// Koneksi ditolak: layanan tujuan belum aktif atau port tertutup.
    Refused,
    /// Tidak ada rute/jaringan ke tujuan.
    Unreachable,
    /// Koneksi diputus lawan.
    Reset,
    /// Diblokir kebijakan lokal/firewall.
    PermissionDenied,
    /// Jabat tangan gagal (bukan Tetituts, ALPN, atau TLS).
    HandshakeFailed,
    /// Identitas lawan tidak cocok atau belum dipasangkan.
    UntrustedPeer,
    /// Lainnya.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagStatus {
    Ok,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagStep {
    /// Nama langkah: `resolve`, `tcp`, `tls`, `trust`, ...
    pub name: String,
    pub status: DiagStatus,
    /// Teks lengkap untuk klien lama, termasuk saran bila langkah gagal.
    pub detail: String,
    pub elapsed_ms: u64,
    /// Hanya untuk kegagalan. Hasil lama tetap dapat dibaca melalui `detail`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<DiagCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
}

impl DiagStep {
    pub fn new(
        name: impl Into<String>,
        status: DiagStatus,
        detail: impl Into<String>,
        elapsed_ms: u64,
    ) -> Self {
        Self {
            name: name.into(),
            status,
            detail: detail.into(),
            elapsed_ms,
            code: None,
            message: None,
            advice: None,
        }
    }
}

// ---------------------------------------------------------------- AppState

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TailscaleState {
    Unknown,
    Absent,
    Stopped,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleView {
    pub state: TailscaleState,
    pub addresses: Vec<String>,
    /// Keterangan keadaan dari `tailscale status` (mis. "NeedsLogin"); aditif batas
    /// G2→G3, dihilangkan dari JSON bila `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeView {
    pub name: String,
    #[serde(with = "hexid::id32")]
    pub id: DeviceId,
    pub listening: bool,
    pub port: u16,
    pub controller: bool,
    pub addresses: Vec<String>,
    pub tailscale: TailscaleView,
}

// `RouteKind` didefinisikan di `crate::proto` (murni, dipakai `RouteBook` WS-16).

/// Rute aktif ke peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRoute {
    /// A measured keepalive bucket, only for the active session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u32>,
    /// Tailscale status for the current socket. Unknown is not proof of relay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<bool>,
    pub kind: RouteKind,
    /// Control lease timing, which can be conservative even for a direct path.
    pub class: RouteClass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerOptions {
    #[serde(default, skip_serializing_if = "FileOptions::disabled")]
    pub files: FileOptions,
    pub auto_connect: bool,
    pub swap_ctrl_cmd: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerView {
    /// Local connection generation. Never taken from a WebView or a peer.
    #[serde(skip)]
    pub edge_session: Option<u64>,
    /// Opaque connection revision for review in the desktop. The actor checks
    /// it against the live session, never as an authority to send anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(with = "hexid::id32")]
    pub id: DeviceId,
    pub name: String,
    pub online: bool,
    pub pending_pair: bool,
    /// `null` bila offline.
    pub route: Option<PeerRoute>,
    /// Other authenticated transports with a recent keepalive reply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standby_routes: Vec<RouteKind>,
    pub addresses: Vec<String>,
    /// Yang saya izinkan.
    pub my_perms: Perms,
    /// Yang lawan izinkan.
    pub their_perms: Perms,
    pub options: PeerOptions,
    #[serde(with = "caps_names")]
    pub caps: Caps,
    pub monitors: Vec<MonitorInfo>,
    pub receive_label: String,
    pub last_error: Option<String>,
    /// Sistem operasi lawan bila sudah `Hello`.
    pub os: Option<Os>,
    /// Belum terhubung, tetapi engine sedang atau akan mencoba menyambung (dial
    /// berjalan, `Connect` eksplisit menunggu, atau sambung otomatis tanpa `hold`).
    /// Aditif; dihilangkan dari JSON bila `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connecting: bool,
}

/// The label is display metadata only. Never interpret it as a path.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileReview {
    pub session: String,
    pub receive_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayRoute {
    #[serde(with = "hexid::id32")]
    pub controller: DeviceId,
    /// Decimal generation kept opaque to JS (u64 exceeds Number precision).
    pub session: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<RelayRoute>,
    #[serde(with = "hexid::id32")]
    pub id: DeviceId,
    pub name: String,
    pub files_receive: bool,
    pub receive_label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSource {
    Lan,
    Tailscale,
    Ble,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateView {
    pub name: String,
    pub addresses: Vec<String>,
    pub source: CandidateSource,
    /// Perkiraan: perangkat ini sudah dipasangkan.
    pub paired_hint: bool,
    /// Id kandidat buram (hanya `source = ble`), untuk `Endpoint::Ble`.
    pub ble_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusMode {
    Local,
    Remote,
    Broadcast,
}

/// `focus { mode, peer?, members? }`. `peer` hanya pada `remote`; `members` dan
/// `broadcast_mode` hanya pada `broadcast`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusState {
    pub mode: FocusMode,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "hexid::id32_opt"
    )]
    pub peer: Option<DeviceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<BroadcastMember>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast_mode: Option<BroadcastModeView>,
    /// Anggota yang dikeluarkan dari Broadcast ini (gagal/kedaluwarsa) sementara
    /// yang lain lanjut; hanya pada `broadcast`. Aditif batas G2→G3, dihilangkan
    /// dari JSON bila kosong.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "hexid::id32_vec"
    )]
    pub evicted: Vec<DeviceId>,
}

impl FocusState {
    pub fn local() -> Self {
        FocusState {
            mode: FocusMode::Local,
            peer: None,
            members: None,
            broadcast_mode: None,
            evicted: Vec::new(),
        }
    }
    pub fn remote(peer: DeviceId) -> Self {
        FocusState {
            mode: FocusMode::Remote,
            peer: Some(peer),
            members: None,
            broadcast_mode: None,
            evicted: Vec::new(),
        }
    }
}

/// Siapa yang sedang mengendalikan perangkat ini (bila ada).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlledBy {
    #[serde(with = "hexid::id32")]
    pub peer: DeviceId,
    pub broadcast: bool,
}

/// Perangkat bernama untuk asal/penerima (`{ device, name }`; `device` hex).
/// UI membandingkan dengan peer lewat `device`, bukan nama.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerName {
    #[serde(with = "hexid::id32")]
    pub device: DeviceId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialTransfer {
    /// Number of top-level entries in the original offer.
    pub total: usize,
    /// Only entries whose publication is final.
    pub entries: Vec<EntryResult>,
    /// Top-level names still pending when publication stopped. These are
    /// local display data only, never receipts for opening or dragging files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfinished: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferReview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_folder: Option<String>,
    pub token: String,
    pub entries: Vec<(String, u64)>,
}

/// Local preparation, before any offer or file bytes have been sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparationProgress {
    pub entries: u32,
    pub checked: u64,
    /// Unknown while enumerating the selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// Manifest entries staged at the destination before opening the data channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DestinationProgress {
    pub prepared: u32,
    pub total: u32,
}

/// Decisions completed in the current local save pass. Counts include
/// conflicts and skipped items. Only the final outcomes confirm a save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveProgress {
    pub processed: u32,
    pub total: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation: Option<PreparationProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_progress: Option<DestinationProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saving: Option<SaveProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<OfferReview>,
    #[serde(with = "hexid::id16")]
    pub offer: OfferId,
    #[serde(with = "hexid::id32")]
    pub peer: DeviceId,
    /// Original sender when receiving, final recipient when sending or
    /// forwarding. `peer` remains the adjacent device on this connection.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "hexid::id32_opt"
    )]
    pub counterparty: Option<DeviceId>,
    pub direction: TransferDirection,
    /// Ringkasan tampil (nama berkas pertama atau "3 berkas").
    pub label: String,
    pub done: u64,
    pub total: u64,
    pub state: TransferState,
    /// Local results while resolving conflicts or after an interrupted save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<PartialTransfer>,
    /// Perangkat asal berkas bila berbeda dari/selain `peer` (peer koneksi).
    /// Aditif batas G2→G3, dihilangkan dari JSON bila `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PeerName>,
    /// Transfer ini direlai hub (tanpa staging). Aditif batas G2→G3, dihilangkan
    /// dari JSON bila `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relay: bool,
    /// Tawaran masuk atau konflik nama: sisa waktu menjawab (ms) dari jam
    /// monoton engine, dihitung ulang tiap kali snapshot diserahkan ke UI
    /// ([`AppState::refresh_answer_times`]). Aditif; dihilangkan bila `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_in_ms: Option<u64>,
    /// Tenggat monoton sumber `answer_in_ms`; diisi kait transfer. Tidak diserialisasi.
    #[serde(skip)]
    pub answer_deadline: Option<std::time::Instant>,
    /// Transfer masuk berkas (bukan papan klip): folder tempat entri diterbitkan
    /// (sesudah `prepare_receive_dir`). Hanya di Rust: jalur bisa non-UTF-8, jadi
    /// UI hanya menerima [`TransferView::can_reveal`] dan [`TransferView::can_drag`].
    #[serde(skip)]
    pub saved_dir: Option<PathBuf>,
    /// `saved_dir` diketahui: perintah `transfer_reveal` dapat memperlihatkan
    /// berkasnya. Aditif; dihilangkan bila `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_reveal: bool,
    /// Set by the desktop for published receiver entries that can be copied
    /// into another app. Never expose a local path to the WebView.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_drag: bool,
}

impl TransferView {
    /// File results confirmed by the local receiver. Never infer them from byte progress.
    pub fn received_results(&self) -> Option<&[EntryResult]> {
        if self.direction != TransferDirection::Receive {
            return None;
        }
        match &self.state {
            TransferState::Done { entries } => Some(entries),
            TransferState::Failed { .. }
            | TransferState::Cancelled
            | TransferState::Conflict { .. } => self.partial.as_ref().map(|p| p.entries.as_slice()),
            _ => None,
        }
    }
}

impl AppState {
    /// Isi ulang `answer_in_ms` tiap transfer dari `answer_deadline` terhadap `now`
    /// (jam monoton). Dipanggil engine saat membangun snapshot dan desktop saat
    /// menyerahkan snapshot tersimpan, sehingga snapshot lama tidak memperpanjang
    /// hitung mundur di UI.
    pub fn refresh_answer_times(&mut self, now: std::time::Instant) {
        for v in &mut self.transfers {
            v.answer_in_ms = v
                .answer_deadline
                .map(|d| d.saturating_duration_since(now).as_millis() as u64);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardStatus {
    Idle,
    Sending,
    /// Text was queued, but the receiver did not confirm the result in time.
    Unconfirmed,
    Receiving,
    Applied,
    TooLarge,
    Failed,
    /// The requested text did not arrive. The local clipboard was left intact.
    TimedOut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardView {
    pub paused: bool,
    pub status: ClipboardStatus,
    /// Asal isi clipboard terakhir (alur B → C). Aditif batas G2→G3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PeerName>,
    /// Penerima isi clipboard terakhir (alur B → C). Aditif batas G2→G3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<PeerName>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutProfileView {
    pub count: usize,
    pub remembered: bool,
    pub restored: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<LayoutProfileView>,
    pub doc: LayoutDoc,
    pub detected: Vec<DetectedMonitors>,
    pub routes: Vec<RouteView>,
    pub conflicts: Vec<ConflictView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingClosedReason {
    Expired,
    AttemptsExhausted,
    Closed,
    Paired,
}

/// UI deadline for a specific local decision, in Unix milliseconds.
/// A delayed request starts its own review period on the receiving computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingDeadline {
    pub attempt: u64,
    pub until: u64,
}

/// A compact account of one local attempt. Never include a code, endpoint,
/// device identity, access choices or diagnostic text in this status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingProgress {
    pub attempt: u64,
    pub status: PairingStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingStatus {
    Active,
    Paired,
    Rejected,
    Expired,
    AccessChanged,
    #[serde(rename = "gagal_simpan")]
    SaveFailed,
    TargetWindowClosed,
    ConnectionTimeout,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingView {
    /// Milidetik sejak epoch Unix; `null` bila jendela tertutup.
    pub open_until: Option<u64>,
    pub attempts_left: u8,
    pub closed_reason: Option<PairingClosedReason>,
    /// A local code dialog can remain active after admission closes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_decision: bool,
    /// Identifies an unanswered incoming comparison even while the other
    /// device is still choosing access. No code or peer data in snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incoming_attempt: Option<u64>,
    /// When both directions are open with one peer, compare this attempt
    /// first. This is a display preference only, never a pairing decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_attempt: Option<u64>,
    /// One active dial or its most recent final result, including the period
    /// between local approval and the other computer's final response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outgoing_status: Option<PairingProgress>,
    /// An incoming decision completes independently of the outgoing slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incoming_result: Option<PairingProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incoming_review: Option<PairingDeadline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outgoing_review: Option<PairingDeadline>,
}

/// Live capture is distinct from the adapter's static capabilities. An
/// absent status means capture is disabled (or an older IPC snapshot).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStatus {
    Starting,
    Running,
    PermissionDenied,
    Failed,
}

/// Status of local discovery workers. The revision advances even when a
/// completed check reports exactly the same Tailscale settings as before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoveryView {
    pub lan_interrupted: bool,
    pub tailscale_checking: bool,
    pub tailscale_revision: u32,
}

/// Snapshot penuh yang diterbitkan engine (dibatasi <= 10 Hz).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppState {
    pub me: MeView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backends: Option<BackendView>,
    pub peers: Vec<PeerView>,
    pub roster: Vec<RosterView>,
    pub candidates: Vec<CandidateView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery: Option<DiscoveryView>,
    pub focus: FocusState,
    /// Latest tagged focus request to finish. Does not imply a grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_request_finished: Option<u64>,
    /// Last completed Broadcast attempt, even if no recipient ever joined.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub broadcast_finished: u64,
    pub controlled_by: Option<ControlledBy>,
    /// OS session is locked, asleep, inactive or awaiting confirmation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<CaptureStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_input: Option<crate::ports::RemoteInputStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_controllers: Vec<PeerName>,
    pub transfers: Vec<TransferView>,
    pub clipboard: ClipboardView,
    pub os_permissions: PermStatus,
    pub layout: LayoutView,
    pub pairing: PairingView,
    pub settings: Settings,
    pub support: Vec<SupportCell>,
    /// Revisi `settings`: naik setiap kali pengaturan efektif engine berubah (Simpan dari UI
    /// maupun perubahan lain). Snapshot yang mengantre sebelum perubahan membawa revisi
    /// lebih rendah, sehingga UI dapat membedakannya dari perubahan yang lebih baru.
    /// Aditif; dihilangkan bila 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub settings_rev: u64,
    /// Pointer bersama: perangkat yang layarnya sedang menampilkan pointer (id
    /// sendiri atau peer). `None` bila mode pointer bersama tidak aktif atau
    /// pemegangnya belum pasti. Aditif; dihilangkan bila `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_on: Option<DeviceId>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

impl AppState {
    /// Keadaan awal: tanpa peer, fokus lokal, jendela pairing tertutup.
    pub fn new(me: MeView, os_permissions: PermStatus, settings: Settings) -> Self {
        AppState {
            me,
            backends: None,
            peers: Vec::new(),
            roster: Vec::new(),
            candidates: Vec::new(),
            discovery: None,
            focus: FocusState::local(),
            focus_request_finished: None,
            broadcast_finished: 0,
            controlled_by: None,
            shared_controllers: Vec::new(),
            session_blocked: false,
            capture: None,
            remote_input: None,
            transfers: Vec::new(),
            clipboard: ClipboardView {
                paused: settings.clipboard_paused,
                status: ClipboardStatus::Idle,
                origin: None,
                recipient: None,
            },
            os_permissions,
            layout: LayoutView {
                profile: None,
                doc: LayoutDoc::empty(),
                detected: Vec::new(),
                routes: Vec::new(),
                conflicts: Vec::new(),
            },
            pairing: PairingView {
                open_until: None,
                attempts_left: 0,
                closed_reason: None,
                awaiting_decision: false,
                incoming_attempt: None,
                preferred_attempt: None,
                outgoing_status: None,
                incoming_result: None,
                incoming_review: None,
                outgoing_review: None,
            },
            settings,
            support: Vec::new(),
            settings_rev: 0,
            pointer_on: None,
        }
    }
}

// ---------------------------------------------------------------- event

/// `State` besar sengaja tidak di-`Box` (K-4 menulis `State(AppState)`).
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineEvent {
    /// Snapshot penuh tiap kali berubah (<= 10 Hz). Bidang `AppState` berada
    /// sejajar dengan `type`.
    State(AppState),
    PairingPrompt {
        attempt: u64,
        name: String,
        code: String,
        fingerprint: String,
        initiator: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        supports_requests: bool,
    },
    /// Same attempt and code. None means the initiator chose manual setup.
    PairingReview {
        attempt: u64,
        request: Option<PairingRequest>,
    },
    PairingResult {
        attempt: u64,
        ok: bool,
        #[serde(with = "hexid::id32_opt")]
        peer: Option<DeviceId>,
        why: Option<String>,
    },
    LayoutPreview {
        req: u64,
        routes: Vec<RouteView>,
        conflicts: Vec<ConflictView>,
    },
    /// <= 4 Hz per tawaran.
    Transfer {
        #[serde(with = "hexid::id16")]
        offer: OfferId,
        done: u64,
        total: u64,
        state: TransferState,
    },
    Diagnosis {
        endpoint: String,
        /// Echoed only for RequestDiagnosis. Keep untagged IPC payloads unchanged.
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<u64>,
        steps: Vec<DiagStep>,
    },
    Notice {
        code: &'static str,
        message: String,
    },
}

// ---------------------------------------------------------------- EngineHandle

/// Kanal balasan sekali pakai satu perintah.
#[derive(Debug)]
pub struct ReplyTx(mpsc::SyncSender<Result<Reply, EngineError>>);

impl ReplyTx {
    /// `false` bila pemanggil sudah menyerah (waktu habis).
    pub fn send(self, result: Result<Reply, EngineError>) -> bool {
        self.0.send(result).is_ok()
    }
}

/// Satu perintah beserta kanal balasannya; diterima aktor engine.
#[derive(Debug)]
pub struct Call {
    pub cmd: EngineCommand,
    pub reply: ReplyTx,
}

/// Pegangan ke aktor engine. Murah di-klon; aman dari banyak thread.
#[derive(Clone, Debug)]
pub struct EngineHandle {
    tx: mpsc::Sender<Call>,
}

impl EngineHandle {
    /// Pasangan (pegangan, antrean perintah) untuk aktor engine.
    pub fn channel() -> (EngineHandle, mpsc::Receiver<Call>) {
        let (tx, rx) = mpsc::channel();
        (EngineHandle { tx }, rx)
    }

    /// Pegangan tanpa engine: semua `call` mengembalikan `belum_tersedia`.
    pub fn disconnected() -> EngineHandle {
        Self::channel().0
    }

    fn submit(
        &self,
        cmd: EngineCommand,
    ) -> Result<mpsc::Receiver<Result<Reply, EngineError>>, EngineError> {
        let (rtx, rrx) = mpsc::sync_channel(1);
        self.tx
            .send(Call {
                cmd,
                reply: ReplyTx(rtx),
            })
            .map_err(|_| EngineError::not_available())?;
        Ok(rrx)
    }

    /// Kirim perintah dan tunggu balasan. Tidak panik; engine yang belum atau
    /// tidak lagi berjalan menghasilkan `Err`.
    pub fn call(&self, cmd: EngineCommand) -> Result<Reply, EngineError> {
        let rrx = self.submit(cmd)?;
        rrx.recv().map_err(|_| EngineError::stopped())?
    }

    /// Seperti [`call`](Self::call) dengan tenggat; lewat tenggat = `waktu_habis`.
    pub fn call_timeout(
        &self,
        cmd: EngineCommand,
        timeout: Duration,
    ) -> Result<Reply, EngineError> {
        let rrx = self.submit(cmd)?;
        match rrx.recv_timeout(timeout) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(EngineError::new(
                codes::TIMEOUT,
                "The engine did not respond in time.",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(EngineError::stopped()),
        }
    }
}

// ---------------------------------------------------------------- DataDialer dan JobTx

type DialFn = dyn Fn(OfferId, &AtomicBool) -> io::Result<Connection> + Send + Sync + 'static;

/// Pembuka koneksi data: `open(offer)` = dial + pembuka + `bind_data_with`,
/// dijalankan di pekerja. `Clone + Send + 'static`.
#[derive(Clone)]
pub struct DataDialer {
    dial: Arc<DialFn>,
}

impl DataDialer {
    pub fn from_fn<F>(f: F) -> Self
    where
        F: Fn(OfferId) -> io::Result<Connection> + Send + Sync + 'static,
    {
        Self::cancellable(move |offer, _| f(offer))
    }

    pub(crate) fn cancellable<F>(f: F) -> Self
    where
        F: Fn(OfferId, &AtomicBool) -> io::Result<Connection> + Send + Sync + 'static,
    {
        DataDialer { dial: Arc::new(f) }
    }

    pub fn open(&self, offer: OfferId) -> io::Result<Connection> {
        self.open_cancellable(offer, &AtomicBool::new(false))
    }

    pub(crate) fn open_cancellable(
        &self,
        offer: OfferId,
        cancel: &AtomicBool,
    ) -> io::Result<Connection> {
        if cancel.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        (self.dial)(offer, cancel)
    }
}

impl fmt::Debug for DataDialer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataDialer").finish_non_exhaustive()
    }
}

/// Hasil pekerja `HookCtx::spawn` kembali ke engine lewat sini.
#[derive(Clone)]
pub struct JobTx {
    tx: mpsc::Sender<Box<dyn Any + Send>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl JobTx {
    /// Dibuat engine: `tx` ke antrean `on_job`, `wake` membangunkan loop.
    pub fn new(tx: mpsc::Sender<Box<dyn Any + Send>>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        JobTx { tx, wake }
    }

    /// Kirim hasil dan bangunkan engine → `on_job`. `false` bila engine sudah
    /// berhenti.
    pub fn send(&self, job: Box<dyn Any + Send>) -> bool {
        if self.tx.send(job).is_err() {
            return false;
        }
        (self.wake)();
        true
    }
}

impl fmt::Debug for JobTx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobTx").finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------- kait subsistem berbagi

/// Sisi engine dari [`HookCtx`]; diimplementasikan aktor engine dan
/// tiruan uji. Tanda tangan dibekukan bersama `HookCtx`.
pub trait HookHost {
    fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), SendError>;
    fn data_dialer(&self, peer: DeviceId) -> Option<DataDialer>;
    fn binding(&self, peer: DeviceId) -> Option<ControlBinding>;
    fn negotiated_caps(&self, _peer: DeviceId) -> Caps {
        Caps::empty()
    }
    fn route_class(&self, peer: DeviceId) -> Option<RouteClass>;
    /// Last accepted fragment of a specific text reply on the active session.
    fn last_clip_part(&self, _peer: DeviceId, _version: u64) -> Option<Instant> {
        None
    }
    fn emit(&mut self, ev: EngineEvent);
    fn perms(&self, peer: DeviceId) -> Option<(Perms, Perms)>;
    fn take_drop_folder(&mut self, _peer: DeviceId, _offer: OfferId) -> Option<PathBuf> {
        None
    }
    fn accepts_direct_files(&self, _peer: DeviceId) -> bool {
        false
    }
    fn peers(&self) -> Vec<DeviceId>;
    fn focus(&self) -> FocusView;
    fn is_controller(&self) -> bool;
    fn lease_active(&self, peer: DeviceId) -> bool;
    fn clipboard(&mut self) -> &mut dyn ClipboardBackend;
    fn spawn(&mut self, name: &str, job: Box<dyn FnOnce(JobTx) + Send>);
    fn now(&self) -> Instant;
    /// Tutup koneksi kendali peer secara asinkron (best effort).
    fn close_peer(&mut self, _peer: DeviceId) {}
}

/// Konteks yang diberikan engine ke tiap kait. Hanya valid selama panggilan kait.
pub struct HookCtx<'a> {
    host: &'a mut dyn HookHost,
    sent_file_offer: Option<(DeviceId, OfferId, u64)>,
}

impl<'a> HookCtx<'a> {
    pub fn new(host: &'a mut dyn HookHost) -> Self {
        HookCtx {
            host,
            sent_file_offer: None,
        }
    }

    pub fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), SendError> {
        let sent = match &msg {
            Message::ClipOffer {
                version,
                payload: crate::proto::ClipPayload::Files { offer },
                ..
            } => Some((peer, *offer, *version)),
            _ => None,
        };
        self.host.send(peer, msg)?;
        if sent.is_some() {
            self.sent_file_offer = sent;
        }
        Ok(())
    }

    pub(crate) fn file_offer_version(&self, peer: DeviceId, offer: OfferId) -> Option<u64> {
        self.sent_file_offer
            .filter(|(p, o, _)| *p == peer && *o == offer)
            .map(|(_, _, v)| v)
    }
    /// Rute dipilih `engine/net.rs`. `Some` JIKA DAN HANYA JIKA perangkat ini
    /// klien TLS koneksi kendali yang hidup untuk `peer` (pembuka `data/1`,
    /// D-13; dua pengendali: sisi klien koneksi yang dipertahankan D-06).
    /// Rute yang sedang tidak tersedia ditandai `DataDialer::open` yang gagal,
    /// BUKAN `None`. Jadi `data_dialer(peer).is_some()` adalah predikat arah
    /// "sisi ini pembuka kanal data untuk `peer`"; kait memakainya, bukan
    /// `is_controller()`.
    pub fn data_dialer(&self, peer: DeviceId) -> Option<DataDialer> {
        self.host.data_dialer(peer)
    }
    /// Untuk mengikat koneksi data yang masuk, di pekerja.
    pub fn binding(&self, peer: DeviceId) -> Option<ControlBinding> {
        self.host.binding(peer)
    }
    pub fn negotiated_caps(&self, peer: DeviceId) -> Caps {
        self.host.negotiated_caps(peer)
    }
    pub fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
        self.host.route_class(peer)
    }
    pub(crate) fn last_clip_part(&self, peer: DeviceId, version: u64) -> Option<Instant> {
        self.host.last_clip_part(peer, version)
    }
    pub fn emit(&mut self, ev: EngineEvent) {
        self.host.emit(ev)
    }
    /// (milik saya, milik lawan).
    pub fn perms(&self, peer: DeviceId) -> Option<(Perms, Perms)> {
        self.host.perms(peer)
    }
    pub(crate) fn take_drop_folder(&mut self, peer: DeviceId, offer: OfferId) -> Option<PathBuf> {
        self.host.take_drop_folder(peer, offer)
    }
    pub fn accepts_direct_files(&self, peer: DeviceId) -> bool {
        self.host.accepts_direct_files(peer)
    }
    pub fn peers(&self) -> Vec<DeviceId> {
        self.host.peers()
    }
    pub fn focus(&self) -> FocusView {
        self.host.focus()
    }
    pub fn is_controller(&self) -> bool {
        self.host.is_controller()
    }
    /// Untuk batas laju D-21.
    pub fn lease_active(&self, peer: DeviceId) -> bool {
        self.host.lease_active(peer)
    }
    pub fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
        self.host.clipboard()
    }
    /// Pekerja; `JobTx::send` membangunkan engine → `on_job`.
    pub fn spawn(&mut self, name: &str, job: Box<dyn FnOnce(JobTx) + Send>) {
        self.host.spawn(name, job)
    }
    pub fn now(&self) -> Instant {
        self.host.now()
    }
    pub fn close_peer(&mut self, peer: DeviceId) {
        self.host.close_peer(peer);
    }
}

/// Kait subsistem berbagi (clipboard dan transfer), dipanggil di thread engine;
/// tidak boleh memblokir pada I/O jaringan atau disk. Broadcast bukan subsistem
/// kait.
pub trait SharingHooks: Send {
    /// Stop outstanding workers before joining the engine threads.
    fn shutdown(&mut self) {}

    fn lifecycle_busy(&self) -> bool {
        false
    }
    fn on_message(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId, msg: &Message);
    fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand);
    /// Fokus keluar di pengendali.
    fn on_focus_changed(&mut self, cx: &mut HookCtx<'_>, old: FocusView, new: FocusView);
    /// Lease masuk di tujuan.
    fn on_target_lease_changed(
        &mut self,
        cx: &mut HookCtx<'_>,
        active: Option<(DeviceId, LeasePurpose)>,
    );
    fn on_peer_gone(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId);
    /// `conn`: belum terikat, pembuka sudah dibaca.
    fn on_data_connection(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        offer: OfferId,
        conn: Connection,
    );
    /// Hasil pekerja `cx.spawn`.
    fn on_job(&mut self, cx: &mut HookCtx<'_>, job: Box<dyn Any + Send>);
    fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_handle_reports_not_available() {
        let h = EngineHandle::disconnected();
        let err = h.call(EngineCommand::BrowseLan(true)).unwrap_err();
        assert_eq!(err.code, codes::NOT_AVAILABLE);
        let err = h
            .call_timeout(EngineCommand::TakeOver, Duration::from_millis(10))
            .unwrap_err();
        assert_eq!(err.code, codes::NOT_AVAILABLE);
    }

    #[test]
    fn call_round_trip_and_stopped() {
        let (h, rx) = EngineHandle::channel();
        let worker = std::thread::spawn(move || {
            let c = rx.recv().unwrap();
            assert_eq!(c.cmd, EngineCommand::SetListening(true));
            assert!(c.reply.send(Ok(Reply::Attempt { attempt: 7 })));
            // Panggilan berikut: jatuhkan tanpa membalas.
            drop(rx.recv().unwrap());
        });
        assert_eq!(
            h.call(EngineCommand::SetListening(true)),
            Ok(Reply::Attempt { attempt: 7 })
        );
        assert_eq!(
            h.call(EngineCommand::Shutdown).unwrap_err().code,
            codes::ENGINE_STOPPED
        );
        worker.join().unwrap();
    }

    #[test]
    fn call_timeout_expires() {
        let (h, rx) = EngineHandle::channel();
        let err = h
            .call_timeout(EngineCommand::TakeOver, Duration::from_millis(20))
            .unwrap_err();
        assert_eq!(err.code, codes::TIMEOUT);
        drop(rx);
    }

    #[test]
    fn integration_settings_preserve_existing_profiles_and_rollback() {
        let options = serde_json::json!({"ble":true, "wayland":true, "drag_native":true});
        for key in ["experimental", "integrations"] {
            let saved = serde_json::json!({ (key): &options });
            let settings: Settings = serde_json::from_value(saved).unwrap();
            assert!(settings.integrations.ble);
            assert!(settings.integrations.wayland);
            assert!(settings.integrations.drag_native);
            let encoded = serde_json::to_value(settings).unwrap();
            assert_eq!(encoded["experimental"], options);
            assert!(encoded.get("integrations").is_none());
        }
        let partial: Settings = serde_json::from_str(r#"{"experimental":{"ble":true}}"#).unwrap();
        assert!(partial.integrations.ble);
        assert!(!partial.integrations.wayland && !partial.integrations.drag_native);
    }

    #[test]
    fn secure_defaults_match_k7_table() {
        let s = Settings::secure_defaults("mac", DEFAULT_PORT, PathBuf::from("/tmp/r"));
        assert!(s.listening);
        assert!(!s.controller);
        assert!(!s.auto_accept_files);
        assert!(!s.autostart);
        assert!(!s.clipboard_paused);
        assert!(!s.shared_pointer);
        // Mati = tidak diserialkan (fixture lama tetap identik); hidup = bolak-balik.
        assert!(!serde_json::to_string(&s)
            .unwrap()
            .contains("shared_pointer"));
        let on = Settings {
            shared_pointer: true,
            ..s.clone()
        };
        let json = serde_json::to_string(&on).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), on);
        // The theme follows the system and is only written once it does not.
        assert_eq!(s.theme, Theme::System);
        assert!(!serde_json::to_string(&s).unwrap().contains("theme"));
        for (theme, name) in [(Theme::Light, "light"), (Theme::Dark, "dark")] {
            let chosen = Settings { theme, ..s.clone() };
            let json = serde_json::to_value(&chosen).unwrap();
            assert_eq!(json["theme"], name);
            assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), chosen);
        }
        assert_eq!(s.integrations, Integrations::default());
        assert!(!s.integrations.drag_native && !s.integrations.ble && !s.integrations.wayland);
        assert_eq!(Settings::default().port, 24832);
        // berkas kosong → bawaan aman
        let parsed: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, Settings::default());
        assert!(parsed.listening && !parsed.controller);
    }

    #[test]
    fn peer_record_defaults() {
        let json = format!(
            r#"{{"id":"{}","name":"p","cert_b64":"AAAA","perms":{{"control":false,"broadcast":false,"clip_read":false,"clip_write":false,"files_send":false,"files_receive":false}}}}"#,
            "ab".repeat(32)
        );
        let p: PeerRecord = serde_json::from_str(&json).unwrap();
        assert!(p.auto_connect && !p.swap_ctrl_cmd && !p.pending);
        assert_eq!(p.id, [0xab; 32]);
    }

    #[test]
    fn limits_and_lease_defaults() {
        let l = Limits::default();
        assert_eq!(l.max_file_bytes(RouteClass::Slow), 5 * 1024 * 1024);
        assert!(l.max_file_bytes(RouteClass::Fast) > 1 << 30);
        let cfg = EngineConfig::new("x", 24832, "default", PathBuf::new(), PathBuf::new());
        assert_eq!(
            cfg.lease_timing(RouteClass::Fast).0,
            Duration::from_millis(750)
        );
        assert_eq!(
            cfg.lease_timing(RouteClass::Slow).2,
            Duration::from_millis(1500)
        );
        assert!(!cfg.controller);
        assert_eq!(cfg.chord, Chord::default());
    }

    #[test]
    fn small_arg_types_follow_k5_shapes() {
        let v = serde_json::to_value(Endpoint::Ip("10.0.0.2:24832".into())).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "ip", "value": "10.0.0.2:24832"})
        );
        let v = serde_json::to_value(EntryAction::Rename("a (2).txt".into())).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "rename", "name": "a (2).txt"})
        );
        assert_eq!(
            serde_json::to_value(EntryAction::Skip).unwrap(),
            serde_json::json!({"type": "skip"})
        );
        let v = serde_json::to_value(FocusTarget::Peer([1; 32])).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "peer", "peer": "01".repeat(32)})
        );
        assert_eq!(
            serde_json::to_value(FocusTarget::Local).unwrap(),
            serde_json::json!({"type": "local"})
        );
        let back: FocusTarget = serde_json::from_value(v).unwrap();
        assert_eq!(back, FocusTarget::Peer([1; 32]));
    }

    #[test]
    fn caps_serialize_as_name_list() {
        #[derive(Serialize, Deserialize)]
        struct W(#[serde(with = "caps_names")] Caps);
        let w = W(Caps::CONTROL_TARGET | Caps::CLIP_TEXT);
        let v = serde_json::to_value(&w).unwrap();
        assert_eq!(v, serde_json::json!(["control_target", "clip_text"]));
        let back: W = serde_json::from_value(v).unwrap();
        assert_eq!(back.0, Caps::CONTROL_TARGET | Caps::CLIP_TEXT);
        assert!(serde_json::from_value::<W>(serde_json::json!(["nope"])).is_err());
    }

    #[test]
    fn data_dialer_is_clone_send_static() {
        fn assert_traits<T: Clone + Send + 'static>() {}
        assert_traits::<DataDialer>();
        assert_traits::<JobTx>();
        let d = DataDialer::from_fn(|_| Err(io::Error::new(io::ErrorKind::NotConnected, "uji")));
        let d2 = d.clone();
        assert_eq!(
            d2.open([0; 16]).err().unwrap().kind(),
            io::ErrorKind::NotConnected
        );
    }

    #[test]
    fn job_tx_delivers_and_wakes() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let (tx, rx) = mpsc::channel();
        let wakes = Arc::new(AtomicU32::new(0));
        let w = wakes.clone();
        let jt = JobTx::new(
            tx,
            Arc::new(move || {
                w.fetch_add(1, Ordering::SeqCst);
            }),
        );
        assert!(jt.send(Box::new(41u32)));
        let got = rx.recv().unwrap().downcast::<u32>().unwrap();
        assert_eq!(*got, 41);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        drop(rx);
        assert!(!jt.send(Box::new(0u8)));
    }

    #[test]
    fn broadcast_mode_view_round_trip() {
        for m in [Mode::Keyboard, Mode::Pointer, Mode::Both] {
            assert_eq!(Mode::from(BroadcastModeView::from(m)), m);
        }
    }
}
