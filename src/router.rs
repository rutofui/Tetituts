//! Router input: mesin status murni di
//! pengendali yang menentukan ke mana tiap event capture pergi.
//!
//! Modul MURNI: tanpa I/O, tanpa jam sendiri, tanpa fitur `net`. Engine
//! (thread router WS-30) memanggil [`Router::handle`] untuk tiap masukan dan
//! [`Router::tick`] pada [`Router::next_deadline`], lalu menerapkan keluaran
//! [`RouterOut`] secara berurutan di jalur serial yang sama.
//!
//! # Keadaan
//! `Local` -> `Switching` (menunggu `any_held`, `Ended` dari lease lama pada
//! A -> B, atau `Granted`) -> `Remote { peer }`; `Broadcast` untuk banyak
//! anggota. Selama `Switching` capture tetap `Observe` (kecuali A -> B, yang
//! sudah `Suppress`); `Suppress` baru setelah `Granted` dan tidak ada tuts atau
//! tombol tertahan.
//!
//! # Kewajiban engine
//! - `req` adalah penghitung milik router (naik monoton, tidak pernah 0); engine
//!   memakainya apa adanya pada `Lease { req }`.
//! - Lease yang berakhir karena alasan di luar router (`Ended`, `Expired`,
//!   `Denied`) dilaporkan lewat `RouterIn::Lease`; router TIDAK mengeluarkan
//!   `Send` maupun `EndLease` untuknya (lease sudah mati).
//! - Bila `CaptureControl::set_mode(Suppress)` gagal setelah `SetCapture`,
//!   engine melaporkan `Captured::ForceLocal(reason)` (mis. `SecureInput`).
//! - Galat park saat masuk membatalkan batch seperti kegagalan Suppress. Galat
//!   warp saat kembali lokal tidak menghalangi cleanup lease.
//! - Engine menolak lease tujuan saat host sedang `Suppress` (H5) memakai
//!   [`Router::capture_mode`]/[`Router::focus`].
//! - Setelah `Captured::Stopped` dan `start` ulang, kirim `LayoutApplied` lagi
//!   agar penghalang terpasang ulang (cara b).
//!
//! # Dua cara mendeteksi tepi
//! (a) `pointer_observe` (macOS/Windows/X11): posisi OS dari `Captured::Pointer`
//! diterjemahkan lewat `local_monitors`; (b) `barriers` (Wayland): router
//! memasang penghalang (`SetBarriers`) dan bereaksi pada `Captured::Activated`.
//! Bila sumber melaporkan keduanya, (a) dipakai.
//!
//! # Geometri
//! Router memakai `Geometry::monitors()`/`routes()` dan `DirectedEdge` apa
//! adanya. Id perangkat pada `MonitorId.device` adalah hex huruf kecil 64
//! karakter (`layout_doc::hexid::encode`), termasuk perangkat sendiri.
//! Koordinat OS lokal = koordinat tata letak dikurangi translasi monitor
//! (`MonitorInfo.x/y` terhadap persegi monitor di geometri).

mod broadcast;
mod geometry;
mod switching;

use broadcast::BroadcastSession;
use geometry::{along, clamp_into, contains, nearest_surface, norm_in, on_edge, outward, to_i32};

use crate::broadcast::{Mode, TargetInput};
use crate::layout::{normalize, Availability, DirectedEdge, Geometry, MonitorId, Rect, Side};
use crate::layout_doc::hexid;
use crate::lease::{Control, Input, Session};
use crate::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, ChordAction, ForceReason, HeldSummary,
    SourceCaps,
};
use crate::proto::{
    DenyReason, DeviceId, EndReason, FocusTarget, FocusView, LeasePurpose, MonitorInfo,
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::{Duration, Instant};

/// Selang pengecekan ulang `any_held` selagi perpindahan ditunda.
pub const HELD_POLL: Duration = Duration::from_millis(25);
/// How long and how far the pointer has to keep pushing against a connected
/// edge after it got there. Without this, reaching for a sidebar or a close
/// button at the edge already moves control to the other computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeHold {
    pub time: Duration,
    pub distance: i64,
}

impl EdgeHold {
    /// The desktop can recognize a continued push in about one display frame.
    /// The movement that reaches the edge does not count toward this distance.
    pub const RESPONSIVE: Self = Self {
        time: Duration::from_millis(16),
        distance: 12,
    };

    /// Cross on the first outward movement at the edge.
    pub const NONE: Self = Self {
        time: Duration::ZERO,
        distance: 0,
    };
}

impl Default for EdgeHold {
    fn default() -> Self {
        Self {
            time: Duration::from_millis(150),
            distance: 24,
        }
    }
}

/// A longer pause between outward movements starts a new push.
const EDGE_PAUSE: Duration = Duration::from_millis(250);
/// Kapasitas antrean per anggota Broadcast.
pub const BROADCAST_QUEUE: usize = 128;
/// Nilai `monitor` di kawat untuk Broadcast (diganti engine tujuan).
pub const ALL_MONITORS: u16 = 0xFFFF;

// ------------------------------------------------------------------ API

/// Parameter peer yang diberikan engine saat peer online dan saat opsinya berubah.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerParams {
    /// Urutan koneksi lokal, naik monoton (`Session.connection`).
    pub connection: u64,
    /// The connection can remain online while OS input access is unavailable.
    pub input_ready: bool,
    /// Caps `POINTER_ABSOLUTE` tujuan: `MoveTo` bila ya, `Motion` bila tidak.
    pub pointer_absolute: bool,
    /// Tenggat grant kelas rute (= tenggat `Switching`).
    pub grant_timeout: Duration,
    /// Masa lease kelas rute (batas tunggu `Ended` pada A -> B).
    pub lease_lifetime: Duration,
    /// Tukar Ctrl/Cmd (HID 0xE0<->0xE3, 0xE4<->0xE7) untuk tujuan ini.
    pub swap_ctrl_cmd: bool,
    /// Izin Broadcast terpisah untuk tujuan ini.
    pub broadcast_approved: bool,
    /// Peer ini anggota pointer bersama (`Caps::SHARED_POINTER` + izin kendali
    /// dua arah). `false` = perilaku lama.
    pub shared: bool,
}

/// Hasil lease untuk satu `req`, dari `ControllerLease` di engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseEvent {
    Granted,
    Denied(DenyReason),
    Ended(EndReason),
    /// Tenggat lokal pengendali.
    Expired,
}

#[derive(Debug)]
pub enum RouterIn {
    Captured(Captured),
    Lease {
        peer: DeviceId,
        req: u64,
        event: LeaseEvent,
    },
    /// Juga dipakai untuk memperbarui parameter peer yang sudah online.
    PeerOnline {
        peer: DeviceId,
        params: PeerParams,
    },
    PeerOffline {
        peer: DeviceId,
    },
    /// Tata letak baru. `local_monitors` memakai koordinat OS lokal;
    /// `peer_monitors[peer]` = daftar yang sama (urutan sama) dengan yang dikirim
    /// peer, sehingga indeksnya adalah `Input::MoveTo.monitor`.
    LayoutApplied {
        geometry: Geometry,
        local_monitors: Vec<MonitorInfo>,
        peer_monitors: BTreeMap<DeviceId, Vec<MonitorInfo>>,
    },
    Focus(FocusTarget),
    /// Pilih (ulang) anggota Broadcast beserta monitor tujuan masing-masing.
    /// Saat sudah `Broadcast`, ini pemilihan ulang: selisih anggota ditambah
    /// atau dikeluarkan, mode diperbarui. Daftar kosong = berhenti.
    BroadcastStart {
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
    BroadcastStop,
    /// Pointer bersama: teruskan input lokal ke `peer` (pemegang pointer) lewat
    /// lease `Follow`. Diam (tanpa `Unavailable`) bila tidak dapat dilakukan.
    Follow {
        peer: DeviceId,
    },
    /// Pointer bersama: pengikut baru saja menggerakkan kursor layar ini ke
    /// (`x`, `y`) OS dengan delta kawat (`dx`, `dy`). Hanya untuk deteksi tepi
    /// saat `Local`; tidak pernah diteruskan. Lintas dinilai dari delta kawat
    /// dan hanya ke peer `shared`; delta nol (`MoveTo` masuk) = penempatan saja.
    Injected {
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
    },
    /// `true` = setelan pengendali mati: lintas tepi, fokus manual, dan
    /// Broadcast hanya ke peer `shared`.
    SharedOnly(bool),
}

/// Aksi yang tidak dapat dilakukan, untuk `RouterOut::Unavailable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableAction {
    Focus(FocusTarget),
    Broadcast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    /// Sumber tanpa kemampuan deteksi tepi maupun penghalang.
    NoSource,
    /// Sumber berpenghalang tanpa aktivasi compositor aktif.
    NoActivation,
    PeerOffline,
    TargetNotReady,
    /// Peer belum punya monitor tertempatkan di tata letak.
    NoGeometry,
    /// Tuts atau tombol tertahan sampai tenggat; perpindahan tidak jadi.
    Held,
    /// Router sedang `Switching`/Broadcast; selesaikan atau hentikan dulu.
    Busy,
    NoMembers,
}

/// Keluaran router; diterapkan engine berurutan.
#[derive(Debug)]
pub enum RouterOut {
    RequestLease {
        peer: DeviceId,
        req: u64,
        purpose: LeasePurpose,
    },
    /// HANYA untuk lease `Focus` yang sudah `Granted` dan belum diakhiri.
    Send {
        peer: DeviceId,
        input: Input,
    },
    /// Posisi awal lease Focus dikirim meski gerakan berikutnya sudah antre.
    SendEntry {
        peer: DeviceId,
        input: Input,
    },
    /// Cancel a queued or pending request, or end the active lease for this
    /// exact request. Ignore requests that have already ended.
    EndLease {
        peer: DeviceId,
        req: u64,
    },
    SetCapture(CaptureMode),
    SetBarriers {
        rev: u32,
        barriers: Vec<Barrier>,
    },
    /// = `CaptureControl::release(activation, at)`, yang memulihkan input lokal
    /// dan menempatkan kursor bila koordinat tujuan tersedia.
    Release {
        activation: Option<u64>,
        at: Option<(i32, i32)>,
    },
    /// Parkir kursor asal di tepi ketika capture sudah mengambil alih.
    WarpLocal {
        x: i32,
        y: i32,
    },
    FocusChanged(FocusView),
    /// Anggota Broadcast masuk setelah `Granted`; engine menyerahkan `queue` ke
    /// pekerja anggota itu.
    BroadcastJoined {
        peer: DeviceId,
        req: u64,
        session: Session,
        queue: TargetInput,
    },
    Unavailable {
        action: UnavailableAction,
        reason: UnavailableReason,
    },
}

impl RouterOut {
    /// Efek yang hanya sah bila penahanan sumber pada batch grant berhasil.
    #[cfg(any(test, feature = "net"))]
    pub(crate) fn requires_capture(&self) -> bool {
        matches!(
            self,
            Self::SetCapture(CaptureMode::Suppress)
                | Self::WarpLocal { .. }
                | Self::SendEntry { .. }
                | Self::Send {
                    input: Input::Down(_)
                        | Input::Motion { .. }
                        | Input::MoveTo { .. }
                        | Input::Scroll { .. },
                    ..
                }
                | Self::BroadcastJoined { .. }
                | Self::FocusChanged(FocusView::Peer(_) | FocusView::Broadcast { .. })
        )
    }
}

/// Pembaca keadaan fisik "ada tuts atau tombol tertahan" (`CaptureControl::any_held`).
pub trait HeldProbe {
    /// `Err` dianggap tertahan (perpindahan ditunda).
    fn any_held(&self) -> io::Result<bool>;

    fn held_sample(&self) -> io::Result<(bool, Option<HeldSummary>)> {
        self.any_held().map(|held| (held, None))
    }
}

impl<T: CaptureControl + ?Sized> HeldProbe for T {
    fn any_held(&self) -> io::Result<bool> {
        CaptureControl::any_held(self)
    }

    fn held_sample(&self) -> io::Result<(bool, Option<HeldSummary>)> {
        CaptureControl::held_sample(self)
    }
}

/// `Box<dyn CaptureControl>` dari `InputSource::start` dapat diberikan langsung
/// sebagai `&dyn HeldProbe` (`&control`).
impl HeldProbe for Box<dyn CaptureControl> {
    fn any_held(&self) -> io::Result<bool> {
        CaptureControl::any_held(&**self)
    }

    fn held_sample(&self) -> io::Result<(bool, Option<HeldSummary>)> {
        CaptureControl::held_sample(&**self)
    }
}

/// `HeldProbe` yang dapat diatur tangan: untuk tes dan simulasi.
#[derive(Debug, Default)]
pub struct ManualHeld {
    held: Cell<bool>,
    error: Cell<bool>,
    calls: Cell<u32>,
}

impl ManualHeld {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_held(&self, held: bool) {
        self.held.set(held);
    }
    /// Bila `true`, `any_held` mengembalikan `Err`.
    pub fn set_error(&self, error: bool) {
        self.error.set(error);
    }
    /// Berapa kali `any_held` dipanggil.
    pub fn calls(&self) -> u32 {
        self.calls.get()
    }
}

impl HeldProbe for ManualHeld {
    fn any_held(&self) -> io::Result<bool> {
        self.calls.set(self.calls.get() + 1);
        if self.error.get() {
            return Err(io::Error::other("held probe failed"));
        }
        Ok(self.held.get())
    }
}

/// Probe untuk poll sebelum masukan: hanya tenggat yang diproses, transisi
/// "sudah tidak tertahan" menunggu masukan itu diproses lebih dulu (mis.
/// `Ended` untuk lease yang `Granted`-nya tertunda).
struct AssumeHeld;

impl HeldProbe for AssumeHeld {
    fn any_held(&self) -> io::Result<bool> {
        Ok(true)
    }
}

// ------------------------------------------------------------------ internal

type Pt = (i64, i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Observe,
    Barriers,
    None,
}

/// Rute berarah dengan persegi dan perangkat yang sudah di-resolve.
struct Edge {
    edge: DirectedEdge,
    src_dev: String,
    src_rect: Rect,
    dst_dev: DeviceId,
    dst_rect: Rect,
}

/// Permukaan monitor tujuan: id geometri, persegi, dan indeks `MoveTo.monitor`.
#[derive(Clone)]
struct Surface {
    rect: Rect,
    index: u16,
}

struct LocalMon {
    rect: Rect,
    tx: i64,
    ty: i64,
}

enum Target {
    Local { at: (i32, i32) },
    Peer { to: DeviceId, cursor: Pt },
}

#[derive(Clone, Copy)]
enum Leave {
    /// Lepas kendali dan kembalikan kursor ke posisi saat berangkat.
    Release,
    /// Kursor sudah melintasi tepi menuju posisi OS lokal ini.
    At((i32, i32)),
    /// Lease telah berakhir. Jangan kirim `Up` atau `EndLease` lagi.
    LeaseEnded,
    /// Sumber capture sudah berhenti. Jangan kirim perintah ke sumber.
    SourceStopped,
}

enum Action {
    Focus {
        to: DeviceId,
        cursor: Pt,
        /// Lease `Follow`: masuk tanpa penempatan kursor.
        follow: bool,
    },
    Broadcast {
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
}

enum Phase {
    /// Menunggu tidak ada tuts tertahan sebelum `RequestLease`.
    Free(Action),
    /// A -> B: menunggu `Ended` dari lease lama atau masa lease A.
    Ending {
        action: Action,
        old: DeviceId,
        old_req: u64,
    },
    Granting(PendingFocus),
}

struct PendingFocus {
    to: DeviceId,
    cursor: Pt,
    req: u64,
    /// Rute pointer yang harus tetap ditempati selama menunggu lease.
    edge: Option<DirectedEdge>,
    /// `Granted` sudah tiba tetapi ditunda karena ada yang tertahan.
    granted: bool,
    /// Lease ini `Follow` (lihat `Action::Focus`).
    follow: bool,
}

impl Phase {
    /// Destination of a pending focus switch that the user asked for.
    /// `Follow` is excluded because the controller retries it on its own.
    fn requested_focus(&self) -> Option<DeviceId> {
        match self {
            Self::Free(Action::Focus {
                to, follow: false, ..
            })
            | Self::Ending {
                action: Action::Focus {
                    to, follow: false, ..
                },
                ..
            }
            | Self::Granting(PendingFocus {
                to, follow: false, ..
            }) => Some(*to),
            _ => None,
        }
    }

    /// Remove the offline device from a pending action. A broadcast can
    /// continue as long as it still has at least one destination.
    fn retain_destinations(&mut self, offline: DeviceId) -> bool {
        let action = match self {
            Self::Free(action) | Self::Ending { action, .. } => action,
            Self::Granting(focus) => return focus.to != offline,
        };
        match action {
            Action::Focus { to, .. } => *to != offline,
            Action::Broadcast { members, .. } => {
                members.retain(|(peer, _)| *peer != offline);
                !members.is_empty()
            }
        }
    }
}

struct Switching {
    phase: Phase,
    deadline: Instant,
}

struct Remote {
    peer: DeviceId,
    req: u64,
    cursor: Pt,
    entered_at: Instant,
    /// kontrol asli -> kontrol yang dikirim (setelah tukar Ctrl/Cmd), untuk
    /// Down yang benar-benar terkirim ke peer ini.
    sent: BTreeMap<Control, Control>,
    /// Pointer bersama: kursor milik pemegang. `Motion` diteruskan mentah,
    /// tanpa kursor virtual, jepit, atau lintas tepi.
    follow: bool,
}

enum State {
    Local,
    Switching(Switching),
    Remote(Remote),
    Broadcast(BroadcastSession),
}

enum Crossing {
    Local { at: (i32, i32) },
    Peer { to: DeviceId, cursor: Pt },
}

/// Outward movement at one edge since the pointer reached it.
struct Push {
    edge: DirectedEdge,
    since: Instant,
    last: Instant,
    distance: i64,
    last_step: i64,
}

/// Result of the physical control probe at an edge, before reconciliation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicalHeld {
    NotSampled,
    Clear,
    Held,
    Error,
}

/// One outward push, consumed by the controller alongside the router batch.
/// A contact that cannot issue a lease still needs a dwell timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeStatus {
    Disarmed,
    Held,
    Offline,
    NotReady,
    Mode,
    Display,
    Requested(u64),
}

pub struct Router {
    self_id: DeviceId,
    self_hex: String,
    method: Method,
    drag_exception: bool,
    /// Lihat `RouterIn::SharedOnly`.
    shared_only: bool,
    peers: BTreeMap<DeviceId, PeerParams>,
    local_monitors: Vec<MonitorInfo>,
    peer_monitors: BTreeMap<DeviceId, Vec<MonitorInfo>>,
    geometry: Option<Geometry>,
    edges: Vec<Edge>,
    pub(crate) edge_push: Option<(DirectedEdge, EdgeStatus)>,
    pub(crate) outside_push: bool,
    /// Pre-reconciliation count and result of the single physical probe.
    edge_probe: Option<(usize, PhysicalHeld, Option<HeldSummary>)>,
    barrier_rev: u32,
    barriers_suspended: bool,
    barriers_cur: Vec<Barrier>,
    barrier_edges: Vec<usize>,
    activation: Option<u64>,
    last_req: u64,
    last_grant: u64,
    capture: CaptureMode,
    focus: FocusView,
    state: State,
    /// Kontrol yang Down-nya terlihat lokal (tanpa Up) selagi tidak `Suppress`.
    visible_held: BTreeSet<Control>,
    /// Kontrol yang masih ditahan fisik dari sesi sebelumnya (A -> B) atau
    /// ditekan selama perpindahan: `Down` (auto-repeat) diabaikan, `Up`
    /// dibuang tanpa kirim. Dikosongkan saat kembali lokal.
    stale: BTreeSet<Control>,
    last_pos: Option<(i32, i32)>,
    motion_acc: (i64, i64),
    injected_motion: bool,
    /// Penyangga histeresis: lintas baru hanya setelah kursor pernah menjauh
    /// dari tepi sejak kembali lokal atau gagal pindah.
    armed: bool,
    // Raw motion since shared entry. Pointer position echoes must not count twice.
    entry_motion: Option<Pt>,
    push: Option<Push>,
    edge_hold: EdgeHold,
    /// Posisi OS tempat kursor berangkat (untuk `Release.at` bila tidak ada
    /// posisi lain).
    home: Option<(i32, i32)>,
    poll_at: Option<Instant>,
}

fn add(now: Instant, d: Duration) -> Instant {
    now.checked_add(d).unwrap_or(now)
}

fn swap_control(c: Control) -> Control {
    match c {
        Control::Key(0xE0) => Control::Key(0xE3),
        Control::Key(0xE3) => Control::Key(0xE0),
        Control::Key(0xE4) => Control::Key(0xE7),
        Control::Key(0xE7) => Control::Key(0xE4),
        other => other,
    }
}

/// Selama salah satu Ctrl/GUI masih Down, pasangannya merekam opsi chord ini.
fn mapped_down(sent: &BTreeMap<Control, Control>, c: Control, swap: bool) -> Control {
    let other = swap_control(c);
    if other == c {
        return c;
    }
    let swap = [0xe0, 0xe3, 0xe4, 0xe7]
        .into_iter()
        .find_map(|key| {
            let key = Control::Key(key);
            sent.get(&key).map(|mapped| *mapped != key)
        })
        .unwrap_or(swap);
    if swap {
        other
    } else {
        c
    }
}

impl Router {
    pub fn new(self_id: DeviceId, caps: SourceCaps) -> Self {
        let method = if caps.pointer_observe {
            Method::Observe
        } else if caps.barriers {
            Method::Barriers
        } else {
            Method::None
        };
        Self {
            self_id,
            self_hex: hexid::encode(&self_id),
            method,
            drag_exception: false,
            shared_only: false,
            peers: BTreeMap::new(),
            local_monitors: Vec::new(),
            peer_monitors: BTreeMap::new(),
            geometry: None,
            edges: Vec::new(),
            edge_push: None,
            outside_push: false,
            edge_probe: None,
            barrier_rev: 0,
            barriers_suspended: false,
            barriers_cur: Vec::new(),
            barrier_edges: Vec::new(),
            activation: None,
            last_req: 0,
            last_grant: 0,
            capture: CaptureMode::Observe,
            focus: FocusView::Local,
            state: State::Local,
            visible_held: BTreeSet::new(),
            stale: BTreeSet::new(),
            last_pos: None,
            motion_acc: (0, 0),
            injected_motion: false,
            armed: true,
            entry_motion: None,
            push: None,
            edge_hold: EdgeHold::default(),
            home: None,
            poll_at: None,
        }
    }

    /// Fokus terakhir yang dilaporkan (`FocusChanged`).
    pub fn focus(&self) -> FocusView {
        self.focus.clone()
    }

    /// A cold desktop portal may finish probing after the router is built.
    /// Keep the existing peers, layout, and request counters. The actor
    /// reapplies the layout once the new capture method is available.
    #[cfg(feature = "net")]
    pub(crate) fn enable_barriers(&mut self) {
        if self.method == Method::None {
            self.method = Method::Barriers;
        }
    }

    /// Router diam di `Local` (bukan `Switching`, `Remote`, atau `Broadcast`).
    pub(crate) fn is_local(&self) -> bool {
        matches!(self.state, State::Local)
    }

    /// Focus remains local while the first Broadcast lease is pending.
    pub(crate) fn broadcasting(&self) -> bool {
        matches!(
            &self.state,
            State::Broadcast(_)
                | State::Switching(Switching {
                    phase: Phase::Free(Action::Broadcast { .. })
                        | Phase::Ending {
                            action: Action::Broadcast { .. },
                            ..
                        },
                    ..
                })
        )
    }

    /// Only a reply to the current request may evict a selected member.
    #[cfg(feature = "net")]
    pub(crate) fn broadcast_request(&self, peer: DeviceId, req: u64) -> bool {
        matches!(&self.state, State::Broadcast(b) if b.has_request(peer, req))
    }

    /// Peer yang sedang dikendalikan (`Remote`) atau yang dituju perpindahan
    /// fokus (`Switching`). Pointer bersama: pengikut yang diminta menerima
    /// pointer dari peer itu mengalah (`RouterIn::Focus(Local)`) dulu.
    #[cfg(feature = "net")]
    pub(crate) fn heading(&self) -> Option<DeviceId> {
        match &self.state {
            State::Remote(r) => Some(r.peer),
            State::Switching(sw) => match &sw.phase {
                Phase::Free(Action::Focus { to, .. })
                | Phase::Ending {
                    action: Action::Focus { to, .. },
                    ..
                }
                | Phase::Granting(PendingFocus { to, .. }) => Some(*to),
                _ => None,
            },
            State::Local | State::Broadcast(_) => None,
        }
    }

    #[cfg(feature = "net")]
    pub(crate) fn switching_focus(&self) -> Option<DeviceId> {
        match self.state {
            State::Switching(_) => self.heading(),
            _ => None,
        }
    }

    /// Mode capture yang diminta router terakhir (syarat H5 di engine).
    pub fn capture_mode(&self) -> CaptureMode {
        self.capture
    }

    /// Dipanggil sinkron oleh pemilik capture sesudah ACK untuk batch grant ini.
    #[cfg(any(test, feature = "net"))]
    pub(crate) fn capture_confirmed(&mut self, at: Instant) {
        self.visible_held.clear();
        match &mut self.state {
            State::Remote(r) => r.entered_at = r.entered_at.max(at),
            State::Broadcast(b) => b.entered_at = Some(b.entered_at.unwrap_or(at).max(at)),
            _ => {}
        }
    }

    /// Pengecualian drag: bila aktif dan satu-satunya yang tertahan
    /// adalah tombol mouse, perpindahan tidak ditunda. Bawaan mati.
    pub fn set_drag_exception(&mut self, on: bool) {
        self.drag_exception = on;
    }

    pub fn set_edge_hold(&mut self, hold: EdgeHold) {
        self.edge_hold = hold;
    }

    /// Tenggat terdekat yang butuh `tick`: tenggat `Switching`/anggota
    /// Broadcast, dan selang pengecekan ulang `any_held` selagi menunggu.
    pub fn next_deadline(&self) -> Option<Instant> {
        let pending = match &self.state {
            State::Local => return None,
            State::Switching(sw) => Some(sw.deadline),
            State::Broadcast(b) => b.next_deadline(),
            State::Remote(_) => None,
        };
        pending.into_iter().chain(self.poll_at).min()
    }

    pub fn tick(&mut self, now: Instant, held: &dyn HeldProbe) -> Vec<RouterOut> {
        let mut out = Vec::new();
        self.poll(now, held, &mut out);
        self.finish(now);
        out
    }

    pub fn handle(
        &mut self,
        input: RouterIn,
        now: Instant,
        held: &dyn HeldProbe,
    ) -> Vec<RouterOut> {
        let mut out = Vec::new();
        self.edge_push = None;
        self.outside_push = false;
        self.edge_probe = None;
        self.poll(now, &AssumeHeld, &mut out);
        match input {
            RouterIn::Captured(c) => self.on_captured(c, now, held, &mut out),
            RouterIn::Lease { peer, req, event } => {
                self.on_lease(peer, req, event, now, held, &mut out)
            }
            RouterIn::PeerOnline { peer, params } => {
                if peer != self.self_id {
                    let previous = self.peers.insert(peer, params);
                    let lost_broadcast = self.broadcasting()
                        && !params.broadcast_approved
                        && previous.is_some_and(|p| p.broadcast_approved);
                    if lost_broadcast
                        || (!params.input_ready && previous.is_some_and(|p| p.input_ready))
                    {
                        self.on_target_unavailable(peer, now, held, &mut out);
                    } else {
                        self.apply_barriers(false, &mut out);
                    }
                }
            }
            RouterIn::PeerOffline { peer } => {
                self.peers.remove(&peer);
                self.on_target_unavailable(peer, now, held, &mut out);
            }
            RouterIn::LayoutApplied {
                geometry,
                local_monitors,
                peer_monitors,
            } => self.on_layout(geometry, local_monitors, peer_monitors, &mut out),
            RouterIn::Focus(target) => self.on_focus(target, now, held, &mut out),
            RouterIn::BroadcastStart { members, mode } => {
                self.on_broadcast_start(members, mode, now, held, &mut out)
            }
            RouterIn::BroadcastStop => {
                // A delayed Cancel after a rejected start cannot end unrelated control.
                if self.broadcasting() {
                    self.go_local(Leave::Release, &mut out);
                }
            }
            RouterIn::Follow { peer } => self.on_follow(peer, now, held, &mut out),
            RouterIn::Injected { x, y, dx, dy } => {
                // Hanya pemegang yang diam (`Local` + `Observe`) yang menilai tepi.
                // `visible_held` tidak disentuh: ini bukan input fisik lokal.
                if self.is_local() && self.capture == CaptureMode::Observe {
                    // Posisi lama bisa basi (kursor fisik host ini sebelum
                    // pointer tiba): lintas dinilai dari delta kawat saja,
                    // bukan dari lompatan posisi.
                    self.last_pos = Some((x, y));
                    if (dx, dy) == (0, 0) {
                        // `MoveTo` masuk (pointer baru diserahkan ke sini):
                        // penempatan saja, bukan dorongan.
                        self.motion_acc = (0, 0);
                        self.armed = !self.at_any_edge();
                        self.entry_motion = (!self.armed).then_some((0, 0));
                        self.push = None;
                    } else {
                        self.note_motion((i64::from(dx), i64::from(dy)), true);
                        // Dorongan pengikut hanya menyeberang ke peer BERSAMA:
                        // lintas ke peer klasik mengeluarkan semua pengikut
                        // tanpa jalan menarik pointer kembali.
                        let shared_only = std::mem::replace(&mut self.shared_only, true);
                        self.on_pointer(x, y, true, now, held, &mut out);
                        self.shared_only = shared_only;
                    }
                }
            }
            RouterIn::SharedOnly(on) if on == self.shared_only => {}
            RouterIn::SharedOnly(on) => {
                self.shared_only = on;
                // Sesi ke peer yang tak lagi boleh dituju tidak dibiarkan hidup.
                let keep = match &self.state {
                    State::Local => true,
                    State::Remote(r) => self.reachable(&r.peer),
                    State::Switching(_) | State::Broadcast(_) => false,
                };
                if on && !keep {
                    self.go_local(Leave::Release, &mut out);
                }
                self.apply_barriers(false, &mut out);
            }
        }
        self.poll(now, held, &mut out);
        self.finish(now);
        out
    }

    // -------------------------------------------------------------- basics

    fn new_req(&mut self) -> u64 {
        self.last_req += 1;
        self.last_req
    }

    fn new_grant(&mut self) -> u64 {
        self.last_grant += 1;
        self.last_grant
    }

    fn take(&mut self) -> State {
        std::mem::replace(&mut self.state, State::Local)
    }

    fn set_focus(&mut self, view: FocusView, out: &mut Vec<RouterOut>) {
        if self.focus != view {
            self.focus = view.clone();
            out.push(RouterOut::FocusChanged(view));
        }
    }

    fn finish(&mut self, now: Instant) {
        let waiting = match &self.state {
            State::Switching(sw) => matches!(
                sw.phase,
                Phase::Free(_) | Phase::Granting(PendingFocus { granted: true, .. })
            ),
            State::Broadcast(b) => b.waiting_for_release(),
            _ => false,
        };
        self.poll_at = waiting.then(|| add(now, HELD_POLL));
    }

    /// Tuts atau tombol tertahan? `Err` dari probe = tertahan.
    fn blocked_visible(&self, held: &dyn HeldProbe) -> bool {
        if self.visible_held.is_empty() {
            return held.any_held().unwrap_or(true);
        }
        !self.drag_exception
            || self
                .visible_held
                .iter()
                .any(|c| !matches!(c, Control::Button(_)))
    }

    // Only reconcile at a local edge, before requesting a lease. The OS can
    // contradict a lost Up, but a failed probe can never prove a release.
    // No Up is generated and the remote control ledger is untouched.
    fn edge_blocked(&mut self, held: &dyn HeldProbe) -> bool {
        debug_assert!(self.is_local());
        let (physical, summary) = match held.held_sample() {
            Ok((false, counts)) => (PhysicalHeld::Clear, counts),
            Ok((true, counts)) => (PhysicalHeld::Held, counts),
            Err(_) => (PhysicalHeld::Error, None),
        };
        self.edge_probe = Some((self.visible_held.len(), physical, summary));
        if physical == PhysicalHeld::Clear {
            self.visible_held.clear();
            return false;
        }
        self.blocked_visible(&AssumeHeld)
    }

    fn source_unavailable(&self) -> Option<UnavailableReason> {
        match self.method {
            Method::None => Some(UnavailableReason::NoSource),
            Method::Barriers if self.activation.is_none() => Some(UnavailableReason::NoActivation),
            _ => None,
        }
    }

    /// Peer online yang boleh dituju (lihat `RouterIn::SharedOnly`).
    fn reachable(&self, peer: &DeviceId) -> bool {
        self.peers
            .get(peer)
            .is_some_and(|p| p.input_ready && (p.shared || !self.shared_only))
    }

    // --------------------------------------------------------------- layout

    fn on_layout(
        &mut self,
        geometry: Geometry,
        local_monitors: Vec<MonitorInfo>,
        peer_monitors: BTreeMap<DeviceId, Vec<MonitorInfo>>,
        out: &mut Vec<RouterOut>,
    ) {
        self.geometry = Some(geometry);
        self.local_monitors = local_monitors;
        if self.broadcasting() {
            self.check_broadcast_displays(&peer_monitors, out);
        }
        self.peer_monitors = peer_monitors;
        self.rebuild_edges();
        self.apply_barriers(true, out);
        if let Some(at) = self.last_pos {
            self.cancel_departed_edge(at, out);
        }
        let remote = match &self.state {
            // `follow`: kursor milik pemegang, tidak ada yang dijepit di sini.
            State::Remote(r) if !r.follow => Some((r.peer, r.cursor)),
            _ => None,
        };
        if let Some((peer, cursor)) = remote {
            let surfaces = self.peer_surfaces(peer);
            if surfaces.is_empty() {
                self.go_local(Leave::Release, out);
            } else if !surfaces.iter().any(|s| contains(&s.rect, cursor)) {
                let nearest = nearest_surface(&surfaces, cursor);
                if let (Some((c, s)), State::Remote(r)) = (nearest, &mut self.state) {
                    r.cursor = c;
                    if self.peers.get(&r.peer).is_none_or(|p| p.pointer_absolute) {
                        let (x, y) = norm_in(&s.rect, c);
                        out.push(RouterOut::Send {
                            peer: r.peer,
                            input: Input::MoveTo {
                                monitor: s.index,
                                x,
                                y,
                            },
                        });
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------- captured

    fn on_captured(
        &mut self,
        c: Captured,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        match c {
            // Input saat menunggu lease bukan bagian dari sesi tujuan; bila terlambat keluar
            // dari antrean, jangan terapkan lagi di layar tujuan (hindari gerak/tombol nyasar).
            Captured::Input { at, .. }
                if match &self.state {
                    State::Remote(remote) => at < remote.entered_at,
                    State::Broadcast(b) => b.entered_at.is_some_and(|start| at < start),
                    _ => false,
                } => {}
            Captured::Input { input, .. } => self.on_input(input, now, held, out),
            Captured::Pointer { x, y, .. } => self.on_pointer(x, y, false, now, held, out),
            Captured::Activated {
                rev,
                activation,
                barrier,
                x,
                y,
            } => self.on_activated(rev, activation, barrier, x, y, now, held, out),
            Captured::Chord(action) => {
                match action {
                    ChordAction::ReturnLocal | ChordAction::StopBroadcast => {}
                }
                self.go_local(Leave::Release, out);
            }
            Captured::ForceLocal(reason) => {
                match reason {
                    // Compositor sudah melepas aktivasi sendiri.
                    ForceReason::CompositorReleased => self.activation = None,
                    ForceReason::SecureInput
                    | ForceReason::TapTimeout
                    | ForceReason::Watchdog
                    | ForceReason::Overflow => {}
                }
                self.go_local(Leave::Release, out);
            }
            Captured::Stopped(_) => {
                // Lepas yang terjadi saat sumber mati tidak pernah terlihat; probe `any_held`
                // tetap menjaga tombol yang benar-benar masih ditahan.
                self.visible_held.clear();
                self.go_local(Leave::SourceStopped, out);
                self.activation = None;
            }
        }
    }

    /// `fresh`: the accumulated motion belongs to this event. A captured
    /// position follows its own `Motion`, which was already counted.
    fn on_pointer(
        &mut self,
        x: i32,
        y: i32,
        fresh: bool,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        if !matches!(self.state, State::Local | State::Switching(_)) {
            return;
        }
        self.last_pos = Some((x, y));
        // Only device motion can push. A position also jumps when the cursor is
        // placed, for example when a shared pointer arrives while an older local
        // sample is still queued. Such a jump must not cross an edge.
        let delta = std::mem::take(&mut self.motion_acc);
        if self.cancel_departed_edge((x, y), out) {
            return;
        }
        if !matches!(self.state, State::Local) || self.method != Method::Observe {
            return;
        }
        if !self.at_any_edge() {
            self.armed = true;
            self.entry_motion = None;
            self.push = None;
        }
        self.try_cross_observe(delta, fresh, now, held, out);
    }

    /// Gerakan lokal tetap milik komputer asal jika kursor meninggalkan rute
    /// sebelum tujuan siap menerima input.
    fn cancel_departed_edge(&mut self, at: (i32, i32), out: &mut Vec<RouterOut>) -> bool {
        let State::Switching(Switching {
            phase:
                Phase::Granting(PendingFocus {
                    to,
                    req,
                    edge: Some(edge),
                    ..
                }),
            ..
        }) = &self.state
        else {
            return false;
        };
        let (x, y) = at;
        let entry = self.local_monitor_at(x, y).and_then(|lm| {
            let g = lm.layout_point(x, y);
            if !on_edge(edge, g) {
                return None;
            }
            let route = self
                .edges
                .iter()
                .find(|e| &e.edge == edge && e.src_rect == lm.rect)?;
            match self.edge_target(route, along(edge.side(), g))? {
                Target::Peer { to: peer, cursor } if peer == *to => Some(cursor),
                _ => None,
            }
        });
        if let Some(cursor) = entry {
            // A diagonal movement can slide along the boundary during the
            // grant round trip. Place the cursor once, at its latest position.
            // Never forward queued local input or change the requested peer.
            if let State::Switching(Switching {
                phase: Phase::Granting(pending),
                ..
            }) = &mut self.state
            {
                pending.cursor = cursor;
                self.home = Some(at);
            }
            return false;
        }
        out.push(RouterOut::EndLease {
            peer: *to,
            req: *req,
        });
        self.restore_local(Leave::At(at), out);
        self.armed = !self.at_any_edge();
        true
    }

    /// Kursor (posisi terakhir) berada di tepi rute mana pun, tanpa memandang
    /// arah atau kesiapan tujuan.
    fn at_any_edge(&self) -> bool {
        let Some((x, y)) = self.last_pos else {
            return false;
        };
        let Some(lm) = self.local_monitor_at(x, y) else {
            return false;
        };
        let g = lm.layout_point(x, y);
        self.edges
            .iter()
            .any(|e| e.src_dev == self.self_hex && e.src_rect == lm.rect && on_edge(&e.edge, g))
    }

    /// The desktop may have consumed releases and repositioned the cursor
    /// while locked. New handoffs still check the physical held-key probe.
    #[cfg(feature = "net")]
    pub(crate) fn resume_observation(&mut self) {
        self.visible_held.clear();
        self.last_pos = None;
        self.reset_push();
    }

    fn reset_push(&mut self) {
        self.push = None;
        self.motion_acc = (0, 0);
        if let Some(entry) = &mut self.entry_motion {
            *entry = (0, 0);
        }
    }

    fn note_motion(&mut self, delta: Pt, injected: bool) {
        // A follower reports its position with its motion. A local mouse
        // reports them separately. Never add a pending local delta to a
        // follower's sample or let one source finish the other's push.
        if self.injected_motion != injected {
            self.reset_push();
            self.injected_motion = injected;
        }
        self.motion_acc.0 = self.motion_acc.0.saturating_add(delta.0);
        self.motion_acc.1 = self.motion_acc.1.saturating_add(delta.1);
        if self
            .push
            .as_ref()
            .is_some_and(|push| outward(push.edge.side(), delta) < 0)
        {
            self.push = None;
        }
        if let Some(acc) = self.entry_motion.as_mut() {
            let add = |prev: i64, d: i64| {
                if d != 0 && d.signum() != prev.signum() {
                    d
                } else {
                    prev.saturating_add(d)
                }
            };
            *acc = (add(acc.0, delta.0), add(acc.1, delta.1));
        }
    }

    /// Whether the push on `edge` has been held long and far enough. The
    /// movement that brought the pointer to the edge only starts the push.
    fn pushed_through(&mut self, edge: &DirectedEdge, by: i64, now: Instant) -> bool {
        if self.edge_hold == EdgeHold::NONE {
            return true;
        }
        let Some(push) = self.push.as_mut().filter(|push| {
            push.edge == *edge && now.saturating_duration_since(push.last) <= EDGE_PAUSE
        }) else {
            self.push = Some(Push {
                edge: edge.clone(),
                since: now,
                last: now,
                distance: 0,
                last_step: 0,
            });
            return false;
        };
        // The position report paired with a Motion is not a second push.
        if by == 0 {
            return false;
        }
        // Require two continuing samples after contact. A rapidly decaying
        // flick towards a scrollbar must not lend its overshoot to a nudge.
        let steady = push.last_step > 0 && by.saturating_mul(2) >= push.last_step;
        push.distance = if steady {
            push.distance.saturating_add(by)
        } else {
            by
        };
        push.last = now;
        push.last_step = by;
        steady
            && push.distance >= self.edge_hold.distance
            && now.saturating_duration_since(push.since) >= self.edge_hold.time
    }

    fn try_cross_observe(
        &mut self,
        delta: Pt,
        fresh: bool,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        if !matches!(self.state, State::Local) || self.method != Method::Observe {
            return;
        }
        let Some((x, y)) = self.last_pos else { return };
        let Some(lm) = self.local_monitor_at(x, y) else {
            return;
        };
        let g = lm.layout_point(x, y);
        let mut best: Option<(i64, usize)> = None;
        for (i, e) in self.edges.iter().enumerate() {
            let side = e.edge.side();
            if e.src_dev != self.self_hex || e.src_rect != lm.rect || !on_edge(&e.edge, g) {
                continue;
            }
            let o = outward(side, delta);
            if o > 0 && best.is_none_or(|(b, _)| o > b) {
                best = Some((o, i));
            }
        }
        let Some((by, i)) = best else {
            if let Some(edge) = self.geometry.as_ref().and_then(|geo| {
                geo.offline_contacts.iter().find(|e| {
                    e.source().device == self.self_hex
                        && on_edge(e, g)
                        && outward(e.side(), delta) > 0
                        && geo
                            .monitors()
                            .iter()
                            .any(|m| &m.id == e.source() && m.rect == Some(lm.rect))
                })
            }) {
                self.edge_push = Some((edge.clone(), EdgeStatus::Offline));
            } else {
                let r = lm.rect;
                self.outside_push = (g.0 == r.x && delta.0 < 0)
                    || (g.0 == r.x + r.width - 1 && delta.0 > 0)
                    || (g.1 == r.y && delta.1 < 0)
                    || (g.1 == r.y + r.height - 1 && delta.1 > 0);
            }
            return;
        };
        let e = &self.edges[i];
        if !self.armed {
            // Ignore small residual movement on arrival, but accept a deliberate
            // reversal even when the OS keeps reporting the same boundary pixel.
            if self
                .entry_motion
                .is_none_or(|motion| outward(e.edge.side(), motion) < 8)
            {
                self.edge_push = Some((e.edge.clone(), EdgeStatus::Disarmed));
                return;
            }
            self.armed = true;
            self.entry_motion = None;
        }
        let Some(Target::Peer { to, cursor }) = self.edge_target(e, along(e.edge.side(), g)) else {
            let why = if !self.peers.contains_key(&e.dst_dev) {
                EdgeStatus::Offline
            } else if !self.peers[&e.dst_dev].input_ready {
                EdgeStatus::NotReady
            } else if !self.reachable(&e.dst_dev) {
                EdgeStatus::Mode
            } else {
                EdgeStatus::Display
            };
            self.edge_push = Some((e.edge.clone(), why));
            return;
        };
        let edge = e.edge.clone();
        if !self.pushed_through(&edge, if fresh { by } else { 0 }, now) {
            return;
        }
        if self.edge_blocked(held) {
            self.reset_push();
            self.edge_push = Some((edge, EdgeStatus::Held));
            return;
        }
        self.home = Some((x, y));
        self.state = self.launch_focus(to, cursor, Some(edge.clone()), false, now, out);
        self.edge_push = Some((edge, EdgeStatus::Requested(self.last_req)));
    }

    #[cfg(feature = "net")]
    pub(crate) fn edge_context(&self) -> (bool, usize, PhysicalHeld, Option<HeldSummary>) {
        let (count, probe, summary) =
            self.edge_probe
                .unwrap_or((self.visible_held.len(), PhysicalHeld::NotSampled, None));
        (self.armed, count, probe, summary)
    }

    #[cfg(feature = "net")]
    pub(crate) fn still_on(&self, edge: &DirectedEdge) -> bool {
        self.last_pos.is_some_and(|(x, y)| {
            self.local_monitor_at(x, y).is_some_and(|lm| {
                on_edge(edge, lm.layout_point(x, y))
                    && self.geometry.as_ref().is_some_and(|geo| {
                        (geo.routes().contains(edge) || geo.offline_contacts.contains(edge))
                            && geo
                                .monitors()
                                .iter()
                                .any(|m| &m.id == edge.source() && m.rect == Some(lm.rect))
                    })
            })
        })
    }

    fn on_input(
        &mut self,
        input: Input,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        if self.capture == CaptureMode::Suppress {
            match input {
                Input::Down(c)
                    if self.stale.contains(&c) || matches!(self.state, State::Switching(_)) =>
                {
                    self.stale.insert(c);
                    return;
                }
                Input::Up(c) if self.stale.remove(&c) => return,
                _ => {}
            }
        }
        match self.take() {
            State::Remote(mut r) => match self.remote_input(&mut r, input, out) {
                None => self.state = State::Remote(r),
                Some(Crossing::Local { at }) => {
                    self.leave_remote(r, Leave::At(at), out);
                }
                Some(Crossing::Peer { to, cursor }) => {
                    let action = Action::Focus {
                        to,
                        cursor,
                        follow: false,
                    };
                    self.state = self.begin_a_to_b(r, action, now, held, out);
                }
            },
            State::Broadcast(mut b) => {
                if b.entered_at.is_none() {
                    self.track_visible(input);
                } else {
                    self.bcast_dispatch(&mut b, input, out);
                }
                self.state = self.bcast_settle(b, out);
            }
            other => {
                self.state = other;
                if self.capture == CaptureMode::Observe {
                    self.track_visible(input);
                }
                if let Input::Motion { dx, dy } = input {
                    if matches!(self.state, State::Local) && self.method == Method::Observe {
                        let d = (i64::from(dx), i64::from(dy));
                        self.note_motion(d, false);
                        self.try_cross_observe(d, true, now, held, out);
                    }
                }
            }
        }
    }

    fn track_visible(&mut self, input: Input) {
        if matches!(input, Input::Down(_) | Input::Up(_)) {
            self.reset_push();
        }
        match input {
            Input::Down(c) => {
                self.visible_held.insert(c);
            }
            Input::Up(c) => {
                self.visible_held.remove(&c);
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- remote

    fn remote_input(
        &mut self,
        r: &mut Remote,
        input: Input,
        out: &mut Vec<RouterOut>,
    ) -> Option<Crossing> {
        let params = self.peers.get(&r.peer).copied();
        let swap = params.is_some_and(|p| p.swap_ctrl_cmd);
        match input {
            Input::Down(c) => {
                let sent = mapped_down(&r.sent, c, swap);
                if let std::collections::btree_map::Entry::Vacant(v) = r.sent.entry(c) {
                    v.insert(sent);
                    out.push(RouterOut::Send {
                        peer: r.peer,
                        input: Input::Down(sent),
                    });
                }
                None
            }
            Input::Up(c) => {
                if let Some(sent) = r.sent.remove(&c) {
                    out.push(RouterOut::Send {
                        peer: r.peer,
                        input: Input::Up(sent),
                    });
                }
                None
            }
            Input::Scroll { .. } => {
                out.push(RouterOut::Send {
                    peer: r.peer,
                    input,
                });
                None
            }
            Input::Motion { .. } if r.follow => {
                out.push(RouterOut::Send {
                    peer: r.peer,
                    input,
                });
                None
            }
            Input::Motion { dx, dy } => {
                self.remote_motion(r, (i64::from(dx), i64::from(dy)), params, out)
            }
            // Sumber tidak pernah mengirim `MoveTo`; dibuang.
            Input::MoveTo { .. } => None,
        }
    }

    fn remote_motion(
        &mut self,
        r: &mut Remote,
        d: Pt,
        params: Option<PeerParams>,
        out: &mut Vec<RouterOut>,
    ) -> Option<Crossing> {
        let surfaces = self.peer_surfaces(r.peer);
        if surfaces.is_empty() {
            return None;
        }
        let new = (r.cursor.0 + d.0, r.cursor.1 + d.1);
        let mut crossing = None;
        let target = if surfaces.iter().any(|s| contains(&s.rect, new)) {
            new
        } else {
            // Utamakan monitor tempat kursor berasal agar lintasan diagonal tidak melompat ke layar sebelah.
            if let Some(os) = surfaces.iter().find(|os| contains(&os.rect, r.cursor)) {
                let c = clamp_into(&os.rect, new);
                crossing = self.crossing_from(r, os, new, c);
            }
            // Titik terdekat pada gabungan monitor tujuan.
            let (clamped, s) = nearest_surface(&surfaces, new)?;
            if crossing.is_none() {
                crossing = self.crossing_from(r, s, new, clamped);
            }
            clamped
        };
        if crossing.is_some() {
            return crossing;
        }
        if target == r.cursor {
            return None;
        }
        let from = r.cursor;
        r.cursor = target;
        if params.is_none_or(|p| p.pointer_absolute) {
            if let Some(s) = surfaces.iter().find(|s| contains(&s.rect, target)) {
                let (x, y) = norm_in(&s.rect, target);
                out.push(RouterOut::Send {
                    peer: r.peer,
                    input: Input::MoveTo {
                        monitor: s.index,
                        x,
                        y,
                    },
                });
            }
        } else if let (Some(dx), Some(dy)) = (to_i32(target.0 - from.0), to_i32(target.1 - from.1))
        {
            out.push(RouterOut::Send {
                peer: r.peer,
                input: Input::Motion { dx, dy },
            });
        }
        None
    }

    /// Kursor virtual mendorong keluar gabungan monitor: cari rute dari monitor
    /// `s` yang dilewati ke perangkat lain atau kembali ke perangkat sendiri.
    fn crossing_from(&self, r: &Remote, s: &Surface, new: Pt, clamped: Pt) -> Option<Crossing> {
        let rect = s.rect;
        let mut sides: Vec<(i64, Side)> = Vec::new();
        if new.0 >= rect.x + rect.width {
            sides.push((new.0 - (rect.x + rect.width) + 1, Side::Right));
        }
        if new.0 < rect.x {
            sides.push((rect.x - new.0, Side::Left));
        }
        if new.1 >= rect.y + rect.height {
            sides.push((new.1 - (rect.y + rect.height) + 1, Side::Bottom));
        }
        if new.1 < rect.y {
            sides.push((rect.y - new.1, Side::Top));
        }
        sides.sort_by_key(|(mag, _)| std::cmp::Reverse(*mag));
        let peer_hex = hexid::encode(&r.peer);
        for (_, side) in sides {
            let pos = if contains(&rect, r.cursor) {
                let (start, end, boundary) = match side {
                    Side::Left => (r.cursor.0, new.0, rect.x),
                    Side::Right => (r.cursor.0, new.0, rect.x + rect.width),
                    Side::Top => (r.cursor.1, new.1, rect.y),
                    Side::Bottom => (r.cursor.1, new.1, rect.y + rect.height),
                };
                // Ambil koordinat saat gerak menyentuh tepi bersama. Ujung gerak
                // diagonal sudah dapat berada di luar bagian tepi yang terhubung.
                let distance = i128::from(start.abs_diff(end));
                let progress = i128::from(start.abs_diff(boundary));
                let from = i128::from(along(side, r.cursor));
                let delta = i128::from(along(side, new)) - from;
                (from + (delta * progress).div_euclid(distance)) as i64
            } else {
                along(side, clamped)
            };
            let found = self.edges.iter().find(|e| {
                let seg = e.edge.segment();
                e.src_dev == peer_hex
                    && e.src_rect == rect
                    && e.edge.side() == side
                    && (seg.start..seg.end).contains(&pos)
            });
            let Some(e) = found else { continue };
            let Some(target) = self.edge_target(e, pos) else {
                continue;
            };
            return Some(match target {
                Target::Local { at } => Crossing::Local { at },
                Target::Peer { to, cursor } => Crossing::Peer { to, cursor },
            });
        }
        None
    }

    fn release_ups(&self, r: &Remote, out: &mut Vec<RouterOut>) {
        for sent in r.sent.values() {
            out.push(RouterOut::Send {
                peer: r.peer,
                input: Input::Up(*sent),
            });
        }
    }

    fn leave_remote(&mut self, r: Remote, how: Leave, out: &mut Vec<RouterOut>) {
        if !matches!(how, Leave::LeaseEnded) {
            self.release_ups(&r, out);
            out.push(RouterOut::EndLease {
                peer: r.peer,
                req: r.req,
            });
        }
        self.restore_local(how, out);
    }

    // --------------------------------------------------------------- barrier

    #[allow(clippy::too_many_arguments)]
    fn on_activated(
        &mut self,
        rev: u32,
        activation: u64,
        barrier: u32,
        x: i32,
        y: i32,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        if self.method != Method::Barriers {
            return;
        }
        let reject = |out: &mut Vec<RouterOut>| {
            out.push(RouterOut::Release {
                activation: Some(activation),
                at: None,
            })
        };
        if rev != self.barrier_rev {
            reject(out);
            return;
        }
        if !matches!(self.state, State::Local) {
            if self.activation != Some(activation) {
                reject(out);
            }
            return;
        }
        let edge_idx = usize::try_from(barrier)
            .ok()
            .and_then(|b| b.checked_sub(1))
            .and_then(|b| self.barrier_edges.get(b).copied());
        let Some(i) = edge_idx else {
            reject(out);
            return;
        };
        let e = &self.edges[i];
        let Some(lm) = self.local_monitor_for_rect(e.src_rect) else {
            reject(out);
            return;
        };
        let seg = e.edge.segment();
        let raw = along(e.edge.side(), lm.layout_point(x, y));
        let pos = raw.clamp(seg.start, seg.end - 1);
        let Some(Target::Peer { to, cursor }) = self.edge_target(e, pos) else {
            reject(out);
            return;
        };
        let Some(params) = self.peers.get(&to).copied() else {
            reject(out);
            return;
        };
        let edge = e.edge.clone();
        // Activated can report a position just outside a zone. A later
        // Release must land inside the original monitor, including when a
        // peer rejects the request before any pointer motion.
        let inside = clamp_into(&lm.rect, lm.layout_point(x, y));
        let (Some(x), Some(y)) = (to_i32(inside.0 - lm.tx), to_i32(inside.1 - lm.ty)) else {
            reject(out);
            return;
        };
        self.activation = Some(activation);
        self.home = Some((x, y));
        self.last_pos = Some((x, y));
        if self.edge_blocked(held) {
            self.state = State::Switching(Switching {
                phase: Phase::Free(Action::Focus {
                    to,
                    cursor,
                    follow: false,
                }),
                deadline: add(now, params.grant_timeout),
            });
        } else {
            self.state = self.launch_focus(to, cursor, None, false, now, out);
            self.edge_push = Some((edge, EdgeStatus::Requested(self.last_req)));
        }
    }
}

#[cfg(test)]
mod tests;
