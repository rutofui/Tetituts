//! Router input (WS-13, K-1/K-3/K-6, D-05/D-09/D-20): mesin status murni di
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
//! - Galat `warp`/`release` tidak fatal (H6); router tidak bergantung padanya.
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

use crate::broadcast::{Broadcast, Mode, TargetInput};
use crate::layout::{normalize, Availability, DirectedEdge, Geometry, MonitorId, Rect, Side};
use crate::layout_doc::hexid;
use crate::lease::{Control, Input, Session};
use crate::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, ChordAction, ForceReason, SourceCaps,
};
use crate::proto::{
    DenyReason, DeviceId, EndReason, FocusTarget, FocusView, LeasePurpose, MonitorInfo,
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

/// Selang pengecekan ulang `any_held` selagi perpindahan ditunda.
pub const HELD_POLL: Duration = Duration::from_millis(25);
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
}

/// Hasil lease untuk satu `req`, dari `ControllerLease` di engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseEvent {
    Granted,
    Denied(DenyReason),
    Ended(EndReason),
    /// Tenggat lokal pengendali (D-05 butir 1).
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
    /// Cadangan untuk WS-30/WS-76; router saat ini membawa posisi di `Release.at`.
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

/// Pembaca keadaan fisik "ada tuts atau tombol tertahan" (`CaptureControl::any_held`).
pub trait HeldProbe {
    /// `Err` dianggap tertahan (perpindahan ditunda).
    fn any_held(&self) -> io::Result<bool>;
}

impl<T: CaptureControl + ?Sized> HeldProbe for T {
    fn any_held(&self) -> io::Result<bool> {
        CaptureControl::any_held(self)
    }
}

/// `Box<dyn CaptureControl>` dari `InputSource::start` dapat diberikan langsung
/// sebagai `&dyn HeldProbe` (`&control`).
impl HeldProbe for Box<dyn CaptureControl> {
    fn any_held(&self) -> io::Result<bool> {
        CaptureControl::any_held(&**self)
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
/// Monitor lokal dalam koordinat OS: x, y, lebar, tinggi.
type MonRect = (i64, i64, i64, i64);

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
struct Leave {
    /// Router masih menganggap lease hidup: kirim `Up` dan `EndLease`.
    lease_alive: bool,
    /// Sumber capture masih hidup: boleh mengeluarkan `SetCapture`/`Release`.
    source_alive: bool,
    /// Posisi OS untuk `Release`; `None` memakai posisi saat berangkat.
    at: Option<(i32, i32)>,
}

enum Action {
    Focus {
        to: DeviceId,
        cursor: Pt,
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
    Granting {
        to: DeviceId,
        cursor: Pt,
        req: u64,
        /// `Granted` sudah tiba tetapi ditunda karena ada yang tertahan.
        granted: bool,
    },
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
}

enum MemberState {
    Requested,
    /// `Granted` tiba, menunggu tidak ada yang tertahan sebelum `Suppress`.
    Granted,
    Joined(Session),
}

struct BMember {
    req: u64,
    monitor: u16,
    deadline: Instant,
    state: MemberState,
}

struct Bcast {
    group: Broadcast,
    members: BTreeMap<DeviceId, BMember>,
    suppressing: bool,
    /// Kontrol yang Down-nya sudah di-dispatch tanpa Up.
    held: BTreeSet<Control>,
    /// Monitor lokal tempat Broadcast dimulai (koordinat OS: x, y, w, h).
    mon: MonRect,
    cursor: Pt,
}

enum State {
    Local,
    Switching(Switching),
    Remote(Remote),
    Broadcast(Bcast),
}

enum Crossing {
    Local { at: (i32, i32) },
    Peer { to: DeviceId, cursor: Pt },
}

pub struct Router {
    self_id: DeviceId,
    self_hex: String,
    method: Method,
    drag_exception: bool,
    peers: BTreeMap<DeviceId, PeerParams>,
    local_monitors: Vec<MonitorInfo>,
    peer_monitors: BTreeMap<DeviceId, Vec<MonitorInfo>>,
    geometry: Option<Geometry>,
    edges: Vec<Edge>,
    barrier_rev: u32,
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
    /// Penyangga histeresis: lintas baru hanya setelah kursor pernah menjauh
    /// dari tepi sejak kembali lokal atau gagal pindah.
    armed: bool,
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

fn contains(r: &Rect, p: Pt) -> bool {
    p.0 >= r.x && p.0 < r.x + r.width && p.1 >= r.y && p.1 < r.y + r.height
}

fn clamp_into(r: &Rect, p: Pt) -> Pt {
    (
        p.0.clamp(r.x, r.x + r.width - 1),
        p.1.clamp(r.y, r.y + r.height - 1),
    )
}

fn dist2(a: Pt, b: Pt) -> i128 {
    let dx = i128::from(a.0 - b.0);
    let dy = i128::from(a.1 - b.1);
    dx * dx + dy * dy
}

fn at_boundary(side: Side, boundary: i64, g: Pt) -> bool {
    match side {
        Side::Right => g.0 >= boundary - 1,
        Side::Left => g.0 <= boundary,
        Side::Bottom => g.1 >= boundary - 1,
        Side::Top => g.1 <= boundary,
    }
}

fn along(side: Side, g: Pt) -> i64 {
    match side {
        Side::Left | Side::Right => g.1,
        Side::Top | Side::Bottom => g.0,
    }
}

fn outward(side: Side, d: Pt) -> i64 {
    match side {
        Side::Right => d.0,
        Side::Left => -d.0,
        Side::Bottom => d.1,
        Side::Top => -d.1,
    }
}

fn norm_in(r: &Rect, p: Pt) -> (u16, u16) {
    let conv = |c: i64, origin: i64, span: i64| {
        let local = (c - origin).clamp(0, i64::from(i32::MAX)) as i32;
        normalize(local, span.clamp(0, i64::from(u32::MAX)) as u32)
    };
    (conv(p.0, r.x, r.width), conv(p.1, r.y, r.height))
}

fn to_i32(v: i64) -> Option<i32> {
    i32::try_from(v).ok()
}

fn joined(b: &Bcast) -> Vec<DeviceId> {
    b.members
        .iter()
        .filter(|(_, m)| matches!(m.state, MemberState::Joined(_)))
        .map(|(p, _)| *p)
        .collect()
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
            peers: BTreeMap::new(),
            local_monitors: Vec::new(),
            peer_monitors: BTreeMap::new(),
            geometry: None,
            edges: Vec::new(),
            barrier_rev: 0,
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
            armed: true,
            home: None,
            poll_at: None,
        }
    }

    /// Fokus terakhir yang dilaporkan (`FocusChanged`).
    pub fn focus(&self) -> FocusView {
        self.focus.clone()
    }

    /// Mode capture yang diminta router terakhir (syarat H5 di engine).
    pub fn capture_mode(&self) -> CaptureMode {
        self.capture
    }

    /// Pengecualian drag (WS-76): bila aktif dan satu-satunya yang tertahan
    /// adalah tombol mouse, perpindahan tidak ditunda. Bawaan mati.
    pub fn set_drag_exception(&mut self, on: bool) {
        self.drag_exception = on;
    }

    /// Tenggat terdekat yang butuh `tick`: tenggat `Switching`/anggota
    /// Broadcast, dan selang pengecekan ulang `any_held` selagi menunggu.
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut best: Option<Instant> = None;
        let mut take = |t: Instant| best = Some(best.map_or(t, |b| b.min(t)));
        match &self.state {
            State::Switching(sw) => take(sw.deadline),
            State::Broadcast(b) => {
                for m in b.members.values() {
                    if !matches!(m.state, MemberState::Joined(_)) {
                        take(m.deadline);
                    }
                }
            }
            _ => {}
        }
        if let (Some(p), true) = (self.poll_at, !matches!(self.state, State::Local)) {
            take(p);
        }
        best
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
        self.poll(now, &AssumeHeld, &mut out);
        match input {
            RouterIn::Captured(c) => self.on_captured(c, now, held, &mut out),
            RouterIn::Lease { peer, req, event } => {
                self.on_lease(peer, req, event, now, held, &mut out)
            }
            RouterIn::PeerOnline { peer, params } => {
                if peer != self.self_id {
                    self.peers.insert(peer, params);
                    self.apply_barriers(false, &mut out);
                }
            }
            RouterIn::PeerOffline { peer } => self.on_peer_offline(peer, now, held, &mut out),
            RouterIn::LayoutApplied {
                geometry,
                local_monitors,
                peer_monitors,
            } => self.on_layout(geometry, local_monitors, peer_monitors, &mut out),
            RouterIn::Focus(target) => self.on_focus(target, now, held, &mut out),
            RouterIn::BroadcastStart { members, mode } => {
                self.on_broadcast_start(members, mode, now, held, &mut out)
            }
            RouterIn::BroadcastStop => self.go_local(
                Leave {
                    lease_alive: true,
                    source_alive: true,
                    at: None,
                },
                &mut out,
            ),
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
                Phase::Free(_) | Phase::Granting { granted: true, .. }
            ),
            State::Broadcast(b) => b
                .members
                .values()
                .any(|m| matches!(m.state, MemberState::Granted)),
            _ => false,
        };
        self.poll_at = waiting.then(|| add(now, HELD_POLL));
    }

    /// Tuts atau tombol tertahan? `Err` dari probe = tertahan.
    fn blocked(&self, tracked: &[Control], held: &dyn HeldProbe) -> bool {
        if self.drag_exception
            && !tracked.is_empty()
            && tracked.iter().all(|c| matches!(c, Control::Button(_)))
        {
            return false;
        }
        !tracked.is_empty() || held.any_held().unwrap_or(true)
    }

    fn blocked_visible(&self, held: &dyn HeldProbe) -> bool {
        let tracked: Vec<Control> = self.visible_held.iter().copied().collect();
        self.blocked(&tracked, held)
    }

    // ------------------------------------------------------------ geometry

    fn rect_of(&self, id: &MonitorId) -> Option<Rect> {
        self.geometry
            .as_ref()?
            .monitors()
            .iter()
            .find(|m| &m.id == id)
            .and_then(|m| m.rect)
    }

    fn local_mon(&self, info: &MonitorInfo) -> Option<LocalMon> {
        let id = MonitorId {
            device: self.self_hex.clone(),
            monitor: info.id.clone(),
        };
        let rect = self.rect_of(&id)?;
        Some(LocalMon {
            rect,
            tx: rect.x - i64::from(info.x),
            ty: rect.y - i64::from(info.y),
        })
    }

    fn local_monitor_at(&self, x: i32, y: i32) -> Option<LocalMon> {
        let info = self.local_monitors.iter().find(|m| {
            x >= m.x
                && i64::from(x) < i64::from(m.x) + i64::from(m.w)
                && y >= m.y
                && i64::from(y) < i64::from(m.y) + i64::from(m.h)
        })?;
        self.local_mon(info)
    }

    fn local_monitor_for_rect(&self, rect: Rect) -> Option<LocalMon> {
        self.local_monitors
            .iter()
            .filter_map(|m| self.local_mon(m))
            .find(|lm| lm.rect == rect)
    }

    fn monitor_index(&self, dev: &DeviceId, monitor: &str) -> Option<u16> {
        let pos = self
            .peer_monitors
            .get(dev)?
            .iter()
            .position(|m| m.id == monitor)?;
        u16::try_from(pos).ok()
    }

    /// Monitor tujuan yang online, tertempatkan, dan dikenal peer; cermin
    /// (persegi sama) digabung.
    fn peer_surfaces(&self, peer: DeviceId) -> Vec<Surface> {
        let Some(geo) = self.geometry.as_ref() else {
            return Vec::new();
        };
        let hex = hexid::encode(&peer);
        let mut out: Vec<Surface> = Vec::new();
        for m in geo.monitors() {
            if m.id.device != hex || m.availability != Availability::Online {
                continue;
            }
            let Some(rect) = m.rect else { continue };
            let Some(index) = self.monitor_index(&peer, &m.id.monitor) else {
                continue;
            };
            if out.iter().any(|s| s.rect == rect) {
                continue;
            }
            out.push(Surface { rect, index });
        }
        out
    }

    fn rebuild_edges(&mut self) {
        self.edges.clear();
        let Some(geo) = self.geometry.as_ref() else {
            return;
        };
        for e in geo.routes() {
            let (Some(src_rect), Some(dst_rect)) = (
                geo.monitors()
                    .iter()
                    .find(|m| &m.id == e.source())
                    .and_then(|m| m.rect),
                geo.monitors()
                    .iter()
                    .find(|m| &m.id == e.destination())
                    .and_then(|m| m.rect),
            ) else {
                continue;
            };
            let Ok(dst_dev) = hexid::decode::<32>(&e.destination().device) else {
                continue;
            };
            self.edges.push(Edge {
                edge: e.clone(),
                src_dev: e.source().device.clone(),
                src_rect,
                dst_dev,
                dst_rect,
            });
        }
    }

    /// Tujuan lintas lewat `e` pada posisi `pos` sepanjang tepi, atau `None`
    /// bila tak dapat dialamatkan (peer offline, monitor tak dikenal, di luar segmen).
    fn edge_target(&self, e: &Edge, pos: i64) -> Option<Target> {
        let p = e.edge.entry_point(pos)?;
        if e.dst_dev == self.self_id {
            let info = self
                .local_monitors
                .iter()
                .find(|m| m.id == e.edge.destination().monitor)?;
            let x = i64::from(info.x) + p.x.clamp(0, i64::from(info.w).max(1) - 1);
            let y = i64::from(info.y) + p.y.clamp(0, i64::from(info.h).max(1) - 1);
            return Some(Target::Local {
                at: (to_i32(x)?, to_i32(y)?),
            });
        }
        if !self.peers.contains_key(&e.dst_dev)
            || self
                .monitor_index(&e.dst_dev, &e.edge.destination().monitor)
                .is_none()
        {
            return None;
        }
        Some(Target::Peer {
            to: e.dst_dev,
            cursor: (e.dst_rect.x + p.x, e.dst_rect.y + p.y),
        })
    }

    // ------------------------------------------------------------- barriers

    fn compute_barriers(&self) -> (Vec<Barrier>, Vec<usize>) {
        let mut list = Vec::new();
        let mut map = Vec::new();
        if self.method != Method::Barriers {
            return (list, map);
        }
        for (i, e) in self.edges.iter().enumerate() {
            if e.src_dev != self.self_hex {
                continue;
            }
            let usable = e.dst_dev == self.self_id
                || (self.peers.contains_key(&e.dst_dev)
                    && self
                        .monitor_index(&e.dst_dev, &e.edge.destination().monitor)
                        .is_some());
            if !usable {
                continue;
            }
            let Some(lm) = self.local_monitor_for_rect(e.src_rect) else {
                continue;
            };
            let seg = e.edge.segment();
            let b = e.edge.boundary();
            let (x1, y1, x2, y2) = match e.edge.side() {
                Side::Left => (b - lm.tx, seg.start - lm.ty, b - lm.tx, seg.end - 1 - lm.ty),
                Side::Right => (
                    b - 1 - lm.tx,
                    seg.start - lm.ty,
                    b - 1 - lm.tx,
                    seg.end - 1 - lm.ty,
                ),
                Side::Top => (seg.start - lm.tx, b - lm.ty, seg.end - 1 - lm.tx, b - lm.ty),
                Side::Bottom => (
                    seg.start - lm.tx,
                    b - 1 - lm.ty,
                    seg.end - 1 - lm.tx,
                    b - 1 - lm.ty,
                ),
            };
            let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (to_i32(x1), to_i32(y1), to_i32(x2), to_i32(y2))
            else {
                continue;
            };
            list.push(Barrier {
                id: list.len() as u32 + 1,
                x1,
                y1,
                x2,
                y2,
            });
            map.push(i);
        }
        (list, map)
    }

    fn apply_barriers(&mut self, force: bool, out: &mut Vec<RouterOut>) {
        if self.method != Method::Barriers {
            return;
        }
        let (list, map) = self.compute_barriers();
        if !force && list == self.barriers_cur {
            self.barrier_edges = map;
            return;
        }
        self.barrier_rev = self.barrier_rev.wrapping_add(1);
        self.barriers_cur = list.clone();
        self.barrier_edges = map;
        out.push(RouterOut::SetBarriers {
            rev: self.barrier_rev,
            barriers: list,
        });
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
        self.peer_monitors = peer_monitors;
        self.rebuild_edges();
        self.apply_barriers(true, out);
        let remote = match &self.state {
            State::Remote(r) => Some((r.peer, r.cursor)),
            _ => None,
        };
        if let Some((peer, cursor)) = remote {
            let surfaces = self.peer_surfaces(peer);
            if surfaces.is_empty() {
                self.go_local(
                    Leave {
                        lease_alive: true,
                        source_alive: true,
                        at: None,
                    },
                    out,
                );
            } else if !surfaces.iter().any(|s| contains(&s.rect, cursor)) {
                let nearest = surfaces
                    .iter()
                    .map(|s| (clamp_into(&s.rect, cursor), s))
                    .min_by_key(|(c, _)| dist2(*c, cursor));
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
                if matches!(&self.state, State::Remote(remote) if at < remote.entered_at) => {}
            Captured::Input { input, .. } => self.on_input(input, now, held, out),
            Captured::Pointer { x, y, .. } => self.on_pointer(x, y, now, held, out),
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
                self.go_local(
                    Leave {
                        lease_alive: true,
                        source_alive: true,
                        at: None,
                    },
                    out,
                );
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
                self.go_local(
                    Leave {
                        lease_alive: true,
                        source_alive: true,
                        at: None,
                    },
                    out,
                );
            }
            Captured::Stopped(_) => {
                // Lepas yang terjadi saat sumber mati tidak pernah terlihat; probe `any_held`
                // tetap menjaga tombol yang benar-benar masih ditahan.
                self.visible_held.clear();
                self.go_local(
                    Leave {
                        lease_alive: true,
                        source_alive: false,
                        at: None,
                    },
                    out,
                );
                self.activation = None;
            }
        }
    }

    fn on_pointer(
        &mut self,
        x: i32,
        y: i32,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        if !matches!(self.state, State::Local | State::Switching(_)) {
            return;
        }
        let prev = self.last_pos.replace((x, y));
        let moved = prev.map_or((0, 0), |p| {
            (i64::from(x) - i64::from(p.0), i64::from(y) - i64::from(p.1))
        });
        let acc = std::mem::take(&mut self.motion_acc);
        let pick = |a: i64, b: i64| if a.abs() >= b.abs() { a } else { b };
        let delta = (pick(moved.0, acc.0), pick(moved.1, acc.1));
        if !matches!(self.state, State::Local) || self.method != Method::Observe {
            return;
        }
        if !self.at_any_edge() {
            self.armed = true;
        }
        self.try_cross_observe(delta, now, held, out);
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
        let g = (i64::from(x) + lm.tx, i64::from(y) + lm.ty);
        self.edges.iter().any(|e| {
            let seg = e.edge.segment();
            e.src_dev == self.self_hex
                && e.src_rect == lm.rect
                && at_boundary(e.edge.side(), e.edge.boundary(), g)
                && (seg.start..seg.end).contains(&along(e.edge.side(), g))
        })
    }

    fn try_cross_observe(
        &mut self,
        delta: Pt,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        if !self.armed || !matches!(self.state, State::Local) || self.method != Method::Observe {
            return;
        }
        let Some((x, y)) = self.last_pos else { return };
        let Some(lm) = self.local_monitor_at(x, y) else {
            return;
        };
        let g = (i64::from(x) + lm.tx, i64::from(y) + lm.ty);
        let mut best: Option<(i64, usize)> = None;
        for (i, e) in self.edges.iter().enumerate() {
            let side = e.edge.side();
            let seg = e.edge.segment();
            if e.src_dev != self.self_hex
                || e.src_rect != lm.rect
                || !at_boundary(side, e.edge.boundary(), g)
                || !(seg.start..seg.end).contains(&along(side, g))
            {
                continue;
            }
            let o = outward(side, delta);
            if o > 0 && best.is_none_or(|(b, _)| o > b) {
                best = Some((o, i));
            }
        }
        let Some((_, i)) = best else { return };
        let e = &self.edges[i];
        let Some(Target::Peer { to, cursor }) = self.edge_target(e, along(e.edge.side(), g)) else {
            return;
        };
        if self.blocked_visible(held) {
            return;
        }
        self.home = Some((x, y));
        self.state = self.launch_focus(to, cursor, now, out);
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
                    self.leave_remote(
                        r,
                        Leave {
                            lease_alive: true,
                            source_alive: true,
                            at: Some(at),
                        },
                        out,
                    );
                }
                Some(Crossing::Peer { to, cursor }) => {
                    self.state = self.begin_a_to_b(r, Action::Focus { to, cursor }, now, held, out);
                }
            },
            State::Broadcast(mut b) => {
                if !b.suppressing {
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
                        self.motion_acc.0 = self.motion_acc.0.saturating_add(d.0);
                        self.motion_acc.1 = self.motion_acc.1.saturating_add(d.1);
                        self.try_cross_observe(d, now, held, out);
                    }
                }
            }
        }
    }

    fn track_visible(&mut self, input: Input) {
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
                if let std::collections::btree_map::Entry::Vacant(v) = r.sent.entry(c) {
                    let sent = if swap { swap_control(c) } else { c };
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
            let (clamped, s) = surfaces
                .iter()
                .map(|s| (clamp_into(&s.rect, new), s))
                .min_by_key(|(c, _)| dist2(*c, new))?;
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
        if how.lease_alive {
            self.release_ups(&r, out);
            out.push(RouterOut::EndLease {
                peer: r.peer,
                req: r.req,
            });
        }
        self.restore_local(how.source_alive, how.at, out);
    }

    /// A -> B: lepas tuts di A, akhiri lease A, tunggu `Ended`/masa lease.
    fn begin_a_to_b(
        &mut self,
        r: Remote,
        action: Action,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> State {
        self.release_ups(&r, out);
        self.stale.extend(r.sent.keys());
        out.push(RouterOut::EndLease {
            peer: r.peer,
            req: r.req,
        });
        match self.peers.get(&r.peer).copied() {
            Some(p) => State::Switching(Switching {
                phase: Phase::Ending {
                    action,
                    old: r.peer,
                    old_req: r.req,
                },
                deadline: add(now, p.lease_lifetime),
            }),
            None => self.advance_after_end(action, now, held, out),
        }
    }

    fn advance_after_end(
        &mut self,
        action: Action,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let timeout = match &action {
            Action::Focus { to, .. } => self.peers.get(to).map(|p| p.grant_timeout),
            Action::Broadcast { members, .. } => members
                .iter()
                .filter_map(|(p, _)| self.peers.get(p))
                .map(|p| p.grant_timeout)
                .max(),
        };
        let Some(timeout) = timeout else {
            return self.fail_switch(out);
        };
        self.step_switching(
            Switching {
                phase: Phase::Free(action),
                deadline: add(now, timeout),
            },
            now,
            held,
            out,
        )
    }

    // -------------------------------------------------------------- switching

    fn launch_focus(
        &mut self,
        to: DeviceId,
        cursor: Pt,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let Some(params) = self.peers.get(&to).copied() else {
            return self.fail_switch(out);
        };
        let req = self.new_req();
        out.push(RouterOut::RequestLease {
            peer: to,
            req,
            purpose: LeasePurpose::Focus,
        });
        State::Switching(Switching {
            phase: Phase::Granting {
                to,
                cursor,
                req,
                granted: false,
            },
            deadline: add(now, params.grant_timeout),
        })
    }

    fn fail_switch(&mut self, out: &mut Vec<RouterOut>) -> State {
        self.restore_local(true, None, out);
        State::Local
    }

    /// Kembali ke keadaan lokal: lepas capture, fokus lokal. Memperbarui
    /// `self.state` ke `Local`.
    fn restore_local(
        &mut self,
        source_alive: bool,
        at: Option<(i32, i32)>,
        out: &mut Vec<RouterOut>,
    ) {
        let at = at.or(self.home);
        let was_suppress = self.capture == CaptureMode::Suppress;
        if source_alive {
            match self.method {
                Method::Barriers => {
                    if let Some(a) = self.activation {
                        out.push(RouterOut::Release {
                            activation: Some(a),
                            at,
                        });
                    } else if was_suppress {
                        out.push(RouterOut::SetCapture(CaptureMode::Observe));
                    }
                }
                Method::Observe => {
                    if was_suppress {
                        out.push(RouterOut::Release {
                            activation: None,
                            at,
                        });
                    }
                }
                Method::None => {
                    if was_suppress {
                        out.push(RouterOut::SetCapture(CaptureMode::Observe));
                    }
                }
            }
        }
        self.capture = CaptureMode::Observe;
        self.activation = None;
        self.set_focus(FocusView::Local, out);
        self.state = State::Local;
        self.home = None;
        self.armed = false;
        self.visible_held.clear();
        self.stale.clear();
        self.motion_acc = (0, 0);
        if let Some(p) = at {
            self.last_pos = Some(p);
        }
    }

    fn enter_remote(
        &mut self,
        to: DeviceId,
        cursor: Pt,
        req: u64,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let surfaces = self.peer_surfaces(to);
        if surfaces.is_empty() {
            out.push(RouterOut::EndLease { peer: to, req });
            return self.fail_switch(out);
        }
        if self.capture == CaptureMode::Observe {
            out.push(RouterOut::SetCapture(CaptureMode::Suppress));
            self.capture = CaptureMode::Suppress;
        }
        self.set_focus(FocusView::Peer(to), out);
        self.visible_held.clear();
        self.motion_acc = (0, 0);
        if self.peers.get(&to).is_none_or(|p| p.pointer_absolute) {
            if let Some(s) = surfaces.iter().find(|s| contains(&s.rect, cursor)) {
                let (x, y) = norm_in(&s.rect, cursor);
                out.push(RouterOut::SendEntry {
                    peer: to,
                    input: Input::MoveTo {
                        monitor: s.index,
                        x,
                        y,
                    },
                });
            }
        }
        State::Remote(Remote {
            peer: to,
            req,
            cursor,
            entered_at: now,
            sent: BTreeMap::new(),
        })
    }

    fn poll(&mut self, now: Instant, held: &dyn HeldProbe, out: &mut Vec<RouterOut>) {
        match self.take() {
            State::Switching(sw) => self.state = self.step_switching(sw, now, held, out),
            State::Broadcast(b) => {
                let b = self.bcast_poll(b, now, held, out);
                self.state = self.bcast_settle(b, out);
            }
            other => self.state = other,
        }
    }

    fn step_switching(
        &mut self,
        sw: Switching,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let Switching { phase, deadline } = sw;
        match phase {
            Phase::Free(action) => {
                // Sudah `Suppress` (A -> B): tuts milik sesi lama sudah dilepas,
                // tidak ada yang perlu ditunggu.
                if self.capture == CaptureMode::Observe && self.blocked_visible(held) {
                    if now >= deadline {
                        let unavailable = match &action {
                            Action::Focus { to, .. } => {
                                UnavailableAction::Focus(FocusTarget::Peer(*to))
                            }
                            Action::Broadcast { .. } => UnavailableAction::Broadcast,
                        };
                        out.push(RouterOut::Unavailable {
                            action: unavailable,
                            reason: UnavailableReason::Held,
                        });
                        return self.fail_switch(out);
                    }
                    return State::Switching(Switching {
                        phase: Phase::Free(action),
                        deadline,
                    });
                }
                match action {
                    Action::Focus { to, cursor } => self.launch_focus(to, cursor, now, out),
                    Action::Broadcast { members, mode } => {
                        self.launch_broadcast(members, mode, now, out)
                    }
                }
            }
            Phase::Ending {
                action,
                old,
                old_req,
            } => {
                if now >= deadline {
                    self.advance_after_end(action, now, held, out)
                } else {
                    State::Switching(Switching {
                        phase: Phase::Ending {
                            action,
                            old,
                            old_req,
                        },
                        deadline,
                    })
                }
            }
            Phase::Granting {
                to,
                cursor,
                req,
                granted,
            } => {
                if granted {
                    if !self.blocked_visible(held) {
                        return self.enter_remote(to, cursor, req, now, out);
                    }
                    if now >= deadline {
                        // Lease sudah ada di tujuan: akhiri, jangan `Suppress`.
                        out.push(RouterOut::EndLease { peer: to, req });
                        return self.fail_switch(out);
                    }
                } else if now >= deadline {
                    // `Granted` yang datang sesudahnya dijawab `EndLease`.
                    return self.fail_switch(out);
                }
                State::Switching(Switching {
                    phase: Phase::Granting {
                        to,
                        cursor,
                        req,
                        granted,
                    },
                    deadline,
                })
            }
        }
    }

    // ------------------------------------------------------------------ lease

    fn on_lease(
        &mut self,
        peer: DeviceId,
        req: u64,
        event: LeaseEvent,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        match self.take() {
            State::Switching(sw) => {
                let Switching { phase, deadline } = sw;
                match phase {
                    Phase::Granting {
                        to,
                        cursor,
                        req: r,
                        granted,
                    } if to == peer && r == req => {
                        self.state = match event {
                            LeaseEvent::Granted => {
                                if !granted
                                    && self.capture == CaptureMode::Observe
                                    && self.blocked_visible(held)
                                {
                                    State::Switching(Switching {
                                        phase: Phase::Granting {
                                            to,
                                            cursor,
                                            req,
                                            granted: true,
                                        },
                                        deadline,
                                    })
                                } else if granted {
                                    State::Switching(Switching {
                                        phase: Phase::Granting {
                                            to,
                                            cursor,
                                            req,
                                            granted,
                                        },
                                        deadline,
                                    })
                                } else {
                                    self.enter_remote(to, cursor, req, now, out)
                                }
                            }
                            LeaseEvent::Denied(_) | LeaseEvent::Ended(_) | LeaseEvent::Expired => {
                                self.fail_switch(out)
                            }
                        };
                    }
                    Phase::Ending {
                        action,
                        old,
                        old_req,
                    } if old == peer && old_req == req => {
                        self.state = match event {
                            LeaseEvent::Granted => {
                                out.push(RouterOut::EndLease { peer, req });
                                State::Switching(Switching {
                                    phase: Phase::Ending {
                                        action,
                                        old,
                                        old_req,
                                    },
                                    deadline,
                                })
                            }
                            _ => self.advance_after_end(action, now, held, out),
                        };
                    }
                    phase => {
                        self.stray(peer, req, event, out);
                        self.state = State::Switching(Switching { phase, deadline });
                    }
                }
            }
            State::Remote(r) if r.peer == peer && r.req == req => match event {
                LeaseEvent::Granted => self.state = State::Remote(r),
                LeaseEvent::Denied(_) | LeaseEvent::Ended(_) | LeaseEvent::Expired => {
                    self.leave_remote(
                        r,
                        Leave {
                            lease_alive: false,
                            source_alive: true,
                            at: None,
                        },
                        out,
                    );
                }
            },
            State::Broadcast(mut b) => {
                let matched = b.members.get(&peer).is_some_and(|m| m.req == req);
                if matched {
                    self.bcast_lease(&mut b, peer, event, held, out);
                } else {
                    self.stray(peer, req, event, out);
                }
                self.state = self.bcast_settle(b, out);
            }
            other => {
                self.stray(peer, req, event, out);
                self.state = other;
            }
        }
    }

    /// Hasil lease untuk `req` yang tidak aktif: `Granted` dijawab `EndLease`
    /// (tanpa `Suppress`), lainnya diabaikan.
    fn stray(&self, peer: DeviceId, req: u64, event: LeaseEvent, out: &mut Vec<RouterOut>) {
        if event == LeaseEvent::Granted {
            out.push(RouterOut::EndLease { peer, req });
        }
    }

    fn on_peer_offline(
        &mut self,
        peer: DeviceId,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        self.peers.remove(&peer);
        let gone = Leave {
            lease_alive: false,
            source_alive: true,
            at: None,
        };
        match self.take() {
            State::Switching(sw) => {
                let Switching { phase, deadline } = sw;
                self.state = match phase {
                    Phase::Granting { to, .. } if to == peer => self.fail_switch(out),
                    Phase::Ending {
                        action: Action::Focus { to, .. },
                        ..
                    } if to == peer => self.fail_switch(out),
                    Phase::Ending {
                        action: Action::Broadcast { mut members, mode },
                        old,
                        old_req,
                    } if members.iter().any(|(p, _)| *p == peer) => {
                        members.retain(|(p, _)| *p != peer);
                        if members.is_empty() {
                            self.fail_switch(out)
                        } else if old == peer {
                            let action = Action::Broadcast { members, mode };
                            self.advance_after_end(action, now, held, out)
                        } else {
                            State::Switching(Switching {
                                phase: Phase::Ending {
                                    action: Action::Broadcast { members, mode },
                                    old,
                                    old_req,
                                },
                                deadline,
                            })
                        }
                    }
                    Phase::Ending { action, old, .. } if old == peer => {
                        self.advance_after_end(action, now, held, out)
                    }
                    Phase::Free(Action::Focus { to, .. }) if to == peer => self.fail_switch(out),
                    Phase::Free(Action::Broadcast { mut members, mode }) => {
                        members.retain(|(p, _)| *p != peer);
                        if members.is_empty() {
                            self.fail_switch(out)
                        } else {
                            State::Switching(Switching {
                                phase: Phase::Free(Action::Broadcast { members, mode }),
                                deadline,
                            })
                        }
                    }
                    phase => State::Switching(Switching { phase, deadline }),
                };
            }
            State::Remote(r) if r.peer == peer => self.leave_remote(r, gone, out),
            State::Broadcast(mut b) => {
                self.bcast_remove(&mut b, peer, false, out);
                self.state = self.bcast_settle(b, out);
            }
            other => self.state = other,
        }
        self.apply_barriers(false, out);
    }

    // ------------------------------------------------------------------ leave

    /// Keluar dari `Switching`/`Remote`/`Broadcast` ke `Local`; tidak berbuat
    /// apa pun bila sudah `Local`.
    fn go_local(&mut self, how: Leave, out: &mut Vec<RouterOut>) {
        match self.take() {
            State::Local => {}
            State::Switching(sw) => {
                if let Phase::Granting {
                    to,
                    req,
                    granted: true,
                    ..
                } = sw.phase
                {
                    if how.lease_alive {
                        out.push(RouterOut::EndLease { peer: to, req });
                    }
                }
                self.restore_local(how.source_alive, how.at, out);
            }
            State::Remote(r) => self.leave_remote(r, how, out),
            State::Broadcast(b) => self.leave_bcast(b, how, out),
        }
    }

    // ------------------------------------------------------------------ focus

    fn on_focus(
        &mut self,
        target: FocusTarget,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        let to = match target {
            FocusTarget::Local => {
                self.go_local(
                    Leave {
                        lease_alive: true,
                        source_alive: true,
                        at: None,
                    },
                    out,
                );
                return;
            }
            FocusTarget::Peer(p) if p == self.self_id => {
                self.go_local(
                    Leave {
                        lease_alive: true,
                        source_alive: true,
                        at: None,
                    },
                    out,
                );
                return;
            }
            FocusTarget::Peer(p) => p,
        };
        let unavailable = |reason| RouterOut::Unavailable {
            action: UnavailableAction::Focus(target),
            reason,
        };
        match self.state {
            State::Remote(ref r) if r.peer == to => return,
            State::Local | State::Remote(_) => {}
            State::Switching(_) | State::Broadcast(_) => {
                out.push(unavailable(UnavailableReason::Busy));
                return;
            }
        }
        if self.method == Method::None {
            out.push(unavailable(UnavailableReason::NoSource));
            return;
        }
        if self.method == Method::Barriers && self.activation.is_none() {
            out.push(unavailable(UnavailableReason::NoActivation));
            return;
        }
        let Some(params) = self.peers.get(&to).copied() else {
            out.push(unavailable(UnavailableReason::PeerOffline));
            return;
        };
        let surfaces = self.peer_surfaces(to);
        let primary = self
            .peer_monitors
            .get(&to)
            .and_then(|list| list.iter().position(|m| m.primary))
            .and_then(|i| u16::try_from(i).ok());
        let Some(surface) = primary
            .and_then(|i| surfaces.iter().find(|s| s.index == i))
            .or_else(|| surfaces.first())
        else {
            out.push(unavailable(UnavailableReason::NoGeometry));
            return;
        };
        let cursor = (
            surface.rect.x + surface.rect.width / 2,
            surface.rect.y + surface.rect.height / 2,
        );
        match self.take() {
            State::Remote(r) => {
                self.state = self.begin_a_to_b(r, Action::Focus { to, cursor }, now, held, out);
            }
            _ => {
                if self.home.is_none() {
                    self.home = self.last_pos;
                }
                self.state = State::Switching(Switching {
                    phase: Phase::Free(Action::Focus { to, cursor }),
                    deadline: add(now, params.grant_timeout),
                });
            }
        }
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
        let raw = match e.edge.side() {
            Side::Left | Side::Right => i64::from(y) + lm.ty,
            Side::Top | Side::Bottom => i64::from(x) + lm.tx,
        };
        let pos = raw.clamp(seg.start, seg.end - 1);
        let Some(Target::Peer { to, cursor }) = self.edge_target(e, pos) else {
            reject(out);
            return;
        };
        let Some(params) = self.peers.get(&to).copied() else {
            reject(out);
            return;
        };
        self.activation = Some(activation);
        self.home = Some((x, y));
        self.last_pos = Some((x, y));
        if self.blocked_visible(held) {
            self.state = State::Switching(Switching {
                phase: Phase::Free(Action::Focus { to, cursor }),
                deadline: add(now, params.grant_timeout),
            });
        } else {
            self.state = self.launch_focus(to, cursor, now, out);
        }
    }

    // ------------------------------------------------------------- broadcast

    fn local_start(&self) -> Option<(MonRect, Pt)> {
        let pos = self.home.or(self.last_pos);
        let info = pos
            .and_then(|(x, y)| {
                self.local_monitors.iter().find(|m| {
                    x >= m.x
                        && i64::from(x) < i64::from(m.x) + i64::from(m.w)
                        && y >= m.y
                        && i64::from(y) < i64::from(m.y) + i64::from(m.h)
                })
            })
            .or_else(|| self.local_monitors.iter().find(|m| m.primary))
            .or_else(|| self.local_monitors.first())?;
        let mon = (
            i64::from(info.x),
            i64::from(info.y),
            i64::from(info.w),
            i64::from(info.h),
        );
        let inside = pos.filter(|&(x, y)| {
            i64::from(x) >= mon.0
                && i64::from(x) < mon.0 + mon.2
                && i64::from(y) >= mon.1
                && i64::from(y) < mon.1 + mon.3
        });
        let cursor = inside.map_or((mon.0 + mon.2 / 2, mon.1 + mon.3 / 2), |(x, y)| {
            (i64::from(x), i64::from(y))
        });
        Some((mon, cursor))
    }

    fn on_broadcast_start(
        &mut self,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        let unavailable = |reason| RouterOut::Unavailable {
            action: UnavailableAction::Broadcast,
            reason,
        };
        let mut seen = BTreeSet::new();
        let members: Vec<(DeviceId, u16)> = members
            .into_iter()
            .filter(|(p, _)| *p != self.self_id && self.peers.contains_key(p) && seen.insert(*p))
            .collect();
        match self.take() {
            State::Broadcast(b) => {
                let b = self.bcast_reselect(b, members, mode, now, out);
                self.state = self.bcast_settle(b, out);
            }
            // `Remote`: sama dengan `Local`, tetapi lewat A -> B (lepas tuts di A,
            // `EndLease` A, tunggu `Ended`/masa lease, baru Broadcast). Pada
            // Barriers aktivasi lease A masih hidup, jadi lolos NoActivation.
            st @ (State::Local | State::Remote(_)) => {
                let invalid = if members.is_empty() {
                    Some(UnavailableReason::NoMembers)
                } else if self.method == Method::None {
                    Some(UnavailableReason::NoSource)
                } else if self.method == Method::Barriers && self.activation.is_none() {
                    Some(UnavailableReason::NoActivation)
                } else if self.local_start().is_none() {
                    Some(UnavailableReason::NoGeometry)
                } else {
                    None
                };
                if let Some(reason) = invalid {
                    self.state = st;
                    out.push(unavailable(reason));
                } else {
                    let timeout = members
                        .iter()
                        .filter_map(|(p, _)| self.peers.get(p))
                        .map(|p| p.grant_timeout)
                        .max()
                        .unwrap_or_default();
                    match st {
                        State::Remote(r) => {
                            let action = Action::Broadcast { members, mode };
                            self.state = self.begin_a_to_b(r, action, now, held, out);
                        }
                        _ => {
                            if self.home.is_none() {
                                self.home = self.last_pos;
                            }
                            self.state = State::Switching(Switching {
                                phase: Phase::Free(Action::Broadcast { members, mode }),
                                deadline: add(now, timeout),
                            });
                        }
                    }
                }
            }
            other => {
                self.state = other;
                out.push(unavailable(UnavailableReason::Busy));
            }
        }
    }

    fn launch_broadcast(
        &mut self,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> State {
        let (Some(group), Some((mon, cursor))) = (
            Broadcast::new(mode, NonZeroUsize::new(BROADCAST_QUEUE).expect("non-zero")),
            self.local_start(),
        ) else {
            return self.fail_switch(out);
        };
        let mut b = Bcast {
            group,
            members: BTreeMap::new(),
            suppressing: false,
            held: BTreeSet::new(),
            mon,
            cursor,
        };
        for (peer, monitor) in members {
            self.bcast_request(&mut b, peer, monitor, now, out);
        }
        if b.members.is_empty() {
            return self.fail_switch(out);
        }
        State::Broadcast(b)
    }

    fn bcast_request(
        &mut self,
        b: &mut Bcast,
        peer: DeviceId,
        monitor: u16,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) {
        let Some(params) = self.peers.get(&peer).copied() else {
            return;
        };
        let req = self.new_req();
        out.push(RouterOut::RequestLease {
            peer,
            req,
            purpose: LeasePurpose::Broadcast { monitor },
        });
        b.members.insert(
            peer,
            BMember {
                req,
                monitor,
                deadline: add(now, params.grant_timeout),
                state: MemberState::Requested,
            },
        );
    }

    fn bcast_reselect(
        &mut self,
        mut b: Bcast,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
        now: Instant,
        out: &mut Vec<RouterOut>,
    ) -> Bcast {
        // Lepas dulu kontrol tertahan yang tidak lagi diteruskan mode baru:
        // sesudah `set_mode`, `Up`-nya akan disaring.
        let dropped: Vec<Control> = b
            .held
            .iter()
            .copied()
            .filter(|c| !mode.includes(Input::Up(*c)))
            .collect();
        for c in dropped {
            b.held.remove(&c);
            for peer in b.group.dispatch(Input::Up(c)) {
                if let Some(m) = b.members.remove(&peer) {
                    out.push(RouterOut::EndLease { peer, req: m.req });
                }
            }
        }
        b.group.set_mode(mode);
        let wanted: BTreeMap<DeviceId, u16> = members.into_iter().collect();
        let drop: Vec<DeviceId> = b
            .members
            .iter()
            .filter(|(p, m)| wanted.get(*p) != Some(&m.monitor))
            .map(|(p, _)| *p)
            .collect();
        for p in drop {
            self.bcast_remove(&mut b, p, true, out);
        }
        for (peer, monitor) in wanted {
            if !b.members.contains_key(&peer) {
                self.bcast_request(&mut b, peer, monitor, now, out);
            }
        }
        b
    }

    /// Keluarkan anggota. `end_lease`: akhiri lease yang masih hidup
    /// (`Joined`/`Granted`); anggota yang baru `Requested` cukup dilupakan
    /// (`Granted` terlambat dijawab `EndLease`).
    fn bcast_remove(
        &mut self,
        b: &mut Bcast,
        peer: DeviceId,
        end_lease: bool,
        out: &mut Vec<RouterOut>,
    ) {
        let Some(m) = b.members.remove(&peer) else {
            return;
        };
        match m.state {
            MemberState::Requested => {}
            MemberState::Granted => {
                if end_lease {
                    out.push(RouterOut::EndLease { peer, req: m.req });
                }
            }
            MemberState::Joined(session) => {
                b.group.detach(peer, session);
                if end_lease {
                    out.push(RouterOut::EndLease { peer, req: m.req });
                }
            }
        }
        if !matches!(m.state, MemberState::Requested) && b.suppressing {
            let members = joined(b);
            self.set_focus(FocusView::Broadcast { members }, out);
        }
    }

    fn bcast_lease(
        &mut self,
        b: &mut Bcast,
        peer: DeviceId,
        event: LeaseEvent,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) {
        match event {
            LeaseEvent::Granted => {
                if let Some(m) = b.members.get_mut(&peer) {
                    if matches!(m.state, MemberState::Requested) {
                        m.state = MemberState::Granted;
                    }
                }
                self.bcast_activate(b, held, out);
            }
            LeaseEvent::Denied(_) | LeaseEvent::Ended(_) | LeaseEvent::Expired => {
                self.bcast_remove(b, peer, false, out);
            }
        }
    }

    /// Anggota yang sudah `Granted` masuk lewat `Broadcast::select`; `Suppress`
    /// setelah `Granted` pertama dan bila tidak ada yang tertahan.
    fn bcast_activate(&mut self, b: &mut Bcast, held: &dyn HeldProbe, out: &mut Vec<RouterOut>) {
        let waiting: Vec<DeviceId> = b
            .members
            .iter()
            .filter(|(_, m)| matches!(m.state, MemberState::Granted))
            .map(|(p, _)| *p)
            .collect();
        if waiting.is_empty() {
            return;
        }
        // Anggota tanpa izin Broadcast atau tanpa parameter tidak pernah masuk:
        // akhiri lease-nya tanpa mengubah capture.
        let (waiting, unfit): (Vec<DeviceId>, Vec<DeviceId>) = waiting
            .into_iter()
            .partition(|p| self.peers.get(p).is_some_and(|q| q.broadcast_approved));
        for peer in unfit {
            if let Some(m) = b.members.remove(&peer) {
                out.push(RouterOut::EndLease { peer, req: m.req });
            }
        }
        if waiting.is_empty() {
            return;
        }
        if !b.suppressing {
            if self.blocked_visible(held) {
                return;
            }
            out.push(RouterOut::SetCapture(CaptureMode::Suppress));
            self.capture = CaptureMode::Suppress;
            self.visible_held.clear();
            b.suppressing = true;
        }
        for peer in waiting {
            let Some(params) = self.peers.get(&peer).copied() else {
                if let Some(m) = b.members.remove(&peer) {
                    out.push(RouterOut::EndLease { peer, req: m.req });
                }
                continue;
            };
            let session = Session {
                connection: params.connection,
                lease: self.new_grant(),
            };
            let req = b.members.get(&peer).map_or(0, |m| m.req);
            match b.group.select(peer, session, params.broadcast_approved) {
                Some(queue) => {
                    if let Some(m) = b.members.get_mut(&peer) {
                        m.state = MemberState::Joined(session);
                    }
                    out.push(RouterOut::BroadcastJoined {
                        peer,
                        req,
                        session,
                        queue,
                    });
                }
                None => {
                    b.members.remove(&peer);
                    out.push(RouterOut::EndLease { peer, req });
                }
            }
        }
        let members = joined(b);
        if !members.is_empty() {
            self.set_focus(FocusView::Broadcast { members }, out);
        }
    }

    fn bcast_poll(
        &mut self,
        mut b: Bcast,
        now: Instant,
        held: &dyn HeldProbe,
        out: &mut Vec<RouterOut>,
    ) -> Bcast {
        let expired: Vec<DeviceId> = b
            .members
            .iter()
            .filter(|(_, m)| !matches!(m.state, MemberState::Joined(_)) && now >= m.deadline)
            .map(|(p, _)| *p)
            .collect();
        self.bcast_activate(&mut b, held, out);
        for p in expired {
            // Yang sudah masuk lewat `bcast_activate` tidak kedaluwarsa lagi.
            if b.members
                .get(&p)
                .is_some_and(|m| !matches!(m.state, MemberState::Joined(_)))
            {
                self.bcast_remove(&mut b, p, true, out);
            }
        }
        b
    }

    fn bcast_dispatch(&mut self, b: &mut Bcast, input: Input, out: &mut Vec<RouterOut>) {
        let any_joined = !joined(b).is_empty();
        let input = match input {
            Input::Motion { dx, dy } => {
                let (x, y, w, h) = b.mon;
                b.cursor = (
                    (b.cursor.0 + i64::from(dx)).clamp(x, x + (w - 1).max(0)),
                    (b.cursor.1 + i64::from(dy)).clamp(y, y + (h - 1).max(0)),
                );
                let conv = |c: i64, origin: i64, span: i64| {
                    normalize(
                        to_i32(c - origin).unwrap_or(0),
                        span.clamp(0, i64::from(u32::MAX)) as u32,
                    )
                };
                Input::MoveTo {
                    monitor: ALL_MONITORS,
                    x: conv(b.cursor.0, x, w),
                    y: conv(b.cursor.1, y, h),
                }
            }
            Input::MoveTo { .. } => return,
            other => other,
        };
        if !any_joined {
            return;
        }
        match input {
            Input::Up(c) => {
                if !b.held.remove(&c) {
                    return;
                }
            }
            Input::Down(c) if b.group.mode().includes(input) => {
                b.held.insert(c);
            }
            _ => {}
        }
        let detached = match input {
            Input::Down(c) | Input::Up(c) => {
                let swapped = swap_control(c);
                let map = &self.peers;
                b.group.dispatch_mapped(|peer| {
                    let chosen = if swapped != c && map.get(peer).is_some_and(|p| p.swap_ctrl_cmd)
                    {
                        swapped
                    } else {
                        c
                    };
                    match input {
                        Input::Down(_) => Input::Down(chosen),
                        _ => Input::Up(chosen),
                    }
                })
            }
            other => b.group.dispatch(other),
        };
        let mut evicted = false;
        for peer in detached {
            if let Some(m) = b.members.remove(&peer) {
                evicted = true;
                out.push(RouterOut::EndLease { peer, req: m.req });
            }
        }
        let members = joined(b);
        if b.suppressing && (!members.is_empty() || evicted) {
            self.set_focus(FocusView::Broadcast { members }, out);
        }
    }

    /// Setelah perubahan anggota: kembali lokal bila tak ada anggota tersisa
    /// (yang masuk maupun yang masih menunggu `Granted`).
    fn bcast_settle(&mut self, b: Bcast, out: &mut Vec<RouterOut>) -> State {
        if b.members.is_empty() {
            self.leave_bcast(
                b,
                Leave {
                    lease_alive: true,
                    source_alive: true,
                    at: None,
                },
                out,
            );
            return State::Local;
        }
        State::Broadcast(b)
    }

    fn leave_bcast(&mut self, mut b: Bcast, how: Leave, out: &mut Vec<RouterOut>) {
        if how.lease_alive {
            let map = &self.peers;
            for c in std::mem::take(&mut b.held) {
                let swapped = swap_control(c);
                b.group.dispatch_mapped(|peer| {
                    let chosen = if swapped != c && map.get(peer).is_some_and(|p| p.swap_ctrl_cmd)
                    {
                        swapped
                    } else {
                        c
                    };
                    Input::Up(chosen)
                });
            }
            b.group.finish();
            for (peer, m) in &b.members {
                if matches!(m.state, MemberState::Joined(_) | MemberState::Granted) {
                    out.push(RouterOut::EndLease {
                        peer: *peer,
                        req: m.req,
                    });
                }
            }
        } else {
            b.group.stop();
        }
        self.restore_local(how.source_alive, how.at, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Availability, Monitor};
    use crate::testkit::source::ScriptedSource;
    use std::sync::mpsc::sync_channel;
    use std::sync::mpsc::TryRecvError;

    // ------------------------------------------------------------ fixtures

    const A: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];
    const C: DeviceId = [3; 32];
    const GRANT: Duration = Duration::from_millis(500);
    const LIFETIME: Duration = Duration::from_millis(750);

    fn params(connection: u64) -> PeerParams {
        PeerParams {
            connection,
            pointer_absolute: true,
            grant_timeout: GRANT,
            lease_lifetime: LIFETIME,
            swap_ctrl_cmd: false,
            broadcast_approved: true,
        }
    }

    fn mon(dev: DeviceId, id: &str, x: i64, y: i64, w: i64, h: i64) -> Monitor {
        Monitor {
            id: MonitorId {
                device: hexid::encode(&dev),
                monitor: id.to_string(),
            },
            rect: Some(Rect {
                x,
                y,
                width: w,
                height: h,
            }),
            availability: Availability::Online,
        }
    }

    fn info(id: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.to_string(),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary,
        }
    }

    /// A (OS x=100,y=50, tata letak 0..1920) | B (1920..3840) | C (3840..5120, tinggi 720).
    fn three_in_a_row() -> RouterIn {
        let geometry = Geometry::new(vec![
            mon(A, "a0", 0, 0, 1920, 1080),
            mon(B, "b0", 1920, 0, 1920, 1080),
            mon(C, "c0", 3840, 0, 1280, 720),
        ])
        .unwrap();
        let mut peers = BTreeMap::new();
        peers.insert(B, vec![info("b0", 0, 0, 1920, 1080, true)]);
        peers.insert(C, vec![info("c0", 0, 0, 1280, 720, true)]);
        RouterIn::LayoutApplied {
            geometry,
            local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
            peer_monitors: peers,
        }
    }

    struct Rig {
        r: Router,
        now: Instant,
        held: ManualHeld,
    }

    impl Rig {
        fn with(caps: SourceCaps, layout: RouterIn) -> Rig {
            let mut rig = Rig {
                r: Router::new(A, caps),
                now: Instant::now(),
                held: ManualHeld::new(),
            };
            rig.send(RouterIn::PeerOnline {
                peer: B,
                params: params(1),
            });
            rig.send(RouterIn::PeerOnline {
                peer: C,
                params: params(2),
            });
            rig.send(layout);
            rig
        }

        fn observe() -> Rig {
            Rig::with(
                SourceCaps {
                    pointer_observe: true,
                    barriers: false,
                },
                three_in_a_row(),
            )
        }

        fn barriers() -> Rig {
            Rig::with(
                SourceCaps {
                    pointer_observe: false,
                    barriers: true,
                },
                three_in_a_row(),
            )
        }

        fn send(&mut self, input: RouterIn) -> Vec<RouterOut> {
            self.r.handle(input, self.now, &self.held)
        }

        fn advance(&mut self, ms: u64) -> Vec<RouterOut> {
            self.now += Duration::from_millis(ms);
            self.r.tick(self.now, &self.held)
        }

        fn pointer(&mut self, x: i32, y: i32) -> Vec<RouterOut> {
            self.send(RouterIn::Captured(Captured::Pointer { x, y, at: self.now }))
        }

        fn input(&mut self, input: Input) -> Vec<RouterOut> {
            self.send(RouterIn::Captured(Captured::Input {
                input,
                at: self.now,
            }))
        }

        fn lease(&mut self, peer: DeviceId, req: u64, event: LeaseEvent) -> Vec<RouterOut> {
            self.send(RouterIn::Lease { peer, req, event })
        }

        /// Dorong kursor dari tepi kanan A (OS x = 100 + 1919) pada baris tata letak `row`.
        fn push_right(&mut self, row: i32) -> Vec<RouterOut> {
            self.pointer(100 + 1918, 50 + row);
            let mut out = self.pointer(100 + 1919, 50 + row);
            out.extend(self.input(Input::Motion { dx: 5, dy: 0 }));
            out
        }

        /// Dari Local ke Remote(B) di baris `row`; mengembalikan `req`.
        fn enter_b(&mut self, row: i32) -> u64 {
            let out = self.push_right(row);
            let req = requests(&out).first().copied().expect("RequestLease").1;
            self.lease(B, req, LeaseEvent::Granted);
            req
        }
    }

    type Requested = (DeviceId, u64, LeasePurpose);

    fn requests(out: &[RouterOut]) -> Vec<Requested> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::RequestLease { peer, req, purpose } => Some((*peer, *req, *purpose)),
                _ => None,
            })
            .collect()
    }

    fn sends(out: &[RouterOut]) -> Vec<(DeviceId, Input)> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::Send { peer, input } | RouterOut::SendEntry { peer, input } => {
                    Some((*peer, *input))
                }
                _ => None,
            })
            .collect()
    }

    fn ends(out: &[RouterOut]) -> Vec<(DeviceId, u64)> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::EndLease { peer, req } => Some((*peer, *req)),
                _ => None,
            })
            .collect()
    }

    fn captures(out: &[RouterOut]) -> Vec<CaptureMode> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::SetCapture(m) => Some(*m),
                _ => None,
            })
            .collect()
    }

    type ReleaseRec = (Option<u64>, Option<(i32, i32)>);

    fn releases(out: &[RouterOut]) -> Vec<ReleaseRec> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::Release { activation, at } => Some((*activation, *at)),
                _ => None,
            })
            .collect()
    }

    fn focus_changes(out: &[RouterOut]) -> Vec<FocusView> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::FocusChanged(v) => Some(v.clone()),
                _ => None,
            })
            .collect()
    }

    fn unavailable(out: &[RouterOut]) -> Vec<UnavailableReason> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::Unavailable { reason, .. } => Some(*reason),
                _ => None,
            })
            .collect()
    }

    fn joined_peers(out: &[RouterOut]) -> Vec<DeviceId> {
        out.iter()
            .filter_map(|o| match o {
                RouterOut::BroadcastJoined { peer, .. } => Some(*peer),
                _ => None,
            })
            .collect()
    }

    const KEY_A: Control = Control::Key(4);
    const LCTRL: Control = Control::Key(0xE0);

    // ------------------------------------------------------------ cara (a)

    #[test]
    fn local_to_switching_to_remote() {
        let mut rig = Rig::observe();
        let out = rig.push_right(500);
        let req = requests(&out);
        assert_eq!(req.len(), 1);
        assert_eq!(req[0].0, B);
        assert_ne!(req[0].1, 0);
        assert_eq!(req[0].2, LeasePurpose::Focus);
        // Selama Switching capture tetap Observe, belum ada Send.
        assert!(captures(&out).is_empty());
        assert!(sends(&out).is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        assert_eq!(rig.r.focus(), FocusView::Local);
        assert_eq!(rig.r.next_deadline(), Some(rig.now + GRANT));

        let out = rig.lease(B, req[0].1, LeaseEvent::Granted);
        assert_eq!(captures(&out), [CaptureMode::Suppress]);
        assert_eq!(focus_changes(&out), [FocusView::Peer(B)]);
        assert!(matches!(out.last(), Some(RouterOut::SendEntry { .. })));
        // Titik masuk: x=0 di B, baris 500 dinormalisasi.
        assert_eq!(
            sends(&out),
            [(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: 0,
                    y: normalize(500, 1080)
                }
            )]
        );
        assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
        assert_eq!(rig.r.focus(), FocusView::Peer(B));
        assert_eq!(rig.r.next_deadline(), None);
    }

    #[test]
    fn delayed_local_motion_does_not_move_the_new_remote_cursor() {
        let mut rig = Rig::observe();
        let req = requests(&rig.push_right(500))[0].1;
        let observed_at = rig.now;
        rig.advance(10);
        rig.lease(B, req, LeaseEvent::Granted);

        assert!(sends(&rig.send(RouterIn::Captured(Captured::Input {
            input: Input::Motion { dx: 900, dy: 0 },
            at: observed_at,
        })))
        .is_empty());
        assert_eq!(
            sends(&rig.input(Input::Motion { dx: 1, dy: 0 })),
            [(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: normalize(1, 1920),
                    y: normalize(500, 1080),
                },
            )],
        );
    }

    #[test]
    fn switching_deadline_returns_local_and_late_granted_ends_without_suppress() {
        let mut rig = Rig::observe();
        let out = rig.push_right(500);
        let req = requests(&out)[0].1;
        assert!(rig.advance(499).is_empty());
        assert!(rig.advance(1).is_empty());
        assert_eq!(rig.r.next_deadline(), None);
        assert_eq!(rig.r.focus(), FocusView::Local);
        let out = rig.lease(B, req, LeaseEvent::Granted);
        assert_eq!(ends(&out), [(B, req)]);
        assert!(captures(&out).is_empty());
        assert!(sends(&out).is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
    }

    #[test]
    fn denied_returns_local_and_edge_needs_rearming() {
        let mut rig = Rig::observe();
        let req = requests(&rig.push_right(500))[0].1;
        let out = rig.lease(B, req, LeaseEvent::Denied(DenyReason::Busy));
        assert!(out.is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        // Masih menekan tepi: tidak meminta ulang.
        assert!(requests(&rig.input(Input::Motion { dx: 5, dy: 0 })).is_empty());
        // Menjauh lalu menekan lagi: meminta lagi dengan req baru.
        rig.pointer(100 + 1000, 50 + 500);
        let again = requests(&rig.push_right(500));
        assert_eq!(again.len(), 1);
        assert!(again[0].1 > req);
    }

    #[test]
    fn any_held_blocks_request_and_defers_granted() {
        let mut rig = Rig::observe();
        rig.held.set_held(true);
        let out = rig.push_right(500);
        assert!(requests(&out).is_empty());
        assert!(rig.held.calls() > 0);
        // Probe galat = tertahan.
        rig.held.set_held(false);
        rig.held.set_error(true);
        assert!(requests(&rig.input(Input::Motion { dx: 5, dy: 0 })).is_empty());
        rig.held.set_error(false);
        let req = requests(&rig.input(Input::Motion { dx: 5, dy: 0 }))[0].1;

        // Granted saat ada yang tertahan: ditunda, tanpa Suppress.
        rig.held.set_held(true);
        let out = rig.lease(B, req, LeaseEvent::Granted);
        assert!(captures(&out).is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        assert!(rig.advance(100).is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        // Selang polling terlihat di next_deadline.
        assert!(rig.r.next_deadline().unwrap() <= rig.now + HELD_POLL);
        // Bebas: masuk Remote.
        rig.held.set_held(false);
        let out = rig.advance(30);
        assert_eq!(captures(&out), [CaptureMode::Suppress]);
        assert_eq!(rig.r.focus(), FocusView::Peer(B));
    }

    #[test]
    fn deferred_granted_that_times_out_ends_the_lease() {
        let mut rig = Rig::observe();
        let req = requests(&rig.push_right(500))[0].1;
        rig.held.set_held(true);
        assert!(rig.lease(B, req, LeaseEvent::Granted).is_empty());
        let out = rig.advance(500);
        assert_eq!(ends(&out), [(B, req)]);
        assert!(captures(&out).is_empty());
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        assert_eq!(rig.r.focus(), FocusView::Local);
    }

    #[test]
    fn visible_modifier_blocks_crossing_and_ordinary_key_up_is_not_sent() {
        let mut rig = Rig::observe();
        rig.input(Input::Down(LCTRL));
        assert!(requests(&rig.push_right(500)).is_empty());
        rig.input(Input::Up(LCTRL));
        // Tuts biasa yang ditahan fisik tidak terlihat; any_held yang menahan.
        rig.held.set_held(true);
        assert!(requests(&rig.input(Input::Motion { dx: 5, dy: 0 })).is_empty());
        rig.held.set_held(false);
        let req = requests(&rig.input(Input::Motion { dx: 5, dy: 0 }))[0].1;
        rig.lease(B, req, LeaseEvent::Granted);
        // Up tuts yang Down-nya tidak pernah terkirim: tidak dikirim.
        assert!(sends(&rig.input(Input::Up(KEY_A))).is_empty());
        // Down/Up setelah masuk dikirim; Down ganda tidak diulang.
        assert_eq!(
            sends(&rig.input(Input::Down(KEY_A))),
            [(B, Input::Down(KEY_A))]
        );
        assert!(sends(&rig.input(Input::Down(KEY_A))).is_empty());
        assert_eq!(sends(&rig.input(Input::Up(KEY_A))), [(B, Input::Up(KEY_A))]);
    }

    #[test]
    fn crossing_outside_the_segment_does_not_cross() {
        // B hanya setinggi 540: tepi bersama A-B hanya baris 0..540.
        let geometry = Geometry::new(vec![
            mon(A, "a0", 0, 0, 1920, 1080),
            mon(B, "b0", 1920, 0, 1920, 540),
        ])
        .unwrap();
        let mut peers = BTreeMap::new();
        peers.insert(B, vec![info("b0", 0, 0, 1920, 540, true)]);
        let layout = RouterIn::LayoutApplied {
            geometry,
            local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
            peer_monitors: peers,
        };
        let mut rig = Rig::with(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            layout,
        );
        assert!(requests(&rig.push_right(800)).is_empty());
        rig.pointer(100 + 1000, 50 + 300);
        let out = rig.push_right(100);
        assert_eq!(requests(&out).len(), 1);
    }

    #[test]
    fn return_local_releases_at_the_right_os_position() {
        let mut rig = Rig::observe();
        let req = rig.enter_b(500);
        rig.input(Input::Down(KEY_A));
        // B-kiri = batas ke A: gerak ke kiri dari x=0 melintas balik.
        let out = rig.input(Input::Motion { dx: -3, dy: 0 });
        // Tuts terkirim dilepas dulu, lalu EndLease dan Release.
        assert_eq!(sends(&out), [(B, Input::Up(KEY_A))]);
        assert_eq!(ends(&out), [(B, req)]);
        assert!(captures(&out).is_empty());
        // Titik masuk di A: x paling kanan (1919) + offset OS 100, y = 500 + 50.
        assert_eq!(releases(&out), [(None, Some((100 + 1919, 50 + 500)))]);
        assert_eq!(focus_changes(&out), [FocusView::Local]);
        let kinds: Vec<&str> = out
            .iter()
            .map(|o| match o {
                RouterOut::Send { .. } => "send",
                RouterOut::EndLease { .. } => "end",
                RouterOut::SetCapture(_) => "cap",
                RouterOut::Release { .. } => "rel",
                RouterOut::FocusChanged(_) => "focus",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["send", "end", "rel", "focus"]);
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        // Tepi menekan lagi segera: butuh menjauh dulu (histeresis).
        assert!(requests(&rig.input(Input::Motion { dx: 5, dy: 0 })).is_empty());
    }

    #[test]
    fn manual_focus_returns_through_a_partial_edge_at_the_crossing_position() {
        let a = mon(A, "a0", 0, 597, 1280, 800);
        let b = mon(B, "b0", -2048, 447, 2048, 1152);
        let mut rig = Rig::with(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            RouterIn::LayoutApplied {
                geometry: Geometry::new(vec![a, b]).unwrap(),
                local_monitors: vec![info("a0", 0, 0, 1280, 800, true)],
                peer_monitors: BTreeMap::from([(B, vec![info("b0", 0, 0, 2048, 1152, true)])]),
            },
        );
        let req = requests(&rig.send(RouterIn::Focus(FocusTarget::Peer(B))))[0].1;
        rig.lease(B, req, LeaseEvent::Granted);
        rig.input(Input::Motion { dx: 974, dy: -453 }); // (-50, 570)

        // Ujung gerak ada di y=610, tetapi lintasan keluar pada y=590, di luar rute.
        let out = rig.input(Input::Motion { dx: 100, dy: 40 });
        assert!(ends(&out).is_empty());
        assert_eq!(rig.r.focus(), FocusView::Peer(B));
        rig.input(Input::Motion { dx: -49, dy: 10 }); // (-50, 620)

        // Lintasan menyentuh tepi bersama pada y=600, walau ujung gerak ada di y=580.
        let out = rig.input(Input::Motion { dx: 100, dy: -40 });
        assert_eq!(ends(&out), [(B, req)]);
        assert_eq!(releases(&out), [(None, Some((0, 3)))]);
        assert_eq!(focus_changes(&out), [FocusView::Local]);
    }

    #[test]
    fn a_to_b_via_third_waits_for_ended_or_lease_lifetime() {
        let mut rig = Rig::observe();
        let req_b = rig.enter_b(300);
        rig.input(Input::Down(LCTRL));
        // Geser ke kanan sampai tepi B-C (tinggi C 720; baris 300 di dalam segmen).
        let out = rig.input(Input::Motion { dx: 1919, dy: 0 });
        assert_eq!(sends(&out).len(), 1); // MoveTo ke ujung kanan
        assert!(ends(&out).is_empty());
        let out = rig.input(Input::Motion { dx: 5, dy: 0 });
        assert_eq!(
            sends(&out),
            [(B, Input::Up(LCTRL))],
            "Up untuk tuts milik sesi A"
        );
        assert_eq!(ends(&out), [(B, req_b)]);
        assert!(requests(&out).is_empty(), "tunggu Ended dari A");
        // Capture tetap Suppress dan input dibuang selama menunggu.
        assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
        assert!(sends(&rig.input(Input::Down(KEY_A))).is_empty());
        assert!(sends(&rig.input(Input::Motion { dx: 3, dy: 3 })).is_empty());
        assert_eq!(rig.r.next_deadline(), Some(rig.now + LIFETIME));

        let out = rig.lease(B, req_b, LeaseEvent::Ended(EndReason::Released));
        let rc = requests(&out);
        assert_eq!(rc.len(), 1);
        assert_eq!(rc[0].0, C);
        let out = rig.lease(C, rc[0].1, LeaseEvent::Granted);
        assert!(captures(&out).is_empty(), "sudah Suppress");
        assert_eq!(focus_changes(&out), [FocusView::Peer(C)]);
        assert_eq!(
            sends(&out),
            [(
                C,
                Input::MoveTo {
                    monitor: 0,
                    x: 0,
                    y: normalize(300, 720)
                }
            )]
        );
        // Up untuk tuts A yang tidak terkirim ke C tidak dikirim.
        assert!(sends(&rig.input(Input::Up(KEY_A))).is_empty());
    }

    #[test]
    fn a_to_b_without_ended_proceeds_after_lease_lifetime() {
        let mut rig = Rig::observe();
        let req_b = rig.enter_b(300);
        rig.input(Input::Motion { dx: 1919, dy: 0 });
        let out = rig.input(Input::Motion { dx: 5, dy: 0 });
        assert_eq!(ends(&out), [(B, req_b)]);
        assert!(rig.advance(749).is_empty());
        let out = rig.advance(1);
        let rc = requests(&out);
        assert_eq!(rc.len(), 1);
        assert_eq!(rc[0].0, C);
        // Granted tidak tiba: kembali lokal dengan Release, EndLease tidak perlu.
        let out = rig.advance(500);
        assert!(captures(&out).is_empty());
        assert_eq!(releases(&out).len(), 1);
        assert_eq!(rig.r.focus(), FocusView::Local);
        let late = rig.lease(C, rc[0].1, LeaseEvent::Granted);
        assert_eq!(ends(&late), [(C, rc[0].1)]);
    }

    #[test]
    fn virtual_cursor_is_clamped_and_move_to_vs_motion() {
        let mut rig = Rig::observe();
        rig.enter_b(1000);
        // Bawah B tidak punya rute: jepit pada baris terakhir.
        let out = rig.input(Input::Motion { dx: 0, dy: 5000 });
        assert_eq!(
            sends(&out),
            [(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: 0,
                    y: 65535
                }
            )]
        );
        // Terjepit: gerak lanjutan tidak mengirim apa pun.
        assert!(sends(&rig.input(Input::Motion { dx: 0, dy: 10 })).is_empty());
        // Gerak biasa: posisi absolut ternormalisasi.
        let out = rig.input(Input::Motion { dx: 100, dy: -1079 });
        assert_eq!(
            sends(&out),
            [(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: normalize(100, 1920),
                    y: 0
                }
            )]
        );
        // Tujuan tanpa POINTER_ABSOLUTE: Motion efektif (sudah dijepit).
        let mut p = params(1);
        p.pointer_absolute = false;
        rig.send(RouterIn::PeerOnline { peer: B, params: p });
        let out = rig.input(Input::Motion { dx: 10, dy: -50 });
        assert_eq!(sends(&out), [(B, Input::Motion { dx: 10, dy: 0 })]);
        let out = rig.input(Input::Scroll { dx: 0, dy: 120 });
        assert_eq!(sends(&out), [(B, Input::Scroll { dx: 0, dy: 120 })]);
    }

    #[test]
    fn swap_ctrl_cmd_keeps_up_matching_the_sent_down() {
        let mut rig = Rig::observe();
        let mut p = params(1);
        p.swap_ctrl_cmd = true;
        rig.send(RouterIn::PeerOnline { peer: B, params: p });
        rig.enter_b(500);
        assert_eq!(
            sends(&rig.input(Input::Down(Control::Key(0xE0)))),
            [(B, Input::Down(Control::Key(0xE3)))]
        );
        assert_eq!(
            sends(&rig.input(Input::Down(Control::Key(0xE7)))),
            [(B, Input::Down(Control::Key(0xE4)))]
        );
        assert_eq!(
            sends(&rig.input(Input::Down(Control::Button(1)))),
            [(B, Input::Down(Control::Button(1)))]
        );
        // Opsi berubah di tengah: Up tetap memakai usage yang sama dengan Down.
        rig.send(RouterIn::PeerOnline {
            peer: B,
            params: params(1),
        });
        assert_eq!(
            sends(&rig.input(Input::Up(Control::Key(0xE0)))),
            [(B, Input::Up(Control::Key(0xE3)))]
        );
        // Ctrl+Cmd (E0 tertukar ke E3) lainnya tak berubah.
        assert_eq!(
            sends(&rig.input(Input::Down(Control::Key(0xE3)))),
            [(B, Input::Down(Control::Key(0xE3)))]
        );
    }

    // ------------------------------------------------------- chord / force

    #[test]
    fn chord_in_remote_releases_sent_keys_then_ends_lease() {
        let mut rig = Rig::observe();
        let req = rig.enter_b(500);
        rig.input(Input::Down(LCTRL));
        rig.input(Input::Down(Control::Button(1)));
        let out = rig.send(RouterIn::Captured(Captured::Chord(
            ChordAction::ReturnLocal,
        )));
        let s = sends(&out);
        assert_eq!(s.len(), 2);
        assert!(s.contains(&(B, Input::Up(LCTRL))));
        assert!(s.contains(&(B, Input::Up(Control::Button(1)))));
        assert_eq!(ends(&out), [(B, req)]);
        assert!(captures(&out).is_empty());
        assert_eq!(focus_changes(&out), [FocusView::Local]);
        // Posisi Release = titik berangkat (tepi kanan A, baris 500).
        assert_eq!(releases(&out), [(None, Some((100 + 1919, 50 + 500)))]);
        // Kembali ke pengamatan: tidak ada Send lagi.
        assert!(sends(&rig.input(Input::Up(LCTRL))).is_empty());
    }

    #[test]
    fn force_local_for_every_reason_returns_local() {
        // `match` lengkap: varian baru membuat tes ini gagal dikompilasi.
        let reasons = [
            ForceReason::SecureInput,
            ForceReason::TapTimeout,
            ForceReason::CompositorReleased,
            ForceReason::Watchdog,
            ForceReason::Overflow,
        ];
        for reason in reasons {
            match reason {
                ForceReason::SecureInput
                | ForceReason::TapTimeout
                | ForceReason::CompositorReleased
                | ForceReason::Watchdog
                | ForceReason::Overflow => {}
            }
            let mut rig = Rig::observe();
            let req = rig.enter_b(500);
            rig.input(Input::Down(KEY_A));
            let out = rig.send(RouterIn::Captured(Captured::ForceLocal(reason)));
            assert_eq!(sends(&out), [(B, Input::Up(KEY_A))], "{reason:?}");
            assert_eq!(ends(&out), [(B, req)], "{reason:?}");
            assert_eq!(rig.r.focus(), FocusView::Local, "{reason:?}");
            assert_eq!(rig.r.capture_mode(), CaptureMode::Observe, "{reason:?}");
            // ForceLocal saat Switching membatalkan permintaan.
            let mut rig = Rig::observe();
            let req = requests(&rig.push_right(500))[0].1;
            rig.send(RouterIn::Captured(Captured::ForceLocal(reason)));
            let out = rig.lease(B, req, LeaseEvent::Granted);
            assert_eq!(ends(&out), [(B, req)], "{reason:?}");
            assert!(captures(&out).is_empty(), "{reason:?}");
        }
    }

    #[test]
    fn lease_end_and_peer_offline_leave_without_send_or_end() {
        for event in [
            LeaseEvent::Ended(EndReason::Locked),
            LeaseEvent::Expired,
            LeaseEvent::Denied(DenyReason::Busy),
        ] {
            let mut rig = Rig::observe();
            let req = rig.enter_b(500);
            rig.input(Input::Down(KEY_A));
            let out = rig.lease(B, req, event);
            assert!(sends(&out).is_empty());
            assert!(ends(&out).is_empty());
            assert_eq!(releases(&out).len(), 1);
            assert_eq!(focus_changes(&out), [FocusView::Local]);
        }
        let mut rig = Rig::observe();
        rig.enter_b(500);
        let out = rig.send(RouterIn::PeerOffline { peer: B });
        assert!(sends(&out).is_empty() && ends(&out).is_empty());
        assert_eq!(releases(&out).len(), 1);
        assert_eq!(rig.r.focus(), FocusView::Local);
        // Tujuan yang sudah offline tidak bisa dipilih.
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
        assert_eq!(unavailable(&out), [UnavailableReason::PeerOffline]);
    }

    #[test]
    fn stopped_source_ends_lease_without_touching_capture() {
        let mut rig = Rig::observe();
        let req = rig.enter_b(500);
        let out = rig.send(RouterIn::Captured(Captured::Stopped(
            crate::ports::StopReason::PermissionLost,
        )));
        assert_eq!(ends(&out), [(B, req)]);
        assert!(captures(&out).is_empty() && releases(&out).is_empty());
        assert_eq!(rig.r.focus(), FocusView::Local);
    }

    #[test]
    fn stray_lease_results_follow_rule_one() {
        let mut rig = Rig::observe();
        // Granted untuk req yang tak ada: EndLease; hasil lain diam.
        assert_eq!(ends(&rig.lease(B, 77, LeaseEvent::Granted)), [(B, 77)]);
        assert!(rig.lease(B, 77, LeaseEvent::Expired).is_empty());
        let req = rig.enter_b(500);
        assert_eq!(
            ends(&rig.lease(B, req + 1, LeaseEvent::Granted)),
            [(B, req + 1)]
        );
        assert_eq!(rig.r.focus(), FocusView::Peer(B), "Remote tidak terganggu");
    }

    // ------------------------------------------------------------- fokus manual

    #[test]
    fn manual_focus_on_observe_source_and_back() {
        let mut rig = Rig::observe();
        rig.pointer(100 + 700, 50 + 300);
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
        let rc = requests(&out);
        assert_eq!(rc.len(), 1);
        let out = rig.lease(B, rc[0].1, LeaseEvent::Granted);
        // Tengah monitor B.
        assert_eq!(
            sends(&out),
            [(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: normalize(960, 1920),
                    y: normalize(540, 1080)
                }
            )]
        );
        // Fokus lain saat Remote: A -> C manual.
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
        assert_eq!(ends(&out), [(B, rc[0].1)]);
        let out = rig.advance(750);
        assert_eq!(requests(&out)[0].0, C);
        // Fokus ke Local kembali ke posisi berangkat.
        let rc2 = requests(&out)[0].1;
        rig.lease(C, rc2, LeaseEvent::Granted);
        let out = rig.send(RouterIn::Focus(FocusTarget::Local));
        assert_eq!(ends(&out), [(C, rc2)]);
        assert_eq!(releases(&out), [(None, Some((100 + 700, 50 + 300)))]);
    }

    #[test]
    fn manual_focus_waits_for_held_then_gives_up() {
        let mut rig = Rig::observe();
        rig.held.set_held(true);
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
        assert!(requests(&out).is_empty());
        assert!(rig.advance(100).is_empty());
        rig.held.set_held(false);
        let out = rig.advance(30);
        assert_eq!(requests(&out).len(), 1);

        let mut rig = Rig::observe();
        rig.held.set_held(true);
        rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
        let out = rig.advance(500);
        assert_eq!(unavailable(&out), [UnavailableReason::Held]);
        assert_eq!(rig.r.focus(), FocusView::Local);
        // Pindah fokus saat sibuk ditolak.
        rig.held.set_held(false);
        rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
        assert_eq!(unavailable(&out), [UnavailableReason::Busy]);
    }

    #[test]
    fn drag_exception_is_off_by_default_and_only_covers_buttons() {
        let mut rig = Rig::observe();
        rig.input(Input::Down(Control::Button(1)));
        assert!(requests(&rig.push_right(500)).is_empty());
        rig.r.set_drag_exception(true);
        rig.held.set_held(true);
        let out = rig.input(Input::Motion { dx: 5, dy: 0 });
        assert_eq!(requests(&out).len(), 1);
        // Tuts (bukan tombol) tetap menahan.
        let mut rig = Rig::observe();
        rig.r.set_drag_exception(true);
        rig.input(Input::Down(Control::Button(1)));
        rig.input(Input::Down(LCTRL));
        assert!(requests(&rig.push_right(500)).is_empty());
    }

    // ------------------------------------------------------------- cara (b)

    fn barrier_rig() -> (Rig, u32, Vec<Barrier>) {
        let mut rig = Rig::barriers();
        let out = rig.send(three_in_a_row());
        let (rev, barriers) = out
            .iter()
            .find_map(|o| match o {
                RouterOut::SetBarriers { rev, barriers } => Some((*rev, barriers.clone())),
                _ => None,
            })
            .expect("SetBarriers");
        (rig, rev, barriers)
    }

    #[test]
    fn barriers_are_installed_in_os_coordinates_with_rising_rev() {
        let (mut rig, rev, barriers) = barrier_rig();
        // A hanya punya satu rute: tepi kanan ke B (x OS = 100 + 1919).
        assert_eq!(barriers.len(), 1);
        let b = barriers[0];
        assert_eq!(b.id, 1);
        assert_eq!((b.x1, b.x2), (100 + 1919, 100 + 1919));
        assert_eq!((b.y1, b.y2), (50, 50 + 1079));
        let out = rig.send(three_in_a_row());
        let rev2 = out
            .iter()
            .find_map(|o| match o {
                RouterOut::SetBarriers { rev, .. } => Some(*rev),
                _ => None,
            })
            .unwrap();
        assert!(rev2 > rev);
        // Peer offline: penghalang berkurang, rev naik.
        let out = rig.send(RouterIn::PeerOffline { peer: B });
        assert!(out.iter().any(|o| matches!(
            o,
            RouterOut::SetBarriers { rev, barriers } if *rev > rev2 && barriers.is_empty()
        )));
        // Sumber pengamatan tidak memasang penghalang.
        let mut obs = Rig::observe();
        assert!(!obs
            .send(three_in_a_row())
            .iter()
            .any(|o| matches!(o, RouterOut::SetBarriers { .. })));
    }

    #[test]
    fn stale_rev_activation_is_released_and_not_routed() {
        let (mut rig, rev, _) = barrier_rig();
        let out = rig.send(RouterIn::Captured(Captured::Activated {
            rev: rev - 1,
            activation: 10,
            barrier: 1,
            x: 100 + 1919,
            y: 50 + 200,
        }));
        assert_eq!(releases(&out), [(Some(10), None)]);
        assert!(requests(&out).is_empty());
        // Id penghalang tak dikenal pada rev sah: juga dilepas.
        let out = rig.send(RouterIn::Captured(Captured::Activated {
            rev,
            activation: 11,
            barrier: 9,
            x: 0,
            y: 0,
        }));
        assert_eq!(releases(&out), [(Some(11), None)]);
        assert!(requests(&out).is_empty());
    }

    #[test]
    fn barrier_activation_no_send_before_granted_and_release_carries_activation() {
        let (mut rig, rev, _) = barrier_rig();
        let out = rig.send(RouterIn::Captured(Captured::Activated {
            rev,
            activation: 5,
            barrier: 1,
            x: 100 + 1919,
            y: 50 + 200,
        }));
        let req = requests(&out)[0].1;
        assert!(captures(&out).is_empty() && sends(&out).is_empty());
        // Input selama Switching tidak dikirim ke siapa pun.
        assert!(sends(&rig.input(Input::Down(KEY_A))).is_empty());
        assert!(sends(&rig.input(Input::Up(KEY_A))).is_empty());
        assert!(sends(&rig.input(Input::Motion { dx: 5, dy: 5 })).is_empty());
        let out = rig.lease(B, req, LeaseEvent::Granted);
        assert_eq!(captures(&out), [CaptureMode::Suppress]);
        assert_eq!(
            sends(&out),
            [(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: 0,
                    y: normalize(200, 1080)
                }
            )]
        );
        // Chord: Release membawa aktivasi tersimpan.
        let out = rig.send(RouterIn::Captured(Captured::Chord(
            ChordAction::ReturnLocal,
        )));
        assert_eq!(releases(&out), [(Some(5), Some((100 + 1919, 50 + 200)))]);
        assert_eq!(ends(&out), [(B, req)]);
    }

    #[test]
    fn two_activations_on_one_rev_do_not_release_each_other() {
        let (mut rig, rev, _) = barrier_rig();
        let act = |rig: &mut Rig, activation: u64| {
            rig.send(RouterIn::Captured(Captured::Activated {
                rev,
                activation,
                barrier: 1,
                x: 100 + 1919,
                y: 50 + 100,
            }))
        };
        let req1 = requests(&act(&mut rig, 1))[0].1;
        // Denied: Release membawa aktivasi 1 (milik yang ditolak).
        let out = rig.lease(B, req1, LeaseEvent::Denied(DenyReason::Busy));
        assert_eq!(releases(&out), [(Some(1), Some((100 + 1919, 50 + 100)))]);
        // Aktivasi 2 pada rev yang sama; pelepasan 1 yang terlambat tiba di compositor
        // sesudahnya, tetapi router hanya pernah memakai id yang tersimpan.
        let req2 = requests(&act(&mut rig, 2))[0].1;
        rig.lease(B, req2, LeaseEvent::Granted);
        let out = rig.send(RouterIn::Captured(Captured::Chord(
            ChordAction::ReturnLocal,
        )));
        assert_eq!(releases(&out)[0].0, Some(2));
        // Aktivasi liar saat bukan Local: dilepas sendiri, tidak mengganggu.
        let req3 = requests(&act(&mut rig, 3))[0].1;
        rig.lease(B, req3, LeaseEvent::Granted);
        let out = act(&mut rig, 4);
        assert_eq!(releases(&out), [(Some(4), None)]);
        assert_eq!(rig.r.focus(), FocusView::Peer(B));
        // Duplikat aktivasi aktif: diabaikan.
        assert!(act(&mut rig, 3).is_empty());
    }

    #[test]
    fn barrier_source_manual_focus_and_broadcast_need_an_activation() {
        let (mut rig, rev, _) = barrier_rig();
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(B)));
        assert_eq!(unavailable(&out), [UnavailableReason::NoActivation]);
        assert!(requests(&out).is_empty());
        let out = rig.send(RouterIn::BroadcastStart {
            members: vec![(B, 0)],
            mode: Mode::Both,
        });
        assert_eq!(unavailable(&out), [UnavailableReason::NoActivation]);
        // Dengan aktivasi aktif (Remote B), fokus manual ke C diizinkan.
        let req = requests(&rig.send(RouterIn::Captured(Captured::Activated {
            rev,
            activation: 8,
            barrier: 1,
            x: 100 + 1919,
            y: 50 + 100,
        })))[0]
            .1;
        rig.lease(B, req, LeaseEvent::Granted);
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
        assert_eq!(ends(&out), [(B, req)]);
        assert!(unavailable(&out).is_empty());
    }

    /// `restore_local` mengosongkan `stale`: tuts yang ditahan saat B->C lalu gagal (Denied)
    /// tidak boleh menelan tekan pertama di sesi Remote berikutnya (kedua cara deteksi).
    #[test]
    fn restore_local_clears_stale_so_first_press_after_denied_is_sent() {
        for barriers in [false, true] {
            let (mut rig, rev, _) = barrier_rig();
            if !barriers {
                rig = Rig::observe();
            }
            let mut act = 10;
            let mut enter = |rig: &mut Rig| -> u64 {
                if !barriers {
                    rig.pointer(100 + 500, 50 + 300);
                    return rig.enter_b(300);
                }
                act += 1;
                let out = rig.send(RouterIn::Captured(Captured::Activated {
                    rev,
                    activation: act,
                    barrier: 1,
                    x: 100 + 1919,
                    y: 50 + 300,
                }));
                let req = requests(&out)[0].1;
                rig.lease(B, req, LeaseEvent::Granted);
                req
            };
            let req_b = enter(&mut rig);
            assert_eq!(
                sends(&rig.input(Input::Down(KEY_A))),
                [(B, Input::Down(KEY_A))]
            );
            let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
            assert_eq!(ends(&out), [(B, req_b)], "barriers={barriers}");
            let out = rig.lease(B, req_b, LeaseEvent::Ended(EndReason::Released));
            let req_c = requests(&out)[0].1;
            rig.lease(C, req_c, LeaseEvent::Denied(DenyReason::Busy));
            assert_eq!(rig.r.focus(), FocusView::Local, "barriers={barriers}");
            rig.input(Input::Up(KEY_A));
            enter(&mut rig);
            assert_eq!(
                sends(&rig.input(Input::Down(KEY_A))),
                [(B, Input::Down(KEY_A))],
                "barriers={barriers}"
            );
        }
    }

    #[test]
    fn compositor_release_clears_activation() {
        let (mut rig, rev, _) = barrier_rig();
        let req = requests(&rig.send(RouterIn::Captured(Captured::Activated {
            rev,
            activation: 6,
            barrier: 1,
            x: 100 + 1919,
            y: 50 + 100,
        })))[0]
            .1;
        rig.lease(B, req, LeaseEvent::Granted);
        let out = rig.send(RouterIn::Captured(Captured::ForceLocal(
            ForceReason::CompositorReleased,
        )));
        assert_eq!(ends(&out), [(B, req)]);
        // Aktivasi sudah dilepas compositor: tidak ada Release untuknya.
        assert!(releases(&out).is_empty());
        assert_eq!(captures(&out), [CaptureMode::Observe]);
    }

    #[test]
    fn held_keys_defer_barrier_crossing_until_free_or_release_on_timeout() {
        let (mut rig, rev, _) = barrier_rig();
        rig.held.set_held(true);
        let act = |rig: &mut Rig| {
            rig.send(RouterIn::Captured(Captured::Activated {
                rev,
                activation: 3,
                barrier: 1,
                x: 100 + 1919,
                y: 50 + 100,
            }))
        };
        assert!(requests(&act(&mut rig)).is_empty());
        rig.held.set_held(false);
        assert_eq!(requests(&rig.advance(30)).len(), 1);

        let (mut rig, rev, _) = barrier_rig();
        rig.held.set_held(true);
        rig.send(RouterIn::Captured(Captured::Activated {
            rev,
            activation: 3,
            barrier: 1,
            x: 100 + 1919,
            y: 50 + 100,
        }));
        let out = rig.advance(500);
        assert_eq!(unavailable(&out), [UnavailableReason::Held]);
        assert_eq!(releases(&out), [(Some(3), Some((100 + 1919, 50 + 100)))]);
    }

    // ---------------------------------------------------------- blanket impl

    #[test]
    fn scripted_source_control_works_as_held_probe() {
        let (mut source, handle) = ScriptedSource::pair(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            vec![],
        );
        let (tx, rx) = sync_channel(8);
        let control = crate::ports::InputSource::start(&mut source, tx).unwrap();
        let mut router = Router::new(
            A,
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
        );
        let now = Instant::now();
        router.handle(
            RouterIn::PeerOnline {
                peer: B,
                params: params(1),
            },
            now,
            &control,
        );
        router.handle(three_in_a_row(), now, &control);
        handle.set_any_held(true);
        let probe: &dyn HeldProbe = &control;
        assert!(probe.any_held().unwrap());
        let ev = |input| RouterIn::Captured(Captured::Input { input, at: now });
        router.handle(
            RouterIn::Captured(Captured::Pointer {
                x: 100 + 1919,
                y: 50 + 10,
                at: now,
            }),
            now,
            &control,
        );
        let out = router.handle(ev(Input::Motion { dx: 4, dy: 0 }), now, &control);
        assert!(requests(&out).is_empty(), "any_held dari sumber menahan");
        handle.set_any_held(false);
        let out = router.handle(ev(Input::Motion { dx: 4, dy: 0 }), now, &control);
        assert_eq!(requests(&out).len(), 1);
        assert_eq!(rx.try_recv().err(), Some(TryRecvError::Empty));
    }

    // -------------------------------------------------------------- broadcast

    fn bcast_rig() -> (Rig, Vec<u64>) {
        let mut rig = Rig::observe();
        rig.pointer(100 + 500, 50 + 400);
        let out = rig.send(RouterIn::BroadcastStart {
            members: vec![(B, 3), (C, 7)],
            mode: Mode::Both,
        });
        let rc = requests(&out);
        assert_eq!(rc.len(), 2);
        assert_eq!(rc[0].2, LeasePurpose::Broadcast { monitor: 3 });
        assert_eq!(rc[1].2, LeasePurpose::Broadcast { monitor: 7 });
        assert!(captures(&out).is_empty());
        (rig, vec![rc[0].1, rc[1].1])
    }

    #[test]
    fn broadcast_members_join_per_granted_and_pointer_uses_all_monitors() {
        let (mut rig, reqs) = bcast_rig();
        let out = rig.lease(B, reqs[0], LeaseEvent::Granted);
        assert_eq!(joined_peers(&out), [B]);
        assert_eq!(captures(&out), [CaptureMode::Suppress]);
        assert_eq!(
            focus_changes(&out),
            [FocusView::Broadcast { members: vec![B] }]
        );
        let queue = out
            .into_iter()
            .find_map(|o| match o {
                RouterOut::BroadcastJoined { queue, session, .. } => {
                    assert_eq!(
                        session,
                        Session {
                            connection: 1,
                            lease: 1
                        }
                    );
                    Some(queue)
                }
                _ => None,
            })
            .unwrap();
        // Anggota kedua masuk belakangan tanpa Suppress ulang.
        let out = rig.lease(C, reqs[1], LeaseEvent::Granted);
        assert_eq!(joined_peers(&out), [C]);
        assert!(captures(&out).is_empty());
        assert_eq!(
            focus_changes(&out),
            [FocusView::Broadcast {
                members: vec![B, C]
            }]
        );
        // Tidak ada Send: semuanya lewat antrean Broadcast.
        let out = rig.input(Input::Motion { dx: 10, dy: 0 });
        assert!(sends(&out).is_empty());
        assert_eq!(
            queue.try_recv(),
            Ok(Input::MoveTo {
                monitor: ALL_MONITORS,
                x: normalize(510, 1920),
                y: normalize(400, 1080)
            })
        );
        rig.input(Input::Down(KEY_A));
        assert_eq!(queue.try_recv(), Ok(Input::Down(KEY_A)));
    }

    #[test]
    fn broadcast_member_expired_is_removed_without_stalling_others() {
        let (mut rig, reqs) = bcast_rig();
        let out = rig.lease(B, reqs[0], LeaseEvent::Granted);
        let queue_b = out
            .into_iter()
            .find_map(|o| match o {
                RouterOut::BroadcastJoined { queue, .. } => Some(queue),
                _ => None,
            })
            .unwrap();
        let out = rig.lease(C, reqs[1], LeaseEvent::Granted);
        assert_eq!(joined_peers(&out), [C]);
        let out = rig.lease(C, reqs[1], LeaseEvent::Expired);
        assert!(ends(&out).is_empty(), "lease sudah mati");
        assert_eq!(
            focus_changes(&out),
            [FocusView::Broadcast { members: vec![B] }]
        );
        assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
        rig.input(Input::Down(KEY_A));
        assert_eq!(queue_b.try_recv(), Ok(Input::Down(KEY_A)));
        // Anggota terakhir habis: kembali lokal.
        let out = rig.lease(B, reqs[0], LeaseEvent::Expired);
        assert_eq!(releases(&out).len(), 1);
        assert_eq!(rig.r.focus(), FocusView::Local);
        assert_eq!(queue_b.try_recv(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn broadcast_unanswered_member_times_out_and_late_granted_is_ended() {
        let (mut rig, reqs) = bcast_rig();
        rig.lease(B, reqs[0], LeaseEvent::Granted);
        assert_eq!(rig.r.next_deadline(), Some(rig.now + GRANT));
        rig.advance(500);
        assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![B] });
        let out = rig.lease(C, reqs[1], LeaseEvent::Granted);
        assert_eq!(ends(&out), [(C, reqs[1])]);
        assert!(joined_peers(&out).is_empty());
        // Ditolak: tidak masuk, yang lain tak terganggu.
        let (mut rig, reqs) = bcast_rig();
        rig.lease(B, reqs[0], LeaseEvent::Denied(DenyReason::Busy));
        let out = rig.lease(C, reqs[1], LeaseEvent::Granted);
        assert_eq!(joined_peers(&out), [C]);
        assert_eq!(captures(&out), [CaptureMode::Suppress]);
    }

    #[test]
    fn broadcast_with_all_members_denied_stays_local() {
        let (mut rig, reqs) = bcast_rig();
        rig.lease(B, reqs[0], LeaseEvent::Denied(DenyReason::Busy));
        let out = rig.lease(C, reqs[1], LeaseEvent::Denied(DenyReason::NoPermission));
        assert!(captures(&out).is_empty());
        assert_eq!(rig.r.focus(), FocusView::Local);
        assert_eq!(rig.r.capture_mode(), CaptureMode::Observe);
        // Broadcast baru bisa dimulai lagi.
        let out = rig.send(RouterIn::BroadcastStart {
            members: vec![(B, 0)],
            mode: Mode::Keyboard,
        });
        assert_eq!(requests(&out).len(), 1);
    }

    #[test]
    fn returning_member_does_not_rejoin_automatically() {
        let (mut rig, reqs) = bcast_rig();
        rig.lease(B, reqs[0], LeaseEvent::Granted);
        rig.lease(C, reqs[1], LeaseEvent::Granted);
        let out = rig.send(RouterIn::PeerOffline { peer: C });
        assert!(ends(&out).is_empty() && requests(&out).is_empty());
        let out = rig.send(RouterIn::PeerOnline {
            peer: C,
            params: params(5),
        });
        assert!(requests(&out).is_empty() && joined_peers(&out).is_empty());
        assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![B] });
    }

    #[test]
    fn broadcast_reselection_many_times_on_one_connection() {
        let mut rig = Rig::observe();
        rig.pointer(100 + 500, 50 + 400);
        let mut last_lease = 0;
        for round in 0..6 {
            let out = rig.send(RouterIn::BroadcastStart {
                members: vec![(B, 0)],
                mode: Mode::Both,
            });
            let req = requests(&out)[0].1;
            let out = rig.lease(B, req, LeaseEvent::Granted);
            let session = out
                .iter()
                .find_map(|o| match o {
                    RouterOut::BroadcastJoined { session, .. } => Some(*session),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("round {round}: harus masuk"));
            assert_eq!(session.connection, 1);
            assert!(session.lease > last_lease);
            last_lease = session.lease;
            // Berhenti lewat daftar kosong: EndLease dan kembali lokal.
            let out = rig.send(RouterIn::BroadcastStart {
                members: vec![],
                mode: Mode::Both,
            });
            assert_eq!(ends(&out), [(B, req)], "round {round}");
            assert_eq!(rig.r.focus(), FocusView::Local);
        }
        // Pemilihan ulang pada kelompok yang sama berkali-kali (monitor berganti):
        // lease anggota diakhiri lalu diminta lagi; `select` menerima tiap kali.
        let (mut rig, reqs) = bcast_rig();
        rig.lease(B, reqs[0], LeaseEvent::Granted);
        // Daftar yang sama: tidak ada perubahan.
        let out = rig.send(RouterIn::BroadcastStart {
            members: vec![(B, 3), (C, 7)],
            mode: Mode::Both,
        });
        assert!(out.is_empty());
        let mut req = reqs[0];
        let mut last_lease = 1;
        for round in 0..5u16 {
            let out = rig.send(RouterIn::BroadcastStart {
                members: vec![(B, 10 + round), (C, 7)],
                mode: Mode::Keyboard,
            });
            assert_eq!(ends(&out), [(B, req)], "round {round}");
            let rc = requests(&out);
            assert_eq!(rc.len(), 1, "round {round}");
            assert_eq!(
                rc[0].2,
                LeasePurpose::Broadcast {
                    monitor: 10 + round
                }
            );
            req = rc[0].1;
            let out = rig.lease(B, req, LeaseEvent::Granted);
            let session = out
                .iter()
                .find_map(|o| match o {
                    RouterOut::BroadcastJoined { session, .. } => Some(*session),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("round {round}: harus masuk lagi"));
            assert_eq!(session.connection, 1);
            assert!(session.lease > last_lease);
            last_lease = session.lease;
        }
        assert_eq!(rig.r.focus(), FocusView::Broadcast { members: vec![B] });
    }

    #[test]
    fn chord_in_broadcast_releases_modifiers_then_ends_every_lease() {
        let (mut rig, reqs) = bcast_rig();
        let out = rig.lease(B, reqs[0], LeaseEvent::Granted);
        let queue_b = out
            .into_iter()
            .find_map(|o| match o {
                RouterOut::BroadcastJoined { queue, .. } => Some(queue),
                _ => None,
            })
            .unwrap();
        let out = rig.lease(C, reqs[1], LeaseEvent::Granted);
        let _queue_c = out.into_iter().find_map(|o| match o {
            RouterOut::BroadcastJoined { queue, .. } => Some(queue),
            _ => None,
        });
        rig.input(Input::Down(LCTRL));
        assert_eq!(queue_b.try_recv(), Ok(Input::Down(LCTRL)));
        let out = rig.send(RouterIn::Captured(Captured::Chord(
            ChordAction::ReturnLocal,
        )));
        let e = ends(&out);
        assert_eq!(e.len(), 2);
        assert!(e.contains(&(B, reqs[0])) && e.contains(&(C, reqs[1])));
        assert_eq!(releases(&out).len(), 1);
        assert_eq!(focus_changes(&out), [FocusView::Local]);
        // Up dari modifier sampai ke antrean (pekerja menguras), lalu tertutup.
        assert_eq!(queue_b.try_recv(), Ok(Input::Up(LCTRL)));
        assert_eq!(queue_b.try_recv(), Err(TryRecvError::Disconnected));
        assert!(!queue_b.is_cancelled());
    }

    #[test]
    fn broadcast_unapproved_member_is_ended_not_joined() {
        let mut rig = Rig::observe();
        let mut p = params(1);
        p.broadcast_approved = false;
        rig.send(RouterIn::PeerOnline { peer: B, params: p });
        let out = rig.send(RouterIn::BroadcastStart {
            members: vec![(B, 0), (C, 0)],
            mode: Mode::Both,
        });
        let rc = requests(&out);
        let out = rig.lease(B, rc[0].1, LeaseEvent::Granted);
        assert_eq!(ends(&out), [(B, rc[0].1)]);
        assert!(joined_peers(&out).is_empty());
        let out = rig.lease(C, rc[1].1, LeaseEvent::Granted);
        assert_eq!(joined_peers(&out), [C]);
    }

    #[test]
    fn broadcast_stop_command_and_busy_states() {
        let (mut rig, reqs) = bcast_rig();
        rig.lease(B, reqs[0], LeaseEvent::Granted);
        let out = rig.send(RouterIn::Focus(FocusTarget::Peer(C)));
        assert_eq!(unavailable(&out), [UnavailableReason::Busy]);
        let out = rig.send(RouterIn::BroadcastStop);
        assert_eq!(ends(&out), [(B, reqs[0])]);
        assert_eq!(rig.r.focus(), FocusView::Local);
        let out = rig.send(RouterIn::BroadcastStart {
            members: vec![],
            mode: Mode::Both,
        });
        assert_eq!(unavailable(&out), [UnavailableReason::NoMembers]);
    }

    // -------------------------------------------------- properti deterministik

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, bound: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % bound
        }
    }

    /// Invarian 12: tidak ada `Send{peer}` tanpa lease `Granted` aktif untuk peer
    /// itu, dan tidak ada `BroadcastJoined` tanpa `Granted`.
    #[test]
    fn property_no_send_without_a_granted_active_lease() {
        let (mut total_sends, mut total_joined, mut total_requests) = (0, 0, 0);
        for seed in 0..40u64 {
            let mut rng = Lcg(seed * 7919 + 1);
            let mut rig = Rig::observe();
            let mut outstanding: Vec<(DeviceId, u64)> = Vec::new();
            let mut granted: BTreeSet<(DeviceId, u64)> = BTreeSet::new();
            // `req` Focus terbaru per peer: Remote selalu memakai lease itu.
            let mut focus_req: BTreeMap<DeviceId, u64> = BTreeMap::new();
            // Pencabutan lease dari masukan berlaku SEBELUM keluaran langkah itu.
            let mut revoke: Vec<(DeviceId, u64)> = Vec::new();
            for step in 0..400 {
                rig.held.set_held(rng.next(6) == 0);
                let latest = outstanding.last().copied();
                let motion = |rng: &mut Lcg, span: u64| {
                    RouterIn::Captured(Captured::Input {
                        input: Input::Motion {
                            dx: rng.next(span) as i32 - span as i32 / 2,
                            dy: rng.next(span / 4 + 1) as i32 - span as i32 / 8,
                        },
                        at: rig.now,
                    })
                };
                let ev = match rng.next(20) {
                    0 => RouterIn::Captured(Captured::Pointer {
                        x: 100 + rng.next(1920) as i32,
                        y: 50 + rng.next(1080) as i32,
                        at: rig.now,
                    }),
                    1 => RouterIn::Captured(Captured::Pointer {
                        x: 100 + 1919,
                        y: 50 + rng.next(700) as i32,
                        at: rig.now,
                    }),
                    2 | 3 => motion(&mut rng, 4000),
                    4 => RouterIn::Captured(Captured::Input {
                        input: if rng.next(2) == 0 {
                            Input::Down(Control::Key(rng.next(2) as u16 * 3 + 0xE0))
                        } else {
                            Input::Up(Control::Key(rng.next(2) as u16 * 3 + 0xE0))
                        },
                        at: rig.now,
                    }),
                    5..=8 => {
                        // Granted untuk permintaan terakhir (atau acak bila tak ada).
                        let (peer, req) =
                            latest.unwrap_or(([B, C][rng.next(2) as usize], rng.next(30) + 1));
                        granted.insert((peer, req));
                        RouterIn::Lease {
                            peer,
                            req,
                            event: LeaseEvent::Granted,
                        }
                    }
                    9 => {
                        let (peer, req) = if !outstanding.is_empty() && rng.next(4) != 0 {
                            outstanding[rng.next(outstanding.len() as u64) as usize]
                        } else {
                            ([B, C][rng.next(2) as usize], rng.next(30) + 1)
                        };
                        let event = match rng.next(5) {
                            0..=1 => LeaseEvent::Granted,
                            2 => LeaseEvent::Denied(DenyReason::Busy),
                            3 => LeaseEvent::Expired,
                            _ => LeaseEvent::Ended(EndReason::Released),
                        };
                        if event == LeaseEvent::Granted {
                            granted.insert((peer, req));
                        } else {
                            revoke.push((peer, req));
                        }
                        RouterIn::Lease { peer, req, event }
                    }
                    10 | 11 => RouterIn::Focus(match rng.next(5) {
                        0 => FocusTarget::Local,
                        1 | 2 => FocusTarget::Peer(B),
                        _ => FocusTarget::Peer(C),
                    }),
                    12 => RouterIn::Captured(match rng.next(5) {
                        0 => Captured::Chord(ChordAction::ReturnLocal),
                        1 => Captured::ForceLocal(ForceReason::Overflow),
                        2 => Captured::ForceLocal(ForceReason::Watchdog),
                        _ => Captured::Input {
                            input: Input::Scroll { dx: 0, dy: 120 },
                            at: rig.now,
                        },
                    }),
                    13 => {
                        let peer = [B, C][rng.next(2) as usize];
                        if rng.next(4) == 0 {
                            revoke.push((peer, 0));
                            RouterIn::PeerOffline { peer }
                        } else {
                            RouterIn::PeerOnline {
                                peer,
                                params: params(rng.next(3) + 1),
                            }
                        }
                    }
                    14 => RouterIn::BroadcastStart {
                        members: vec![(B, 0), (C, 1)][..rng.next(3) as usize].to_vec(),
                        mode: Mode::Both,
                    },
                    15 if rng.next(3) == 0 => RouterIn::BroadcastStop,
                    _ => motion(&mut rng, 200),
                };
                for (p, req) in revoke.drain(..) {
                    if req == 0 {
                        granted.retain(|(q, _)| *q != p);
                    } else {
                        granted.remove(&(p, req));
                    }
                }
                let mut out = rig.send(ev);
                rig.now += Duration::from_millis(rng.next(120));
                out.extend(rig.r.tick(rig.now, &rig.held));
                for o in &out {
                    match o {
                        RouterOut::RequestLease { peer, req, purpose } => {
                            assert!(*req != 0);
                            total_requests += 1;
                            outstanding.push((*peer, *req));
                            if *purpose == LeasePurpose::Focus {
                                focus_req.insert(*peer, *req);
                            }
                        }
                        RouterOut::Send { peer, .. } => {
                            total_sends += 1;
                            let req = focus_req.get(peer).copied().unwrap_or(0);
                            assert!(
                                granted.contains(&(*peer, req)),
                                "seed {seed} step {step}: Send ke {peer:?} tanpa lease aktif (req {req})"
                            );
                        }
                        RouterOut::EndLease { peer, req } => {
                            granted.remove(&(*peer, *req));
                        }
                        RouterOut::BroadcastJoined { peer, req, .. } => {
                            total_joined += 1;
                            assert!(
                                granted.contains(&(*peer, *req)),
                                "seed {seed} step {step}: BroadcastJoined tanpa Granted yang hidup"
                            );
                        }
                        _ => {}
                    }
                }
                // Pengamatan fokus konsisten dengan capture.
                if matches!(
                    rig.r.focus(),
                    FocusView::Peer(_) | FocusView::Broadcast { .. }
                ) {
                    assert_eq!(rig.r.capture_mode(), CaptureMode::Suppress);
                }
            }
        }
        // Pengacakan harus benar-benar menjangkau Remote dan Broadcast.
        assert!(total_requests > 100, "{total_requests}");
        assert!(total_sends > 100, "{total_sends}");
        assert!(total_joined > 0, "{total_joined}");
    }

    #[test]
    fn stale_captured_input_before_entered_at_is_dropped() {
        let mut rig = Rig::observe();
        let before_enter = rig.now;
        rig.now += Duration::from_millis(25);
        rig.enter_b(500);
        // Input yang diambil sebelum enter_b selesai harus dibuang agar tidak nyasar di tujuan.
        let out_stale = rig.send(RouterIn::Captured(Captured::Input {
            input: Input::Motion { dx: 40, dy: 0 },
            at: before_enter,
        }));
        assert!(sends(&out_stale).is_empty(), "{out_stale:?}");
        // Input sesudah masuk ke remote diteruskan normal (diterjemahkan menjadi MoveTo untuk B yang pointer_absolute).
        let out_fresh = rig.input(Input::Motion { dx: 12, dy: 0 });
        assert!(
            sends(&out_fresh).contains(&(
                B,
                Input::MoveTo {
                    monitor: 0,
                    x: normalize(12, 1920),
                    y: normalize(500, 1080),
                }
            )),
            "{out_fresh:?}"
        );
    }

    #[test]
    fn on_layout_clamp_emits_moveto_for_pointer_absolute() {
        let mut rig = Rig::observe();
        rig.enter_b(950);
        // Susutkan monitor B menjadi 1280x720 sehingga kursor y=950 keluar batas -> harus dijepit & MoveTo dikirim.
        let geometry = Geometry::new(vec![
            mon(A, "a0", 0, 0, 1920, 1080),
            mon(B, "b0", 1920, 0, 1280, 720),
        ])
        .unwrap();
        let mut peers = BTreeMap::new();
        peers.insert(B, vec![info("b0", 0, 0, 1280, 720, true)]);
        let out = rig.send(RouterIn::LayoutApplied {
            geometry,
            local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
            peer_monitors: peers,
        });
        assert!(
            sends(&out).iter().any(|(p, i)| {
                *p == B && matches!(i, Input::MoveTo { monitor: 0, y, .. } if *y == normalize(719, 720))
            }),
            "diharapkan MoveTo terjepit saat layout menyusut: {out:?}"
        );
    }

    #[test]
    fn remote_exit_checks_origin_monitor_surface_first() {
        let mut rig = Rig::observe();
        let geometry = Geometry::new(vec![
            mon(A, "a0", 0, 0, 1920, 1080),
            mon(B, "b0", 1920, 0, 1920, 1080),
            mon(B, "b1", 1920, 1080, 1280, 720),
        ])
        .unwrap();
        let mut peers = BTreeMap::new();
        peers.insert(
            B,
            vec![
                info("b0", 0, 0, 1920, 1080, true),
                info("b1", 0, 1080, 1280, 720, false),
            ],
        );
        rig.send(RouterIn::LayoutApplied {
            geometry,
            local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
            peer_monitors: peers,
        });
        rig.enter_b(500);
        // Gerak ke kiri melewati tepi 1920 kembali dari B(b0) ke Local(A).
        let out = rig.input(Input::Motion { dx: -50, dy: 0 });
        assert_eq!(rig.r.focus(), FocusView::Local, "{out:?}");
    }
}
