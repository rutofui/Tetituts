//! Pembantu tes milik WS-13: harness `Router` yang dipakai ulang (juga oleh
//! WS-30) dan matriks skenario deterministik di modul `router`.
//!
//! Modul MURNI (tanpa fitur `net`, tanpa `engine`/transport, tanpa jam atau
//! thread nyata). Isi:
//! - [`RouterRig`]: memegang `Router`, [`ManualClock`], dan `HeldProbe` (`ManualHeld`
//!   atau kontrol `ScriptedSource` yang sungguh dipanggil, termasuk `set_mode`,
//!   `set_barriers`, `release`). Pengirim event (`pointer`, `motion`, `press`,
//!   `grant`, `advance`, `activate`, ...) selalu memanggil [`Invariants`].
//! - [`Invariants`]: pemeriksa invarian atas semua `RouterIn`/`RouterOut`
//!   (tidak ada `Send` tanpa lease `Granted` yang hidup, tidak ada
//!   `BroadcastJoined` tanpa `Granted`, `Up` selalu berpasangan dengan `Down`
//!   terkirim termasuk tukar Ctrl/Cmd, tidak ada `Down` baru untuk tuts yang
//!   tertahan fisik sejak sebelum masuk, `rev` penghalang naik, dst.).
//! - [`XorShift`]: pembangkit acak berbenih tetap; [`RouterRig::random_step`].
//! - Pembantu `Geometry`: [`layout_two`], [`layout_three`], [`layout_two_short`],
//!   [`peer_params`], konstanta [`DEV_A`], [`DEV_B`], [`DEV_C`].

use crate::broadcast::{Mode, TargetInput};
use crate::layout::{Availability, Geometry, Monitor, MonitorId, Rect};
use crate::layout_doc::hexid;
use crate::lease::{Control, Input, Session};
use crate::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, ChordAction, ForceReason, InputSource,
    SourceCaps, StopReason,
};
use crate::proto::{
    DenyReason, DeviceId, EndReason, FocusTarget, FocusView, LeasePurpose, MonitorInfo,
};
use crate::router::{
    EdgeHold, HeldProbe, LeaseEvent, ManualHeld, PeerParams, Router, RouterIn, RouterOut,
    UnavailableReason,
};
use crate::testkit::{ManualClock, ScriptedSource, SourceHandle};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::time::Duration;

// ------------------------------------------------------------------ konstanta

pub const DEV_A: DeviceId = [1; 32];
pub const DEV_B: DeviceId = [2; 32];
pub const DEV_C: DeviceId = [3; 32];
/// Tenggat grant bawaan [`peer_params`].
pub const GRANT: Duration = Duration::from_millis(500);
/// Masa lease kelas rute bawaan [`peer_params`].
pub const LIFETIME: Duration = Duration::from_millis(750);
/// Posisi monitor `a0` perangkat sendiri di koordinat OS (tata letak berawal di 0,0).
pub const OS_X: i32 = 100;
pub const OS_Y: i32 = 50;
pub const KEY_A: Control = Control::Key(4);
pub const LCTRL: Control = Control::Key(0xE0);
pub const LCMD: Control = Control::Key(0xE3);
pub const BUTTON_1: Control = Control::Button(1);

/// Parameter peer bawaan: absolut, `GRANT`, `LIFETIME`, tanpa tukar, Broadcast disetujui.
pub fn peer_params(connection: u64) -> PeerParams {
    PeerParams {
        connection,
        input_ready: true,
        pointer_absolute: true,
        grant_timeout: GRANT,
        lease_lifetime: LIFETIME,
        swap_ctrl_cmd: false,
        broadcast_approved: true,
        shared: false,
    }
}

/// [`peer_params`] untuk peer pointer bersama.
pub fn shared_params(connection: u64) -> PeerParams {
    PeerParams {
        shared: true,
        ..peer_params(connection)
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

/// `MonitorInfo` dengan skala 1000 (koordinat OS `x`,`y`).
pub fn monitor_info(id: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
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

fn layout_of(
    monitors: Vec<Monitor>,
    peers: Vec<(DeviceId, MonitorInfo)>,
    local: MonitorInfo,
) -> RouterIn {
    let geometry = Geometry::new(monitors).expect("geometri uji sah");
    let mut peer_monitors = BTreeMap::new();
    for (dev, info) in peers {
        peer_monitors.insert(dev, vec![info]);
    }
    RouterIn::LayoutApplied {
        geometry,
        local_monitors: vec![local],
        peer_monitors,
    }
}

fn local_a() -> MonitorInfo {
    monitor_info("a0", OS_X, OS_Y, 1920, 1080, true)
}

/// A (0..1920) | B (1920..3840), keduanya 1920x1080.
pub fn layout_two() -> RouterIn {
    layout_of(
        vec![
            mon(DEV_A, "a0", 0, 0, 1920, 1080),
            mon(DEV_B, "b0", 1920, 0, 1920, 1080),
        ],
        vec![(DEV_B, monitor_info("b0", 0, 0, 1920, 1080, true))],
        local_a(),
    )
}

/// A | B | C (C 1280x720), berjajar; tepi A-B dan B-C.
pub fn layout_three() -> RouterIn {
    layout_of(
        vec![
            mon(DEV_A, "a0", 0, 0, 1920, 1080),
            mon(DEV_B, "b0", 1920, 0, 1920, 1080),
            mon(DEV_C, "c0", 3840, 0, 1280, 720),
        ],
        vec![
            (DEV_B, monitor_info("b0", 0, 0, 1920, 1080, true)),
            (DEV_C, monitor_info("c0", 0, 0, 1280, 720, true)),
        ],
        local_a(),
    )
}

/// A | B dengan B hanya setinggi 540: tepi bersama hanya baris 0..540.
pub fn layout_two_short() -> RouterIn {
    layout_of(
        vec![
            mon(DEV_A, "a0", 0, 0, 1920, 1080),
            mon(DEV_B, "b0", 1920, 0, 1920, 540),
        ],
        vec![(DEV_B, monitor_info("b0", 0, 0, 1920, 540, true))],
        local_a(),
    )
}

// ------------------------------------------------------------------ acak

/// Pembangkit acak xorshift64 berbenih tetap (tanpa crate).
#[derive(Clone, Debug)]
pub struct XorShift(u64);

impl XorShift {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// Nilai dalam `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        (self.next_u64() >> 11) % n
    }
}

// ------------------------------------------------------------------ keluaran

/// Anggota Broadcast yang masuk (antreannya dipegang rig; lihat [`RouterRig::take_queued`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Joined {
    pub peer: DeviceId,
    pub req: u64,
    pub session: Session,
}

/// Keluaran satu langkah rig. `RouterOut::BroadcastJoined` dipindah ke `joined`
/// karena antreannya (`TargetInput`) tidak dapat disalin dan dimiliki rig.
#[derive(Debug, Default)]
pub struct Outs {
    pub out: Vec<RouterOut>,
    pub joined: Vec<Joined>,
}

impl Outs {
    pub fn is_empty(&self) -> bool {
        self.out.is_empty() && self.joined.is_empty()
    }

    pub fn extend(&mut self, other: Outs) {
        self.out.extend(other.out);
        self.joined.extend(other.joined);
    }

    pub fn requests(&self) -> Vec<(DeviceId, u64, LeasePurpose)> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::RequestLease { peer, req, purpose } => Some((*peer, *req, *purpose)),
                _ => None,
            })
            .collect()
    }

    pub fn sends(&self) -> Vec<(DeviceId, Input)> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::Send { peer, input } | RouterOut::SendEntry { peer, input } => {
                    Some((*peer, *input))
                }
                _ => None,
            })
            .collect()
    }

    pub fn ends(&self) -> Vec<(DeviceId, u64)> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::EndLease { peer, req } => Some((*peer, *req)),
                _ => None,
            })
            .collect()
    }

    pub fn captures(&self) -> Vec<CaptureMode> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::SetCapture(m) => Some(*m),
                _ => None,
            })
            .collect()
    }

    pub fn releases(&self) -> Vec<ReleaseRec> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::Release { activation, at } => Some((*activation, *at)),
                _ => None,
            })
            .collect()
    }

    pub fn focus_changes(&self) -> Vec<FocusView> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::FocusChanged(v) => Some(v.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn unavailable(&self) -> Vec<UnavailableReason> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::Unavailable { reason, .. } => Some(*reason),
                _ => None,
            })
            .collect()
    }

    pub fn barriers(&self) -> Vec<(u32, Vec<Barrier>)> {
        self.out
            .iter()
            .filter_map(|o| match o {
                RouterOut::SetBarriers { rev, barriers } => Some((*rev, barriers.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn joined_peers(&self) -> Vec<DeviceId> {
        self.joined.iter().map(|j| j.peer).collect()
    }

    /// Urutan jenis keluaran (tanpa `BroadcastJoined`), untuk memeriksa urutan.
    pub fn kinds(&self) -> Vec<&'static str> {
        self.out
            .iter()
            .map(|o| match o {
                RouterOut::RequestLease { .. } => "req",
                RouterOut::Send { .. } | RouterOut::SendEntry { .. } => "send",
                RouterOut::EndLease { .. } => "end",
                RouterOut::SetCapture(_) => "cap",
                RouterOut::SetBarriers { .. } => "bar",
                RouterOut::Release { .. } => "rel",
                RouterOut::WarpLocal { .. } => "warp",
                RouterOut::FocusChanged(_) => "focus",
                RouterOut::BroadcastJoined { .. } => "join",
                RouterOut::Unavailable { .. } => "unavail",
            })
            .collect()
    }
}

/// (aktivasi, posisi) dari satu `RouterOut::Release`.
pub type ReleaseRec = (Option<u64>, Option<(i32, i32)>);

// ------------------------------------------------------------------ invarian

#[derive(Clone, Copy, Debug)]
struct LeaseRec {
    peer: DeviceId,
    /// `None` = `req` yang tak pernah diminta router (Granted nyasar).
    purpose: Option<LeasePurpose>,
    granted: bool,
    dead: bool,
}

/// Cacah kejadian, untuk memastikan tes acak benar-benar menjangkau keadaan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub requests: u64,
    pub sends: u64,
    pub joined: u64,
    pub ends: u64,
    /// `SetCapture(Suppress)` dari `Observe`.
    pub entries: u64,
    pub releases: u64,
    /// `Up` di antrean Broadcast tanpa `Down` sebelumnya di antrean yang sama
    /// (anggota yang masuk terlambat); bukan pelanggaran, hanya dicatat.
    pub queue_unpaired_ups: u64,
    /// `Down` ulang (auto-repeat) untuk tuts yang tertahan sejak sebelum masuk
    /// Remote yang sekarang (jalan acak menjangkau kasus A -> B dengan tuts
    /// tertahan).
    pub entry_repeats: u64,
}

/// Pemeriksa invarian router (lihat dokumentasi modul). `note_in` dipanggil
/// untuk tiap `RouterIn` sebelum `handle`, `check_out` untuk tiap `RouterOut`
/// berurutan.
#[derive(Debug, Default)]
pub struct Invariants {
    online: BTreeSet<DeviceId>,
    leases: BTreeMap<u64, LeaseRec>,
    last_req: u64,
    last_rev: u32,
    last_join_lease: u64,
    sent_down: BTreeMap<DeviceId, BTreeSet<Control>>,
    queued_down: BTreeMap<DeviceId, BTreeSet<Control>>,
    entry_held: BTreeSet<Control>,
    /// Tukar Ctrl/Cmd per peer (parameter `PeerOnline` terakhir).
    swap: BTreeMap<DeviceId, bool>,
    suppress: bool,
    pub stats: Stats,
}

/// Pasangan tukar Ctrl/Cmd (HID 0xE0<->0xE3, 0xE4<->0xE7).
pub fn swap_alt(c: Control) -> Control {
    match c {
        Control::Key(0xE0) => Control::Key(0xE3),
        Control::Key(0xE3) => Control::Key(0xE0),
        Control::Key(0xE4) => Control::Key(0xE7),
        Control::Key(0xE7) => Control::Key(0xE4),
        other => other,
    }
}

impl Invariants {
    pub fn new() -> Self {
        Self::default()
    }

    fn alive_focus(&self, peer: &DeviceId) -> bool {
        self.leases.values().any(|l| {
            l.peer == *peer
                && matches!(l.purpose, Some(LeasePurpose::Focus | LeasePurpose::Follow))
                && l.granted
                && !l.dead
        })
    }

    /// Lease `Follow` hidup: kursor milik pemegang, router tidak menempatkannya.
    fn alive_follow(&self, peer: &DeviceId) -> bool {
        self.leases.values().any(|l| {
            l.peer == *peer && l.purpose == Some(LeasePurpose::Follow) && l.granted && !l.dead
        })
    }

    fn drop_session(&mut self, peer: &DeviceId) {
        if !self.alive_focus(peer) {
            self.sent_down.remove(peer);
        }
    }

    /// `req` terbaru milik `peer` yang diminta router dan belum mati; bila
    /// `pending_only`, hanya yang belum `Granted`.
    pub fn newest(&self, peer: &DeviceId, pending_only: bool) -> Option<u64> {
        self.leases
            .iter()
            .rev()
            .find(|(_, l)| {
                l.peer == *peer && l.purpose.is_some() && !l.dead && !(pending_only && l.granted)
            })
            .map(|(req, _)| *req)
    }

    /// Catat masukan ke router (sebelum `handle`).
    pub fn note_in(&mut self, input: &RouterIn) {
        match input {
            RouterIn::PeerOnline { peer, params } => {
                self.online.insert(*peer);
                self.swap.insert(*peer, params.swap_ctrl_cmd);
            }
            RouterIn::PeerOffline { peer } => {
                self.online.remove(peer);
                for l in self.leases.values_mut().filter(|l| l.peer == *peer) {
                    l.dead = true;
                }
                self.sent_down.remove(peer);
            }
            RouterIn::Lease { peer, req, event } => {
                let rec = self.leases.entry(*req).or_insert(LeaseRec {
                    peer: *peer,
                    purpose: None,
                    granted: false,
                    dead: false,
                });
                match event {
                    LeaseEvent::Granted => {
                        if !rec.dead {
                            rec.granted = true;
                        }
                    }
                    LeaseEvent::Denied(_) | LeaseEvent::Ended(_) | LeaseEvent::Expired => {
                        rec.dead = true;
                        let p = rec.peer;
                        self.drop_session(&p);
                    }
                }
            }
            _ => {}
        }
    }

    /// Periksa satu keluaran. `held` = tuts/tombol yang sedang tertahan fisik.
    pub fn check_out(&mut self, out: &RouterOut, held: &BTreeSet<Control>) -> Result<(), String> {
        match out {
            RouterOut::RequestLease { peer, req, purpose } => {
                if *req == 0 {
                    return Err("RequestLease dengan req 0".into());
                }
                if *req <= self.last_req {
                    return Err(format!(
                        "req tidak naik monoton: {req} <= {}",
                        self.last_req
                    ));
                }
                if !self.online.contains(peer) {
                    return Err(format!("RequestLease ke peer offline {peer:?}"));
                }
                self.last_req = *req;
                self.leases.insert(
                    *req,
                    LeaseRec {
                        peer: *peer,
                        purpose: Some(*purpose),
                        granted: false,
                        dead: false,
                    },
                );
                self.stats.requests += 1;
            }
            RouterOut::Send { peer, input } | RouterOut::SendEntry { peer, input } => {
                if !self.online.contains(peer) {
                    return Err(format!("Send ke peer offline {peer:?}"));
                }
                if !self.alive_focus(peer) {
                    return Err(format!(
                        "Send {input:?} ke {peer:?} tanpa lease Focus Granted yang hidup"
                    ));
                }
                if matches!(input, Input::MoveTo { .. }) && self.alive_follow(peer) {
                    return Err(format!("{input:?} ke {peer:?} pada lease Follow"));
                }
                match input {
                    Input::Down(c) => {
                        // Tuts fisik asal `Down` ini (router menukar sesuai parameter peer).
                        let phys = if self.swap.get(peer).copied().unwrap_or(false) {
                            swap_alt(*c)
                        } else {
                            *c
                        };
                        if self.entry_held.contains(&phys) {
                            return Err(format!(
                                "Down baru untuk tuts yang tertahan sejak sebelum masuk: {c:?}"
                            ));
                        }
                        self.sent_down.entry(*peer).or_default().insert(*c);
                    }
                    Input::Up(c) => {
                        let had = self.sent_down.entry(*peer).or_default().remove(c);
                        if !had {
                            return Err(format!("Up {c:?} ke {peer:?} tanpa Down terkirim"));
                        }
                    }
                    _ => {}
                }
                self.stats.sends += 1;
            }
            RouterOut::EndLease { peer, req } => {
                let Some(rec) = self.leases.get_mut(req) else {
                    return Err(format!("EndLease untuk req tak dikenal {req}"));
                };
                if rec.peer != *peer {
                    return Err(format!("EndLease req {req} ke peer yang salah"));
                }
                rec.dead = true;
                self.drop_session(peer);
                self.stats.ends += 1;
            }
            RouterOut::SetCapture(mode) => {
                let enter = *mode == CaptureMode::Suppress && !self.suppress;
                self.suppress = *mode == CaptureMode::Suppress;
                if enter {
                    self.stats.entries += 1;
                    self.entry_held = held.clone();
                    if !held.is_empty() {
                        return Err(format!("masuk Suppress dengan tuts tertahan: {held:?}"));
                    }
                }
            }
            RouterOut::SetBarriers { rev, barriers } => {
                if *rev <= self.last_rev {
                    return Err(format!("rev penghalang tidak naik: {rev}"));
                }
                self.last_rev = *rev;
                let mut ids = BTreeSet::new();
                for b in barriers {
                    if b.id == 0 || !ids.insert(b.id) {
                        return Err(format!("id penghalang tidak sah/ganda: {b:?}"));
                    }
                    if b.x1 != b.x2 && b.y1 != b.y2 {
                        return Err(format!("penghalang tidak sejajar sumbu: {b:?}"));
                    }
                }
            }
            RouterOut::BroadcastJoined {
                peer, req, session, ..
            } => {
                let Some(rec) = self.leases.get(req) else {
                    return Err(format!("BroadcastJoined untuk req tak dikenal {req}"));
                };
                if rec.peer != *peer
                    || !matches!(rec.purpose, Some(LeasePurpose::Broadcast { .. }))
                    || !rec.granted
                    || rec.dead
                {
                    return Err(format!(
                        "BroadcastJoined tanpa Granted yang hidup untuk req {req}: {rec:?}"
                    ));
                }
                if !self.online.contains(peer) {
                    return Err("BroadcastJoined untuk peer offline".into());
                }
                if session.lease == 0 || session.lease <= self.last_join_lease {
                    return Err(format!("lease sesi tidak naik: {session:?}"));
                }
                self.last_join_lease = session.lease;
                self.queued_down.remove(peer);
                self.stats.joined += 1;
            }
            RouterOut::Release { activation, .. } => {
                if activation.is_none() {
                    self.suppress = false;
                }
                self.stats.releases += 1;
            }
            // Tiap masuk Remote (juga A -> B tanpa perubahan capture): yang
            // tertahan fisik saat itu tidak boleh menghasilkan `Down` baru.
            RouterOut::FocusChanged(FocusView::Peer(_)) => self.entry_held = held.clone(),
            RouterOut::FocusChanged(_)
            | RouterOut::WarpLocal { .. }
            | RouterOut::Unavailable { .. } => {}
        }
        Ok(())
    }

    /// Catat input yang diterima antrean Broadcast `peer`.
    pub fn note_queued(&mut self, peer: DeviceId, input: Input) {
        match input {
            Input::Down(c) => {
                self.queued_down.entry(peer).or_default().insert(c);
            }
            Input::Up(c) => {
                let paired = self.queued_down.entry(peer).or_default().remove(&c);
                self.stats.queue_unpaired_ups += u64::from(!paired);
            }
            _ => {}
        }
    }

    /// Tuts dilepas fisik: bukan lagi "tertahan sejak sebelum masuk".
    pub fn note_physical_up(&mut self, c: Control) {
        self.entry_held.remove(&c);
    }
}

// ------------------------------------------------------------------ rig

/// Cara mendeteksi tepi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detect {
    /// Cara (a): `pointer_observe`.
    Observe,
    /// Cara (b): penghalang (Wayland).
    Barriers,
}

impl Detect {
    pub fn caps(self) -> SourceCaps {
        SourceCaps {
            pointer_observe: self == Detect::Observe,
            barriers: self == Detect::Barriers,
        }
    }
}

struct Src {
    _source: ScriptedSource,
    control: Box<dyn CaptureControl>,
    handle: SourceHandle,
    rx: Receiver<Captured>,
}

enum Probe {
    Manual(ManualHeld),
    Source(Box<Src>),
}

fn probe_of(p: &Probe) -> &dyn HeldProbe {
    match p {
        Probe::Manual(m) => m,
        Probe::Source(s) => &s.control,
    }
}

enum Step {
    In(RouterIn),
    Tick,
}

fn trunc(s: String) -> String {
    if s.len() > 150 {
        let mut cut = 150;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}...", &s[..cut])
    } else {
        s
    }
}

/// Harness `Router`: jam manual, `HeldProbe`, model tuts fisik, pemeriksa
/// invarian otomatis di tiap langkah, dan (opsional) `ScriptedSource` yang
/// menerima keluaran `SetCapture`/`SetBarriers`/`Release` seperti engine.
pub struct RouterRig {
    pub router: Router,
    pub clock: ManualClock,
    pub detect: Detect,
    pub inv: Invariants,
    probe: Probe,
    phys: BTreeSet<Control>,
    hidden: BTreeSet<Control>,
    queues: BTreeMap<DeviceId, TargetInput>,
    queued: BTreeMap<DeviceId, Vec<Input>>,
    closed: BTreeSet<DeviceId>,
    rev: u32,
    next_act: u64,
    layout: fn() -> RouterIn,
    trail: VecDeque<String>,
}

impl RouterRig {
    /// Rig dengan `ManualHeld`, tiga perangkat, B dan C online.
    pub fn new(detect: Detect) -> Self {
        Self::with_layout(detect, false, layout_three, &[(DEV_B, 1), (DEV_C, 2)])
    }

    pub fn observe() -> Self {
        Self::new(Detect::Observe)
    }

    pub fn barriers() -> Self {
        Self::new(Detect::Barriers)
    }

    /// Seperti [`RouterRig::new`] tetapi `HeldProbe` dan aplikasi keluaran memakai
    /// `ScriptedSource` (kontrol sungguhan).
    pub fn with_source(detect: Detect) -> Self {
        Self::with_layout(detect, true, layout_three, &[(DEV_B, 1), (DEV_C, 2)])
    }

    /// Tata letak dan peer (dengan `connection`) pilihan sendiri.
    pub fn with_layout(
        detect: Detect,
        source: bool,
        layout: fn() -> RouterIn,
        peers: &[(DeviceId, u64)],
    ) -> Self {
        let probe = if source {
            let (mut s, handle) = ScriptedSource::pair(detect.caps(), vec![]);
            let (tx, rx) = sync_channel(256);
            let control = InputSource::start(&mut s, tx).expect("sumber uji mulai");
            Probe::Source(Box::new(Src {
                _source: s,
                control,
                handle,
                rx,
            }))
        } else {
            Probe::Manual(ManualHeld::new())
        };
        let mut rig = RouterRig {
            router: Router::new(DEV_A, detect.caps()),
            clock: ManualClock::new(),
            detect,
            inv: Invariants::new(),
            probe,
            phys: BTreeSet::new(),
            hidden: BTreeSet::new(),
            queues: BTreeMap::new(),
            queued: BTreeMap::new(),
            closed: BTreeSet::new(),
            rev: 0,
            next_act: 1,
            layout,
            trail: VecDeque::new(),
        };
        rig.router.set_edge_hold(EdgeHold::NONE);
        for (peer, connection) in peers {
            rig.send(RouterIn::PeerOnline {
                peer: *peer,
                params: peer_params(*connection),
            });
        }
        rig.send(layout());
        rig
    }

    // -------------------------------------------------------- inti langkah

    fn note(&mut self, line: String) {
        if self.trail.len() >= 60 {
            self.trail.pop_front();
        }
        self.trail.push_back(line);
    }

    fn fail(&self, msg: &str) -> ! {
        let trail: Vec<&str> = self.trail.iter().map(String::as_str).collect();
        panic!(
            "pelanggaran invarian router: {msg}\n-- jejak terakhir:\n{}",
            trail.join("\n")
        );
    }

    fn held_set(&self) -> BTreeSet<Control> {
        self.phys.union(&self.hidden).copied().collect()
    }

    fn sync_held(&self) {
        let held = !self.phys.is_empty() || !self.hidden.is_empty();
        match &self.probe {
            Probe::Manual(m) => m.set_held(held),
            Probe::Source(s) => s.handle.set_any_held(held),
        }
    }

    fn pump_source(&self, pending: &mut VecDeque<Step>) {
        if let Probe::Source(s) = &self.probe {
            while let Ok(ev) = s.rx.try_recv() {
                pending.push_back(Step::In(RouterIn::Captured(ev)));
            }
        }
    }

    fn apply_to_source(&mut self, out: &RouterOut) -> std::io::Result<()> {
        match (&self.probe, out) {
            (Probe::Source(s), RouterOut::SetCapture(mode)) => s.control.set_mode(*mode)?,
            (Probe::Source(s), RouterOut::SetBarriers { rev, barriers }) => {
                let _ = s.control.set_barriers(*rev, barriers);
            }
            (Probe::Source(s), RouterOut::Release { activation, at }) => {
                let _ = s.control.release(*activation, *at);
            }
            (Probe::Source(s), RouterOut::WarpLocal { x, y }) => s.control.park_cursor(*x, *y)?,
            _ => {}
        }
        if matches!(out, RouterOut::SetCapture(CaptureMode::Suppress)) {
            self.router.capture_confirmed(self.clock.now());
        }
        Ok(())
    }

    fn absorb(&mut self, outs: Vec<RouterOut>, all: &mut Outs, pending: &mut VecDeque<Step>) {
        let mut failed = false;
        for o in outs {
            if failed && o.requires_capture() {
                continue;
            }
            self.note(format!("out {}", trunc(format!("{o:?}"))));
            let held = self.held_set();
            if let Err(msg) = self.inv.check_out(&o, &held) {
                self.fail(&msg);
            }
            if let RouterOut::SetBarriers { rev, .. } = &o {
                self.rev = *rev;
            }
            if self.apply_to_source(&o).is_err() && o.requires_capture() {
                failed = true;
                pending.push_front(Step::In(RouterIn::Captured(Captured::ForceLocal(
                    ForceReason::SecureInput,
                ))));
            }
            match o {
                RouterOut::BroadcastJoined {
                    peer,
                    req,
                    session,
                    queue,
                } => {
                    self.drain_queue(peer);
                    self.queues.insert(peer, queue);
                    self.closed.remove(&peer);
                    all.joined.push(Joined { peer, req, session });
                }
                other => all.out.push(other),
            }
        }
    }

    fn drain_queue(&mut self, peer: DeviceId) {
        let Some(queue) = self.queues.get(&peer) else {
            return;
        };
        let mut got = Vec::new();
        let mut closed = false;
        loop {
            match queue.try_recv() {
                Ok(input) => got.push(input),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        for input in &got {
            self.inv.note_queued(peer, *input);
        }
        self.queued.entry(peer).or_default().extend(got);
        if closed {
            self.closed.insert(peer);
        }
    }

    fn run(&mut self, first: Vec<Step>) -> Outs {
        let mut pending: VecDeque<Step> = first.into();
        let mut all = Outs::default();
        let mut guard = 0;
        self.pump_source(&mut pending);
        while let Some(step) = pending.pop_front() {
            guard += 1;
            assert!(guard <= 200, "rig: umpan balik tak berujung");
            let now = self.clock.now();
            let (out, tick) = match step {
                Step::In(input) => {
                    self.note(format!("in  {}", trunc(format!("{input:?}"))));
                    self.inv.note_in(&input);
                    (self.router.handle(input, now, probe_of(&self.probe)), false)
                }
                Step::Tick => {
                    self.note("tick".to_string());
                    (self.router.tick(now, probe_of(&self.probe)), true)
                }
            };
            self.absorb(out, &mut all, &mut pending);
            if tick {
                if let Some(d) = self.router.next_deadline() {
                    if d <= now {
                        self.fail("next_deadline tidak di masa depan setelah tick");
                    }
                }
            }
            self.pump_source(&mut pending);
        }
        let peers: Vec<DeviceId> = self.queues.keys().copied().collect();
        for peer in peers {
            self.drain_queue(peer);
        }
        self.check_state();
        all
    }

    fn check_state(&self) {
        let focus = self.router.focus();
        let mode = self.router.capture_mode();
        let ok = match focus {
            FocusView::Local => mode == CaptureMode::Observe,
            FocusView::Peer(_) | FocusView::Broadcast { .. } => mode == CaptureMode::Suppress,
        };
        if !ok {
            self.fail(&format!("fokus {focus:?} tidak sesuai capture {mode:?}"));
        }
    }

    // -------------------------------------------------------- pengirim event

    pub fn send(&mut self, input: RouterIn) -> Outs {
        self.run(vec![Step::In(input)])
    }

    /// Proses keluaran yang tertunda dari sumber tanpa masukan baru.
    pub fn settle(&mut self) -> Outs {
        self.run(vec![])
    }

    pub fn now(&self) -> std::time::Instant {
        self.clock.now()
    }

    pub fn advance(&mut self, by: Duration) -> Outs {
        self.clock.advance(by);
        self.run(vec![Step::Tick])
    }

    pub fn advance_ms(&mut self, ms: u64) -> Outs {
        self.advance(Duration::from_millis(ms))
    }

    pub fn captured(&mut self, ev: Captured) -> Outs {
        self.send(RouterIn::Captured(ev))
    }

    pub fn pointer(&mut self, x: i32, y: i32) -> Outs {
        let at = self.now();
        self.captured(Captured::Pointer { x, y, at })
    }

    pub fn input(&mut self, input: Input) -> Outs {
        let at = self.now();
        self.captured(Captured::Input { input, at })
    }

    pub fn motion(&mut self, dx: i32, dy: i32) -> Outs {
        self.input(Input::Motion { dx, dy })
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) -> Outs {
        self.input(Input::Scroll { dx, dy })
    }

    /// Tuts/tombol ditekan (tercatat sebagai tertahan fisik) dan event `Down` terkirim.
    pub fn press(&mut self, c: Control) -> Outs {
        self.phys.insert(c);
        self.sync_held();
        self.input(Input::Down(c))
    }

    /// Tuts/tombol dilepas fisik dan event `Up` terkirim.
    pub fn release(&mut self, c: Control) -> Outs {
        self.phys.remove(&c);
        self.inv.note_physical_up(c);
        self.sync_held();
        self.input(Input::Up(c))
    }

    /// Auto-repeat: `Down` ulang untuk tuts yang masih tertahan fisik.
    pub fn repeat(&mut self, c: Control) -> Outs {
        if matches!(self.router.focus(), FocusView::Peer(_)) && self.inv.entry_held.contains(&c) {
            self.inv.stats.entry_repeats += 1;
        }
        self.input(Input::Down(c))
    }

    /// Tuts tertahan sejak sebelum capture mengamati (tidak ada event `Down`);
    /// hanya `any_held` yang melihatnya.
    pub fn hold_hidden(&mut self, c: Control) {
        self.hidden.insert(c);
        self.sync_held();
    }

    /// Lepas tuts tersembunyi; sumber tetap mengirim event `Up`.
    pub fn release_hidden(&mut self, c: Control) -> Outs {
        self.hidden.remove(&c);
        self.inv.note_physical_up(c);
        self.sync_held();
        self.input(Input::Up(c))
    }

    /// `HeldProbe` mengembalikan `Err` (hanya rig `ManualHeld`).
    pub fn set_probe_error(&mut self, error: bool) {
        match &self.probe {
            Probe::Manual(m) => m.set_error(error),
            Probe::Source(_) => panic!("set_probe_error hanya untuk rig ManualHeld"),
        }
    }

    pub fn held_calls(&self) -> u32 {
        match &self.probe {
            Probe::Manual(m) => m.calls(),
            Probe::Source(_) => 0,
        }
    }

    /// Pegangan `ScriptedSource` (rig bersumber).
    pub fn source(&self) -> &SourceHandle {
        match &self.probe {
            Probe::Source(s) => &s.handle,
            Probe::Manual(_) => panic!("rig tanpa ScriptedSource"),
        }
    }

    /// Kontrol sumber (rig bersumber), mis. untuk pelepasan terlambat.
    pub fn control(&self) -> &dyn CaptureControl {
        match &self.probe {
            Probe::Source(s) => &*s.control,
            Probe::Manual(_) => panic!("rig tanpa ScriptedSource"),
        }
    }

    pub fn online(&mut self, peer: DeviceId, params: PeerParams) -> Outs {
        self.send(RouterIn::PeerOnline { peer, params })
    }

    pub fn offline(&mut self, peer: DeviceId) -> Outs {
        self.send(RouterIn::PeerOffline { peer })
    }

    /// Kirim ulang tata letak awal (juga setelah `Stopped` + start ulang sumber).
    pub fn reapply_layout(&mut self) -> Outs {
        let layout = (self.layout)();
        self.send(layout)
    }

    pub fn focus_cmd(&mut self, target: FocusTarget) -> Outs {
        self.send(RouterIn::Focus(target))
    }

    /// Pointer bersama: ikuti `peer` (`RouterIn::Follow`).
    pub fn follow(&mut self, peer: DeviceId) -> Outs {
        self.send(RouterIn::Follow { peer })
    }

    /// Pointer bersama: pengikut menggerakkan kursor layar ini (`RouterIn::Injected`).
    pub fn injected(&mut self, x: i32, y: i32, dx: i32, dy: i32) -> Outs {
        self.send(RouterIn::Injected { x, y, dx, dy })
    }

    pub fn shared_only(&mut self, on: bool) -> Outs {
        self.send(RouterIn::SharedOnly(on))
    }

    pub fn chord(&mut self) -> Outs {
        self.captured(Captured::Chord(ChordAction::ReturnLocal))
    }

    pub fn force_local(&mut self, reason: ForceReason) -> Outs {
        self.captured(Captured::ForceLocal(reason))
    }

    pub fn stopped(&mut self, reason: StopReason) -> Outs {
        self.captured(Captured::Stopped(reason))
    }

    pub fn broadcast(&mut self, members: &[(DeviceId, u16)], mode: Mode) -> Outs {
        self.send(RouterIn::BroadcastStart {
            members: members.to_vec(),
            mode,
        })
    }

    pub fn broadcast_stop(&mut self) -> Outs {
        self.send(RouterIn::BroadcastStop)
    }

    // -------------------------------------------------------- lease

    pub fn lease(&mut self, peer: DeviceId, req: u64, event: LeaseEvent) -> Outs {
        self.send(RouterIn::Lease { peer, req, event })
    }

    /// `req` terbuka (belum `Granted`, belum mati) terbaru untuk `peer`.
    pub fn pending_req(&self, peer: DeviceId) -> Option<u64> {
        self.inv.newest(&peer, true)
    }

    /// `req` hidup terbaru (Granted atau belum) untuk `peer`.
    pub fn active_req(&self, peer: DeviceId) -> Option<u64> {
        self.inv.newest(&peer, false)
    }

    /// `Granted` untuk `req` terbuka terbaru `peer` (panik bila tidak ada).
    pub fn grant(&mut self, peer: DeviceId) -> Outs {
        let req = self
            .pending_req(peer)
            .unwrap_or_else(|| panic!("tidak ada permintaan lease terbuka untuk {peer:?}"));
        self.lease(peer, req, LeaseEvent::Granted)
    }

    pub fn deny(&mut self, peer: DeviceId, reason: DenyReason) -> Outs {
        let req = self.active_req(peer).expect("tidak ada lease hidup");
        self.lease(peer, req, LeaseEvent::Denied(reason))
    }

    pub fn expire(&mut self, peer: DeviceId) -> Outs {
        let req = self.active_req(peer).expect("tidak ada lease hidup");
        self.lease(peer, req, LeaseEvent::Expired)
    }

    pub fn ended(&mut self, peer: DeviceId, reason: EndReason) -> Outs {
        let req = self.active_req(peer).expect("tidak ada lease hidup");
        self.lease(peer, req, LeaseEvent::Ended(reason))
    }

    // -------------------------------------------------------- melintas

    /// Rev penghalang terakhir yang dipasang router.
    pub fn rev(&self) -> u32 {
        self.rev
    }

    /// Aktivasi penghalang (cara b) pada tepi kanan A, baris tata letak `row`.
    /// Rig bersumber: lewat `ScriptedSource` (`arm_activation` + `fire`).
    pub fn activate(&mut self, activation: u64, row: i32) -> Outs {
        let rev = self.rev;
        self.activate_at(rev, activation, 1, OS_X + 1919, OS_Y + row)
    }

    pub fn activate_at(&mut self, rev: u32, activation: u64, barrier: u32, x: i32, y: i32) -> Outs {
        match &self.probe {
            Probe::Source(s) => {
                s.handle.arm_activation(rev, activation, barrier, x, y);
                s.handle.fire(rev);
                self.settle()
            }
            Probe::Manual(_) => self.captured(Captured::Activated {
                rev,
                activation,
                barrier,
                x,
                y,
            }),
        }
    }

    /// Menekan tepi kanan A pada `row` sesuai cara deteksi: (a) kursor dijauhkan,
    /// ditempelkan ke tepi, lalu gerak keluar; (b) aktivasi baru (id naik).
    pub fn cross_right(&mut self, row: i32) -> Outs {
        match self.detect {
            Detect::Observe => {
                let mut out = self.pointer(OS_X + 1000, OS_Y + row);
                out.extend(self.push_right(row));
                out
            }
            Detect::Barriers => {
                let act = self.next_act;
                self.next_act += 1;
                self.activate(act, row)
            }
        }
    }

    /// Cara (a): kursor menempel di tepi kanan A pada `row` lalu bergerak keluar.
    pub fn push_right(&mut self, row: i32) -> Outs {
        let mut out = self.pointer(OS_X + 1918, OS_Y + row);
        out.extend(self.pointer(OS_X + 1919, OS_Y + row));
        out.extend(self.motion(5, 0));
        out
    }

    /// Dari Local ke Remote(B) pada `row` (kedua cara); mengembalikan `req`.
    pub fn enter_b(&mut self, row: i32) -> u64 {
        let out = self.cross_right(row);
        let req = out
            .requests()
            .first()
            .unwrap_or_else(|| panic!("tidak ada RequestLease: {out:?}"))
            .1;
        self.grant(DEV_B);
        req
    }

    // -------------------------------------------------------- antrean Broadcast

    /// Ambil (dan kosongkan) input yang sudah diterima antrean Broadcast `peer`.
    pub fn take_queued(&mut self, peer: DeviceId) -> Vec<Input> {
        self.drain_queue(peer);
        std::mem::take(self.queued.entry(peer).or_default())
    }

    /// Antrean `peer` sudah tertutup (`Disconnected`) setelah dikuras.
    pub fn queue_closed(&mut self, peer: DeviceId) -> bool {
        self.drain_queue(peer);
        self.closed.contains(&peer)
    }

    // -------------------------------------------------------- acak

    /// Tekan tuts yang belum tertahan (satu tuts tidak bisa tertahan dua kali).
    fn press_new(&mut self, c: Control) {
        if !self.phys.contains(&c) && !self.hidden.contains(&c) {
            self.press(c);
        }
    }

    /// Dari Remote: pindah ke perangkat ketiga sambil menahan tuts; kadang
    /// menuntaskan A -> B (`Ended`, `Granted`) lalu auto-repeat tuts tertahan.
    fn hop_holding(&mut self, rng: &mut XorShift) {
        let FocusView::Peer(p) = self.router.focus() else {
            return;
        };
        let other = if p == DEV_B { DEV_C } else { DEV_B };
        let old = self.active_req(p);
        self.focus_cmd(FocusTarget::Peer(other));
        if rng.below(2) == 0 {
            if let Some(req) = old {
                self.lease(p, req, LeaseEvent::Ended(EndReason::Released));
            }
            if self.pending_req(other).is_some() {
                self.grant(other);
            }
            let held: Vec<Control> = self.phys.iter().copied().collect();
            for c in held {
                self.repeat(c);
            }
        }
    }

    /// Satu langkah acak yang menghormati kontrak engine (lease hanya untuk
    /// `req` yang dikenal, kecuali "nyasar" yang disengaja). Untuk tata letak
    /// `layout_three`.
    pub fn random_step(&mut self, rng: &mut XorShift) {
        let peer = if rng.below(2) == 0 { DEV_B } else { DEV_C };
        match rng.below(30) {
            0 => {
                let (x, y) = (rng.below(1920) as i32, rng.below(1080) as i32);
                self.pointer(OS_X + x, OS_Y + y);
            }
            1..=3 => {
                let row = rng.below(700) as i32;
                // Compositor tidak mengaktifkan lagi selama aktivasi sebelumnya
                // belum dilepas: jangan memicu aktivasi kedua pada sumber bersumber.
                let busy = self.detect == Detect::Barriers
                    && matches!(&self.probe, Probe::Source(s) if s.handle.current_activation().is_some());
                if !busy {
                    self.cross_right(row);
                }
            }
            4..=6 => {
                let span = if rng.below(3) == 0 { 4000 } else { 100 };
                let dx = rng.below(span) as i32 - span as i32 / 2;
                let dy = rng.below(span / 4) as i32 - span as i32 / 8;
                self.motion(dx, dy);
            }
            7 => {
                let keys = [KEY_A, LCTRL, LCMD, BUTTON_1, Control::Key(0xE4)];
                self.press_new(keys[rng.below(5) as usize]);
                if rng.below(2) == 0 {
                    self.hop_holding(rng);
                }
            }
            8 => {
                let c = self
                    .phys
                    .iter()
                    .nth(rng.below(self.phys.len().max(1) as u64) as usize)
                    .copied();
                if let Some(c) = c {
                    if rng.below(2) == 0 {
                        self.repeat(c);
                    } else {
                        self.release(c);
                    }
                }
            }
            9 => {
                if let Some(c) = self.hidden.iter().next().copied() {
                    self.release_hidden(c);
                } else if !self.phys.contains(&KEY_A) {
                    self.hold_hidden(KEY_A);
                }
            }
            10..=14 => {
                if self.pending_req(peer).is_some() {
                    self.grant(peer);
                }
            }
            15 => {
                if self.active_req(peer).is_some() {
                    self.deny(peer, DenyReason::Busy);
                }
            }
            16 => {
                if self.active_req(peer).is_some() {
                    self.expire(peer);
                }
            }
            17 => {
                if self.active_req(peer).is_some() {
                    self.ended(peer, EndReason::Released);
                }
            }
            18 => {
                // Id nyasar unik per peer: pemeriksa mengikat req ke peer pertama
                // yang menyebutnya, dan req sungguhan router jauh lebih kecil.
                let req = 1_000_000 + rng.below(50) * 4 + u64::from(peer[0]);
                let event = match rng.below(3) {
                    0 => LeaseEvent::Granted,
                    1 => LeaseEvent::Expired,
                    _ => LeaseEvent::Ended(EndReason::Locked),
                };
                self.lease(peer, req, event);
            }
            19 | 20 if matches!(self.router.focus(), FocusView::Peer(_)) && rng.below(2) == 0 => {
                let keys = [KEY_A, LCTRL, LCMD, BUTTON_1, Control::Key(0xE4)];
                self.press_new(keys[rng.below(5) as usize]);
                self.hop_holding(rng);
            }
            19 | 20 => {
                let target = match rng.below(4) {
                    0 => FocusTarget::Local,
                    1 | 2 => FocusTarget::Peer(DEV_B),
                    _ => FocusTarget::Peer(DEV_C),
                };
                self.focus_cmd(target);
            }
            21 => {
                match rng.below(6) {
                    0 => self.chord(),
                    1 => self.force_local(ForceReason::Overflow),
                    2 => self.force_local(ForceReason::Watchdog),
                    3 => self.scroll(0, 120),
                    4 => self.force_local(ForceReason::SecureInput),
                    _ => {
                        self.stopped(StopReason::Fatal);
                        // Sumber mati: aktivasi lamanya ikut hilang; sumber hidup lagi
                        // (start ulang) tanpa aktivasi.
                        if let Probe::Source(s) = &self.probe {
                            let _ = s.control.release(None, None);
                        }
                        self.reapply_layout()
                    }
                };
            }
            22 => {
                if rng.below(3) == 0 {
                    self.offline(peer);
                } else {
                    self.online(peer, peer_params(1 + rng.below(3)));
                }
            }
            23 => {
                if rng.below(4) == 0 {
                    self.broadcast_stop();
                } else {
                    let all = [(DEV_B, 0u16), (DEV_C, 1u16)];
                    let n = rng.below(3) as usize;
                    self.broadcast(&all[..n], Mode::Both);
                }
            }
            24 => {
                self.reapply_layout();
            }
            _ => {
                let now = self.clock.now();
                let by = match self.router.next_deadline() {
                    Some(d) if rng.below(3) != 0 => {
                        d.saturating_duration_since(now) + Duration::from_millis(rng.below(3))
                    }
                    _ => Duration::from_millis(1 + rng.below(200)),
                };
                self.advance(by);
            }
        }
    }
}

// ------------------------------------------------------------------ tes

#[cfg(test)]
mod router {
    use super::*;
    use crate::broadcast::Broadcast;
    use crate::layout::normalize;
    use crate::router::{ALL_MONITORS, HELD_POLL};
    use std::num::NonZeroUsize;
    use std::sync::mpsc::TryRecvError;

    const BOTH: [Detect; 2] = [Detect::Observe, Detect::Barriers];

    fn move_to(monitor: u16, x_px: i32, w: u32, y_px: i32, h: u32) -> Input {
        Input::MoveTo {
            monitor,
            x: normalize(x_px, w),
            y: normalize(y_px, h),
        }
    }

    fn all_end_reasons() -> [EndReason; 8] {
        let all = [
            EndReason::Released,
            EndReason::Takeover,
            EndReason::Locked,
            EndReason::Sleep,
            EndReason::MonitorsChanged,
            EndReason::Revoked,
            EndReason::Expired,
            EndReason::Error,
        ];
        // `match` lengkap: varian baru membuat tes ini gagal dikompilasi.
        for r in all {
            match r {
                EndReason::Released
                | EndReason::Takeover
                | EndReason::Locked
                | EndReason::Sleep
                | EndReason::MonitorsChanged
                | EndReason::Revoked
                | EndReason::Expired
                | EndReason::Error => {}
            }
        }
        all
    }

    fn all_force_reasons() -> [ForceReason; 5] {
        let all = [
            ForceReason::SecureInput,
            ForceReason::TapTimeout,
            ForceReason::CompositorReleased,
            ForceReason::Watchdog,
            ForceReason::Overflow,
        ];
        for r in all {
            match r {
                ForceReason::SecureInput
                | ForceReason::TapTimeout
                | ForceReason::CompositorReleased
                | ForceReason::Watchdog
                | ForceReason::Overflow => {}
            }
        }
        all
    }

    fn all_deny_reasons() -> [DenyReason; 5] {
        let all = [
            DenyReason::NoPermission,
            DenyReason::Busy,
            DenyReason::Locked,
            DenyReason::TakenOver,
            DenyReason::Unsupported,
        ];
        for r in all {
            match r {
                DenyReason::NoPermission
                | DenyReason::Busy
                | DenyReason::Locked
                | DenyReason::TakenOver
                | DenyReason::Unsupported => {}
            }
        }
        all
    }

    /// Alasan penolakan fokus manual ke peer yang offline sesudah keluar dari
    /// Remote/Switching. Sumber berpenghalang tidak punya aktivasi lagi (sudah
    /// dilepas), dan router memeriksa aktivasi lebih dulu (desain B.5: fokus manual
    /// tanpa aktivasi aktif tidak tersedia); cara (a) langsung ke `PeerOffline`.
    fn refusal_for_offline_peer(detect: Detect) -> UnavailableReason {
        match detect {
            Detect::Observe => UnavailableReason::PeerOffline,
            Detect::Barriers => UnavailableReason::NoActivation,
        }
    }

    fn assert_local(rig: &RouterRig, what: &str) {
        assert_eq!(rig.router.focus(), FocusView::Local, "{what}");
        assert_eq!(rig.router.capture_mode(), CaptureMode::Observe, "{what}");
    }

    // ------------------------------------------------------------ transisi

    #[test]
    fn local_switching_remote_in_both_detection_modes() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            let out = rig.cross_right(500);
            let req = out.requests();
            assert_eq!(req.len(), 1, "{detect:?}");
            assert_eq!((req[0].0, req[0].2), (DEV_B, LeasePurpose::Focus));
            assert_ne!(req[0].1, 0);
            // Selama Switching: capture tetap Observe, belum ada Send.
            assert!(out.captures().is_empty() && out.sends().is_empty());
            assert_local(&rig, "Switching");
            assert_eq!(rig.router.next_deadline(), Some(rig.now() + GRANT));

            let out = rig.grant(DEV_B);
            assert_eq!(out.captures(), [CaptureMode::Suppress], "{detect:?}");
            assert_eq!(out.focus_changes(), [FocusView::Peer(DEV_B)]);
            assert_eq!(
                out.sends(),
                [(DEV_B, move_to(0, 0, 1920, 500, 1080))],
                "titik masuk di tepi kiri B"
            );
            assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
            assert_eq!(rig.router.next_deadline(), None);

            // Remote -> Local: Send Up, EndLease, Release, FocusChanged.
            rig.press(KEY_A);
            let out = rig.motion(-3, 0);
            assert_eq!(out.sends(), [(DEV_B, Input::Up(KEY_A))]);
            assert_eq!(out.ends(), [(DEV_B, req[0].1)]);
            assert_eq!(out.focus_changes(), [FocusView::Local]);
            assert_eq!(out.kinds(), ["send", "end", "rel", "focus"]);
            match detect {
                Detect::Observe => {
                    assert_eq!(out.releases(), [(None, Some((OS_X + 1919, OS_Y + 500)))]);
                }
                Detect::Barriers => {
                    assert_eq!(out.releases(), [(Some(1), Some((OS_X + 1919, OS_Y + 500)))]);
                }
            }
            assert_local(&rig, "kembali");
        }
    }

    #[test]
    fn switching_deadline_boundary_and_late_granted() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            let req = rig.cross_right(500).requests()[0].1;
            assert!(rig.advance(GRANT - Duration::from_millis(1)).is_empty());
            assert!(rig.router.next_deadline().is_some(), "belum lewat tenggat");
            assert_eq!(rig.router.focus(), FocusView::Local);
            let out = rig.advance_ms(1);
            assert!(out.sends().is_empty());
            assert_eq!(out.ends(), [(DEV_B, req)]);
            assert_eq!(rig.router.next_deadline(), None);
            assert_local(&rig, "setelah tenggat");
            // Granted terlambat: EndLease, tanpa Suppress dan tanpa Send.
            let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
            assert_eq!(out.ends(), [(DEV_B, req)], "{detect:?}");
            assert!(out.captures().is_empty() && out.sends().is_empty());
            assert_local(&rig, "Granted terlambat");
            // Hasil lain untuk req yang sudah mati: tidak berpengaruh.
            assert!(rig.lease(DEV_B, req, LeaseEvent::Expired).is_empty());
            // Lintas baru memakai req baru dan berhasil.
            let again = rig.cross_right(500).requests();
            assert_eq!(again.len(), 1);
            assert!(again[0].1 > req);
            rig.grant(DEV_B);
            assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        }
    }

    #[test]
    fn denied_for_every_reason_returns_local_and_late_granted_is_ended() {
        for detect in BOTH {
            for reason in all_deny_reasons() {
                let mut rig = RouterRig::new(detect);
                let req = rig.cross_right(500).requests()[0].1;
                let out = rig.deny(DEV_B, reason);
                assert!(out.sends().is_empty() && out.ends().is_empty());
                assert_local(&rig, "Denied");
                if detect == Detect::Barriers {
                    assert_eq!(out.releases().len(), 1, "aktivasi dilepas saat ditolak");
                }
                let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
                assert_eq!(out.ends(), [(DEV_B, req)], "{reason:?}");
                assert!(out.captures().is_empty());
                assert_local(&rig, "Granted sesudah Denied");
            }
        }
    }

    #[test]
    fn switching_cancelled_by_expiry_or_offline_is_inert_afterwards() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            rig.cross_right(500);
            let out = rig.expire(DEV_B);
            assert!(out.sends().is_empty());
            assert_local(&rig, "Expired saat Switching");
            // Peer offline saat Switching.
            let mut rig = RouterRig::new(detect);
            let req = rig.cross_right(500).requests()[0].1;
            rig.offline(DEV_B);
            assert_local(&rig, "offline saat Switching");
            let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
            assert!(out.sends().is_empty() && out.captures().is_empty());
            assert_local(&rig, "Granted setelah offline");
            let out = rig.focus_cmd(FocusTarget::Peer(DEV_B));
            assert_eq!(out.unavailable(), [refusal_for_offline_peer(detect)]);
            // Kembali online dengan koneksi baru: lintas berikutnya sah.
            rig.online(DEV_B, peer_params(9));
            let out = rig.cross_right(400);
            assert_eq!(out.requests().len(), 1, "{detect:?}");
        }
    }

    #[test]
    fn remote_leaves_on_every_lease_event_without_send_or_end() {
        let mut events = vec![LeaseEvent::Expired];
        events.extend(all_end_reasons().map(LeaseEvent::Ended));
        events.extend(all_deny_reasons().map(LeaseEvent::Denied));
        for detect in BOTH {
            for event in &events {
                let mut rig = RouterRig::new(detect);
                let req = rig.enter_b(500);
                rig.press(KEY_A);
                let out = rig.lease(DEV_B, req, *event);
                assert!(out.sends().is_empty(), "{event:?}");
                assert!(out.ends().is_empty(), "{event:?}");
                assert_eq!(out.focus_changes(), [FocusView::Local]);
                assert_eq!(out.releases().len(), 1);
                assert_local(&rig, "lease berakhir");
                // Histeresis: menekan tepi lagi tidak langsung meminta.
                if detect == Detect::Observe {
                    assert!(rig.motion(5, 0).requests().is_empty());
                }
            }
        }
    }

    #[test]
    fn peer_offline_in_remote_leaves_without_send_or_end() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            rig.enter_b(500);
            rig.press(LCTRL);
            let out = rig.offline(DEV_B);
            assert!(out.sends().is_empty() && out.ends().is_empty());
            assert_eq!(out.focus_changes(), [FocusView::Local]);
            assert_local(&rig, "offline");
            assert_eq!(
                rig.focus_cmd(FocusTarget::Peer(DEV_B)).unavailable(),
                [refusal_for_offline_peer(detect)]
            );
        }
    }

    // ------------------------------------------------------------ cara (a)

    #[test]
    fn observe_crossing_needs_pointer_at_edge_inside_segment_and_outward_motion() {
        let mut rig = RouterRig::observe();
        // Di tengah monitor, gerak ke kanan: belum melintas.
        rig.pointer(OS_X + 1000, OS_Y + 500);
        assert!(rig.motion(50, 0).requests().is_empty());
        // Di tepi tetapi bergerak ke dalam: tidak melintas. Kursor muncul di tepi
        // tanpa gerak sebelumnya (delta 0), sebab tiba di tepi dari dalam sudah
        // berarti bergerak keluar dan langsung melintas.
        let mut rig = RouterRig::observe();
        assert!(rig.pointer(OS_X + 1919, OS_Y + 500).requests().is_empty());
        assert!(rig.motion(-5, 0).requests().is_empty());
        // Di tepi dan bergerak keluar: melintas.
        assert_eq!(rig.motion(5, 0).requests().len(), 1);
        // Tiba di tepi dari dalam dengan delta keluar: melintas pada event Pointer itu.
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 1000, OS_Y + 500);
        assert!(rig.motion(919, 0).requests().is_empty());
        assert_eq!(rig.pointer(OS_X + 1919, OS_Y + 500).requests().len(), 1);

        // The cursor can also be placed at the edge without any movement.
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 1000, OS_Y + 500);
        assert!(rig.pointer(OS_X + 1919, OS_Y + 500).requests().is_empty());

        // Tepi sebagian: B hanya setinggi 540, jadi baris 800 tidak melintas.
        let mut rig =
            RouterRig::with_layout(Detect::Observe, false, layout_two_short, &[(DEV_B, 1)]);
        assert!(rig.push_right(800).requests().is_empty());
        rig.pointer(OS_X + 1000, OS_Y + 300);
        assert_eq!(rig.push_right(100).requests().len(), 1);
    }

    #[test]
    fn observe_edge_needs_rearming_after_return_and_after_failure() {
        let mut rig = RouterRig::observe();
        rig.enter_b(500);
        rig.motion(-3, 0);
        assert_local(&rig, "kembali");
        assert!(rig.motion(5, 0).requests().is_empty(), "menempel di tepi");
        assert_eq!(
            rig.cross_right(500).requests().len(),
            1,
            "menjauh lalu menekan"
        );
        // Gagal (Denied) juga butuh pengarmingan ulang.
        rig.deny(DEV_B, DenyReason::Busy);
        assert!(rig.motion(5, 0).requests().is_empty());
        assert_eq!(rig.cross_right(500).requests().len(), 1);
    }

    // ------------------------------------------------------------ cara (b)

    #[test]
    fn barriers_are_installed_per_layout_with_rising_rev_and_follow_peers() {
        let mut rig = RouterRig::barriers();
        let first = rig.rev();
        assert!(first >= 1);
        let out = rig.reapply_layout();
        let bars = out.barriers();
        assert_eq!(bars.len(), 1);
        assert!(bars[0].0 > first);
        assert_eq!(bars[0].1.len(), 1, "A hanya punya rute ke B");
        let b = bars[0].1[0];
        // Right barrier at the outer boundary, one past the last visible
        // pixel. Endpoints along the edge remain inclusive.
        assert_eq!((b.x1, b.x2), (OS_X + 1920, OS_X + 1920));
        assert_eq!((b.y1, b.y2), (OS_Y, OS_Y + 1079));
        // B offline: himpunan berubah, rev naik, penghalang kosong; online lagi: kembali.
        let out = rig.offline(DEV_B);
        let off = out.barriers();
        assert_eq!(off.len(), 1);
        assert!(off[0].0 > bars[0].0 && off[0].1.is_empty());
        let out = rig.online(DEV_B, peer_params(3));
        let on = out.barriers();
        assert_eq!(on.len(), 1);
        assert!(on[0].0 > off[0].0 && on[0].1.len() == 1);
    }

    #[test]
    fn barrier_delayed_activation_no_send_before_granted_and_release_carries_it() {
        let mut rig = RouterRig::with_source(Detect::Barriers);
        let rev = rig.rev();
        let (x, y) = (OS_X + 1919, OS_Y + 200);
        // Aktivasi tertunda: terdaftar tetapi belum dikirim compositor.
        rig.source().arm_activation(rev, 5, 1, x, y);
        assert!(rig.settle().is_empty());
        assert_eq!(rig.source().armed_count(), 1);
        assert_local(&rig, "belum ada aktivasi");
        // Compositor mengirimnya.
        assert_eq!(rig.source().fire(rev), 1);
        let out = rig.settle();
        let req = out.requests()[0].1;
        assert!(out.captures().is_empty() && out.sends().is_empty());
        // Selama Switching input tidak dikirim ke siapa pun.
        assert!(rig.press(KEY_A).sends().is_empty());
        assert!(rig.release(KEY_A).sends().is_empty());
        assert!(rig.motion(5, 5).sends().is_empty());
        let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
        assert_eq!(out.captures(), [CaptureMode::Suppress]);
        assert_eq!(out.sends(), [(DEV_B, move_to(0, 0, 1920, 200, 1080))]);
        assert_eq!(rig.source().last_mode(), Some(CaptureMode::Suppress));
        assert_eq!(rig.source().current_activation(), Some(5));
        // Chord: Release membawa aktivasi tersimpan dan diterima sumber.
        let out = rig.chord();
        assert_eq!(out.releases(), [(Some(5), Some((x, y)))]);
        assert_eq!(rig.source().releases(), [(Some(5), Some((x, y)))]);
        assert!(rig.source().ignored_releases().is_empty());
        assert_eq!(rig.source().current_activation(), None);
    }

    #[test]
    fn barrier_old_rev_activation_is_released_not_routed() {
        let mut rig = RouterRig::with_source(Detect::Barriers);
        let old = rig.rev();
        // Aktivasi lama sudah dalam perjalanan ketika tata letak berubah.
        rig.source()
            .arm_activation(old, 10, 1, OS_X + 1919, OS_Y + 200);
        let out = rig.reapply_layout();
        assert!(rig.rev() > old);
        assert!(out.requests().is_empty());
        // Compositor mengirimnya dengan rev lama: dilepas, tidak dirutekan.
        rig.source().fire(old);
        let out = rig.settle();
        assert_eq!(out.releases(), [(Some(10), None)]);
        assert!(out.requests().is_empty());
        assert_eq!(rig.source().releases(), [(Some(10), None)]);
        assert_local(&rig, "rev lama");
        // Id penghalang tak dikenal pada rev sah: juga dilepas.
        let rev = rig.rev();
        let out = rig.activate_at(rev, 11, 9, 0, 0);
        assert_eq!(out.releases(), [(Some(11), None)]);
        assert!(out.requests().is_empty());
        // Aktivasi sah sesudahnya tetap bekerja.
        assert_eq!(rig.activate(12, 100).requests().len(), 1);
    }

    #[test]
    fn two_activations_on_one_rev_late_release_does_not_hit_the_new_one() {
        let mut rig = RouterRig::with_source(Detect::Barriers);
        let pos = (OS_X + 1919, OS_Y + 100);
        let req1 = rig.activate(1, 100).requests()[0].1;
        let out = rig.lease(DEV_B, req1, LeaseEvent::Denied(DenyReason::Busy));
        assert_eq!(out.releases(), [(Some(1), Some(pos))]);
        assert_eq!(rig.source().current_activation(), None);
        // Aktivasi 2 pada rev yang sama.
        let req2 = rig.activate(2, 100).requests()[0].1;
        rig.lease(DEV_B, req2, LeaseEvent::Granted);
        assert_eq!(rig.source().current_activation(), Some(2));
        // Pelepasan 1 yang terlambat tiba di compositor: diabaikan, aktivasi 2 utuh.
        rig.control().release(Some(1), None).unwrap();
        assert_eq!(rig.source().ignored_releases(), [(Some(1), None)]);
        assert_eq!(rig.source().current_activation(), Some(2));
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        // Router sendiri melepas 2.
        let out = rig.chord();
        assert_eq!(out.releases(), [(Some(2), Some(pos))]);
        assert_eq!(rig.source().releases().last(), Some(&(Some(2), Some(pos))));
        // Aktivasi liar saat Remote: dilepas sendiri; duplikat aktivasi aktif diabaikan.
        let req3 = rig.activate(3, 100).requests()[0].1;
        rig.lease(DEV_B, req3, LeaseEvent::Granted);
        let out = rig.activate(4, 100);
        assert_eq!(out.releases(), [(Some(4), None)]);
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
    }

    #[test]
    fn barrier_source_manual_focus_and_broadcast_need_an_activation() {
        let mut rig = RouterRig::barriers();
        let out = rig.focus_cmd(FocusTarget::Peer(DEV_B));
        assert_eq!(out.unavailable(), [UnavailableReason::NoActivation]);
        assert!(out.requests().is_empty());
        let out = rig.broadcast(&[(DEV_B, 0)], Mode::Both);
        assert_eq!(out.unavailable(), [UnavailableReason::NoActivation]);
    }

    #[test]
    fn compositor_released_activation_is_not_released_again() {
        let mut rig = RouterRig::with_source(Detect::Barriers);
        rig.activate(6, 100);
        let req = rig.active_req(DEV_B).unwrap();
        rig.lease(DEV_B, req, LeaseEvent::Granted);
        let out = rig.force_local(ForceReason::CompositorReleased);
        assert_eq!(out.ends(), [(DEV_B, req)]);
        assert!(out.releases().is_empty(), "compositor sudah melepasnya");
        assert_local(&rig, "CompositorReleased");
    }

    // ------------------------------------------------- tuts tertahan saat melintas

    #[test]
    fn ordinary_key_held_physically_defers_crossing_and_up_is_not_forwarded() {
        let mut rig = RouterRig::observe();
        rig.hold_hidden(KEY_A);
        assert!(
            rig.cross_right(500).requests().is_empty(),
            "any_held menahan"
        );
        assert!(rig.held_calls() > 0);
        assert_local(&rig, "ditunda");
        // Probe galat dianggap tertahan.
        rig.release_hidden(KEY_A);
        rig.set_probe_error(true);
        assert!(rig.cross_right(500).requests().is_empty());
        rig.set_probe_error(false);
        let req = rig.cross_right(500).requests()[0].1;
        rig.grant(DEV_B);
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        assert!(req > 0);
        // Up tuts yang Down-nya tak pernah terkirim: tidak dikirim.
        rig.hold_hidden(KEY_A);
        rig.release_hidden(KEY_A);
        // Down/Up setelah masuk dikirim; Down ganda tidak diulang.
        assert_eq!(rig.press(KEY_A).sends(), [(DEV_B, Input::Down(KEY_A))]);
        assert!(rig.input(Input::Down(KEY_A)).sends().is_empty());
        assert_eq!(rig.release(KEY_A).sends(), [(DEV_B, Input::Up(KEY_A))]);
    }

    #[test]
    fn key_held_at_granted_defers_entry_then_enters_when_free_without_new_down() {
        for detect in BOTH {
            let mut rig = RouterRig::with_source(detect);
            let req = rig.cross_right(500).requests()[0].1;
            // Tuts biasa ditahan tanpa terlihat router, lalu Granted tiba.
            rig.hold_hidden(KEY_A);
            let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
            assert!(out.captures().is_empty(), "ditunda, tanpa Suppress");
            assert!(rig.advance_ms(100).captures().is_empty());
            assert_local(&rig, "menunggu");
            assert!(rig.router.next_deadline().unwrap() <= rig.now() + HELD_POLL);
            // Bebas: masuk. Up tuts itu tidak dikirim (tidak ada Down terkirim).
            // (Router juga memeriksa tertahan di setiap event, jadi masuk bisa terjadi
            // pada event Up itu sendiri atau pada tick berikutnya.)
            let mut out = rig.release_hidden(KEY_A);
            out.extend(rig.advance(HELD_POLL));
            assert_eq!(out.captures(), [CaptureMode::Suppress], "{detect:?}");
            assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        }
    }

    #[test]
    fn deferred_granted_that_times_out_ends_the_lease_without_down() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            let req = rig.cross_right(500).requests()[0].1;
            rig.hold_hidden(KEY_A);
            assert!(rig.lease(DEV_B, req, LeaseEvent::Granted).is_empty());
            let out = rig.advance(GRANT);
            assert_eq!(out.ends(), [(DEV_B, req)], "{detect:?}");
            assert!(out.captures().is_empty() && out.sends().is_empty());
            assert_local(&rig, "tenggat saat tertahan");
        }
    }

    #[test]
    fn modifier_pressed_before_crossing_blocks_it_and_during_switching_defers_entry() {
        let mut rig = RouterRig::observe();
        rig.press(LCTRL);
        assert!(
            rig.push_right(500).requests().is_empty(),
            "modifier terlihat menahan"
        );
        rig.release(LCTRL);
        let req = rig.cross_right(500).requests()[0].1;
        // Modifier ditekan selama Switching: entri menunggu sampai dilepas.
        rig.press(LCTRL);
        let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
        assert!(out.captures().is_empty());
        assert!(rig.advance_ms(60).captures().is_empty());
        let out = rig.release(LCTRL);
        let mut entered = out.captures() == [CaptureMode::Suppress];
        entered |= rig.advance(HELD_POLL).captures() == [CaptureMode::Suppress];
        assert!(entered, "masuk setelah modifier dilepas");
        // Down yang tertunda tidak diulang ke B; Up-nya pun tidak dikirim.
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        assert_eq!(rig.press(LCTRL).sends(), [(DEV_B, Input::Down(LCTRL))]);
        assert_eq!(rig.release(LCTRL).sends(), [(DEV_B, Input::Up(LCTRL))]);
    }

    #[test]
    fn barrier_crossing_with_held_keys_defers_then_requests_or_releases_on_timeout() {
        let mut rig = RouterRig::with_source(Detect::Barriers);
        rig.hold_hidden(KEY_A);
        assert!(rig.activate(3, 100).requests().is_empty());
        let mut out = rig.release_hidden(KEY_A);
        out.extend(rig.advance(HELD_POLL));
        assert_eq!(out.requests().len(), 1);

        let mut rig = RouterRig::with_source(Detect::Barriers);
        rig.hold_hidden(KEY_A);
        rig.activate(3, 100);
        let out = rig.advance(GRANT);
        assert_eq!(out.unavailable(), [UnavailableReason::Held]);
        assert_eq!(out.releases(), [(Some(3), Some((OS_X + 1919, OS_Y + 100)))]);
        assert_eq!(rig.source().releases().len(), 1);
        assert!(rig.source().ignored_releases().is_empty());
    }

    #[test]
    fn drag_exception_is_off_by_default_and_only_covers_buttons() {
        let mut rig = RouterRig::observe();
        rig.press(BUTTON_1);
        assert!(rig.push_right(500).requests().is_empty());
        rig.router.set_drag_exception(true);
        // Tombol saja tertahan: pengecualian seret mengizinkan melintas.
        assert_eq!(rig.motion(5, 0).requests().len(), 1);
        // Tuts (bukan tombol) tetap menahan.
        let mut rig = RouterRig::observe();
        rig.router.set_drag_exception(true);
        rig.press(BUTTON_1);
        rig.press(LCTRL);
        assert!(rig.push_right(500).requests().is_empty());
    }

    // ------------------------------------------------------------ A -> B

    #[test]
    fn a_to_b_via_third_ended_released_vs_lease_lifetime_deadline() {
        for detect in BOTH {
            for via_ended in [true, false] {
                let mut rig = RouterRig::new(detect);
                let req_b = rig.enter_b(300);
                rig.press(LCTRL);
                // Ke tepi kanan B (MoveTo), lalu melewatinya: A -> B via perangkat ketiga.
                assert_eq!(rig.motion(1919, 0).sends().len(), 1);
                let out = rig.motion(5, 0);
                assert_eq!(out.sends(), [(DEV_B, Input::Up(LCTRL))], "Up untuk sesi A");
                assert_eq!(out.ends(), [(DEV_B, req_b)]);
                assert!(out.requests().is_empty(), "tunggu Ended dari A");
                assert!(
                    out.focus_changes().is_empty(),
                    "fokus tetap Peer(A) selama jeda"
                );
                assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
                // Capture tetap Suppress; input dibuang selama jeda.
                assert_eq!(rig.router.capture_mode(), CaptureMode::Suppress);
                assert!(rig.press(KEY_A).sends().is_empty());
                assert!(rig.release(KEY_A).sends().is_empty());
                assert!(rig.motion(3, 3).sends().is_empty());
                assert!(rig.scroll(0, 120).sends().is_empty());
                assert_eq!(rig.router.next_deadline(), Some(rig.now() + LIFETIME));

                let req_c = if via_ended {
                    let out = rig.lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released));
                    let rc = out.requests();
                    assert_eq!((rc.len(), rc[0].0), (1, DEV_C), "{detect:?}");
                    rc[0].1
                } else {
                    assert!(rig.advance(LIFETIME - Duration::from_millis(1)).is_empty());
                    let rc = rig.advance_ms(1).requests();
                    assert_eq!((rc.len(), rc[0].0), (1, DEV_C), "{detect:?}");
                    // Ended yang datang terlambat tidak mengganggu.
                    assert!(rig
                        .lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released))
                        .is_empty());
                    rc[0].1
                };
                let out = rig.lease(DEV_C, req_c, LeaseEvent::Granted);
                assert!(out.captures().is_empty(), "sudah Suppress");
                assert_eq!(out.focus_changes(), [FocusView::Peer(DEV_C)]);
                assert_eq!(out.sends(), [(DEV_C, move_to(0, 0, 1280, 300, 720))]);
                // Up/Down untuk C hanya yang terjadi sesudah masuk.
                assert!(
                    rig.release(LCTRL).sends().is_empty(),
                    "Down-nya tak terkirim ke C"
                );
                assert_eq!(rig.press(KEY_A).sends(), [(DEV_C, Input::Down(KEY_A))]);
            }
        }
    }

    #[test]
    fn a_to_b_failures_return_local_and_late_events_are_inert() {
        for detect in BOTH {
            // C menolak.
            let mut rig = RouterRig::new(detect);
            let req_b = rig.enter_b(300);
            rig.motion(1919, 0);
            rig.motion(5, 0);
            let rc = rig
                .lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released))
                .requests();
            let out = rig.deny(DEV_C, DenyReason::Busy);
            assert!(out.sends().is_empty());
            assert!(out.captures().is_empty());
            assert_eq!(out.releases().len(), 1, "{detect:?}");
            assert_local(&rig, "C menolak");
            assert_eq!(
                rig.lease(DEV_C, rc[0].1, LeaseEvent::Granted).ends(),
                [(DEV_C, rc[0].1)]
            );

            // Granted C tidak tiba: tenggat lalu Local; Granted terlambat diakhiri.
            let mut rig = RouterRig::new(detect);
            let req_b = rig.enter_b(300);
            rig.motion(1919, 0);
            rig.motion(5, 0);
            let rc = rig.advance(LIFETIME).requests();
            assert_eq!(rc.len(), 1);
            let out = rig.advance(GRANT);
            assert_eq!(out.releases().len(), 1);
            assert_local(&rig, "tenggat C");
            assert_eq!(
                rig.lease(DEV_C, rc[0].1, LeaseEvent::Granted).ends(),
                [(DEV_C, rc[0].1)]
            );
            assert!(rig.lease(DEV_B, req_b, LeaseEvent::Expired).is_empty());
        }
    }

    // ------------------------------------------------------------ keluar paksa

    #[test]
    fn force_local_for_every_reason_in_remote_switching_and_the_a_to_b_gap() {
        for detect in BOTH {
            for reason in all_force_reasons() {
                // Remote: Up, EndLease, Local.
                let mut rig = RouterRig::new(detect);
                let req = rig.enter_b(500);
                rig.press(KEY_A);
                let out = rig.force_local(reason);
                assert_eq!(out.sends(), [(DEV_B, Input::Up(KEY_A))], "{reason:?}");
                assert_eq!(out.ends(), [(DEV_B, req)], "{reason:?}");
                assert_eq!(out.focus_changes(), [FocusView::Local]);
                assert_local(&rig, "ForceLocal Remote");
                assert!(rig.motion(1, 0).sends().is_empty());

                // Switching: dibatalkan; Granted terlambat diakhiri tanpa Suppress.
                let mut rig = RouterRig::new(detect);
                let req = rig.cross_right(500).requests()[0].1;
                rig.force_local(reason);
                assert_local(&rig, "ForceLocal Switching");
                let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
                assert_eq!(out.ends(), [(DEV_B, req)], "{reason:?}");
                assert!(out.captures().is_empty(), "{reason:?}");

                // Jeda A -> B: A sudah diakhiri; C tidak boleh diminta sesudahnya.
                let mut rig = RouterRig::new(detect);
                let req_b = rig.enter_b(300);
                rig.motion(1919, 0);
                assert_eq!(rig.motion(5, 0).ends(), [(DEV_B, req_b)]);
                let out = rig.force_local(reason);
                assert!(
                    out.ends().is_empty() && out.sends().is_empty(),
                    "{reason:?}"
                );
                assert_local(&rig, "ForceLocal jeda");
                assert!(
                    rig.advance(LIFETIME * 2).requests().is_empty(),
                    "{reason:?}"
                );
                assert!(rig
                    .lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released))
                    .requests()
                    .is_empty());
            }
        }
    }

    #[test]
    fn force_local_overflow_in_broadcast_and_secure_input_rejection_from_source() {
        // Overflow dalam Broadcast: Up lalu EndLease semua anggota.
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 500, OS_Y + 400);
        rig.broadcast(&[(DEV_B, 0), (DEV_C, 0)], Mode::Both);
        rig.grant(DEV_B);
        rig.grant(DEV_C);
        rig.press(LCTRL);
        let out = rig.force_local(ForceReason::Overflow);
        assert_eq!(out.ends().len(), 2);
        assert_eq!(out.releases().len(), 1);
        assert_local(&rig, "Overflow Broadcast");
        let queued = rig.take_queued(DEV_B);
        assert_eq!(queued, [Input::Down(LCTRL), Input::Up(LCTRL)]);
        assert!(rig.queue_closed(DEV_B));

        // Sumber menolak Suppress (SecureInput): engine melapor ForceLocal.
        for detect in BOTH {
            let mut rig = RouterRig::with_source(detect);
            rig.source().reject_suppress(true);
            let req = rig.cross_right(500).requests()[0].1;
            let out = rig.grant(DEV_B);
            assert!(out.sends().is_empty());
            assert!(out.ends().contains(&(DEV_B, req)), "{detect:?}");
            assert_local(&rig, "Suppress ditolak");
            rig.source().reject_suppress(false);
        }
    }

    #[test]
    fn chord_returns_local_from_remote_switching_and_a_to_b_gap() {
        for detect in BOTH {
            // Remote dengan tuts dan tombol terkirim.
            let mut rig = RouterRig::new(detect);
            let req = rig.enter_b(500);
            rig.press(LCTRL);
            rig.press(BUTTON_1);
            let out = rig.chord();
            let s = out.sends();
            assert_eq!(s.len(), 2);
            assert!(s.contains(&(DEV_B, Input::Up(LCTRL))));
            assert!(s.contains(&(DEV_B, Input::Up(BUTTON_1))));
            assert_eq!(out.ends(), [(DEV_B, req)]);
            assert_eq!(out.focus_changes(), [FocusView::Local]);
            let at = (OS_X + 1919, OS_Y + 500);
            match detect {
                Detect::Observe => assert_eq!(out.releases(), [(None, Some(at))]),
                Detect::Barriers => assert_eq!(out.releases(), [(Some(1), Some(at))]),
            }
            assert!(rig.release(LCTRL).sends().is_empty());

            // Switching: dibatalkan.
            let mut rig = RouterRig::new(detect);
            let req = rig.cross_right(500).requests()[0].1;
            rig.chord();
            assert_local(&rig, "chord Switching");
            assert_eq!(
                rig.lease(DEV_B, req, LeaseEvent::Granted).ends(),
                [(DEV_B, req)]
            );

            // Local: tidak ada yang berubah.
            let mut rig = RouterRig::new(detect);
            assert!(rig.chord().sends().is_empty());
            assert_local(&rig, "chord Local");

            // Jeda A -> B.
            let mut rig = RouterRig::new(detect);
            rig.enter_b(300);
            rig.motion(1919, 0);
            rig.motion(5, 0);
            rig.chord();
            assert_local(&rig, "chord jeda");
            assert!(rig.advance(LIFETIME * 2).requests().is_empty());
        }
    }

    #[test]
    fn stopped_source_ends_leases_without_touching_capture_then_restarts() {
        for reason in [StopReason::PermissionLost, StopReason::Fatal] {
            let mut rig = RouterRig::observe();
            let req = rig.enter_b(500);
            rig.press(KEY_A);
            let out = rig.stopped(reason);
            assert_eq!(out.sends(), [(DEV_B, Input::Up(KEY_A))]);
            assert_eq!(out.ends(), [(DEV_B, req)]);
            assert!(
                out.captures().is_empty() && out.releases().is_empty(),
                "{reason:?}"
            );
            assert_eq!(rig.router.focus(), FocusView::Local);
            // Start ulang: tuts dilepas (jika tidak, `any_held` menahan lintas),
            // tata letak dikirim lagi, lintas bekerja kembali.
            rig.release(KEY_A);
            rig.reapply_layout();
            rig.motion(-1, 0);
            assert_eq!(rig.cross_right(500).requests().len(), 1);
        }
        // Dalam Broadcast: semua lease diakhiri.
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 500, OS_Y + 400);
        rig.broadcast(&[(DEV_B, 0), (DEV_C, 0)], Mode::Keyboard);
        rig.grant(DEV_B);
        rig.grant(DEV_C);
        let out = rig.stopped(StopReason::Fatal);
        assert_eq!(out.ends().len(), 2);
        assert!(out.captures().is_empty());
        assert_eq!(rig.router.focus(), FocusView::Local);
    }

    #[test]
    fn stray_lease_results_follow_rule_one() {
        let mut rig = RouterRig::observe();
        // Granted untuk req yang tak ada: EndLease; hasil lain diam.
        assert_eq!(
            rig.lease(DEV_B, 77, LeaseEvent::Granted).ends(),
            [(DEV_B, 77)]
        );
        assert!(rig.lease(DEV_B, 77, LeaseEvent::Expired).is_empty());
        let req = rig.enter_b(500);
        assert_eq!(
            rig.lease(DEV_B, req + 1000, LeaseEvent::Granted).ends(),
            [(DEV_B, req + 1000)]
        );
        assert_eq!(
            rig.router.focus(),
            FocusView::Peer(DEV_B),
            "Remote tidak terganggu"
        );
    }

    // ------------------------------------------------------------ Ctrl/Cmd

    #[test]
    fn ws4_focus_freezes_swap_until_last_modifier_up() {
        let mut rig = RouterRig::observe();
        rig.enter_b(300);
        let cmd = Control::Key(0xe3);
        rig.press(LCTRL);
        let mut p = peer_params(1);
        p.swap_ctrl_cmd = true;
        rig.online(DEV_B, p);
        assert_eq!(rig.press(cmd).sends(), [(DEV_B, Input::Down(cmd))]);
        assert_eq!(rig.release(LCTRL).sends(), [(DEV_B, Input::Up(LCTRL))]);
        assert_eq!(rig.press(KEY_A).sends(), [(DEV_B, Input::Down(KEY_A))]);
        rig.release(KEY_A);
        assert_eq!(rig.release(cmd).sends(), [(DEV_B, Input::Up(cmd))]);
        assert_eq!(rig.press(cmd).sends(), [(DEV_B, Input::Down(LCTRL))]);
    }

    #[test]
    fn ws4_broadcast_chords_belong_to_each_member() {
        let mut rig = RouterRig::observe();
        let mut p = peer_params(2);
        p.swap_ctrl_cmd = true;
        rig.online(DEV_C, p);
        bcast(&mut rig);
        rig.grant(DEV_B);
        rig.press(LCTRL);
        rig.grant(DEV_C);
        let cmd = Control::Key(0xe3);
        p.swap_ctrl_cmd = false;
        rig.online(DEV_C, p);
        rig.repeat(LCTRL);
        assert_eq!(rig.take_queued(DEV_C), []);
        rig.press(cmd);
        rig.release(LCTRL);
        rig.press(KEY_A);
        rig.release(KEY_A);
        rig.release(cmd);
        assert_eq!(
            rig.take_queued(DEV_B),
            [
                Input::Down(LCTRL),
                Input::Down(LCTRL),
                Input::Down(cmd),
                Input::Up(LCTRL),
                Input::Down(KEY_A),
                Input::Up(KEY_A),
                Input::Up(cmd)
            ]
        );
        assert_eq!(
            rig.take_queued(DEV_C),
            [
                Input::Down(LCTRL),
                Input::Down(KEY_A),
                Input::Up(KEY_A),
                Input::Up(LCTRL)
            ]
        );
        rig.press(cmd);
        assert_eq!(rig.take_queued(DEV_C), [Input::Down(cmd)]);
    }

    #[test]
    fn swap_ctrl_cmd_is_per_destination_and_up_matches_down() {
        let mut rig = RouterRig::observe();
        let mut swap = peer_params(1);
        swap.swap_ctrl_cmd = true;
        rig.online(DEV_B, swap);
        // C tidak menukar.
        let req_b = rig.enter_b(300);
        assert_eq!(
            rig.press(Control::Key(0xE0)).sends(),
            [(DEV_B, Input::Down(Control::Key(0xE3)))]
        );
        assert_eq!(
            rig.press(Control::Key(0xE7)).sends(),
            [(DEV_B, Input::Down(Control::Key(0xE4)))]
        );
        assert_eq!(
            rig.press(BUTTON_1).sends(),
            [(DEV_B, Input::Down(BUTTON_1))]
        );
        // Opsi berubah di tengah: Up memakai usage yang sama dengan Down terkirim.
        rig.online(DEV_B, peer_params(1));
        assert_eq!(
            rig.release(Control::Key(0xE0)).sends(),
            [(DEV_B, Input::Up(Control::Key(0xE3)))]
        );
        // A -> C: lepas semua milik sesi B lebih dulu.
        rig.release(BUTTON_1);
        rig.motion(1919, 0);
        let out = rig.motion(5, 0);
        assert_eq!(out.ends(), [(DEV_B, req_b)]);
        assert!(out
            .sends()
            .contains(&(DEV_B, Input::Up(Control::Key(0xE4)))));
        rig.lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released));
        rig.grant(DEV_C);
        // Tujuan C tanpa tukar: usage apa adanya (0xE0 tertahan fisik sejak sesi B
        // tidak dikirim karena Down-nya tak terkirim ke C).
        assert_eq!(
            rig.press(Control::Key(0xE4)).sends(),
            [(DEV_C, Input::Down(Control::Key(0xE4)))]
        );
        assert_eq!(
            rig.release(Control::Key(0xE4)).sends(),
            [(DEV_C, Input::Up(Control::Key(0xE4)))]
        );
        // Tukar tidak berlaku pada tombol dan tuts lain; C tukar saat opsinya menyala.
        let mut swap_c = peer_params(2);
        swap_c.swap_ctrl_cmd = true;
        rig.online(DEV_C, swap_c);
        assert_eq!(
            rig.press(Control::Key(0xE3)).sends(),
            [(DEV_C, Input::Down(Control::Key(0xE0)))]
        );
        assert_eq!(
            rig.release(Control::Key(0xE3)).sends(),
            [(DEV_C, Input::Up(Control::Key(0xE0)))]
        );
    }

    // ------------------------------------------------------------ fokus manual

    #[test]
    fn manual_focus_on_observe_source_and_back() {
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 700, OS_Y + 300);
        let out = rig.focus_cmd(FocusTarget::Peer(DEV_B));
        assert_eq!(out.requests().len(), 1);
        let out = rig.grant(DEV_B);
        // Tengah monitor B.
        assert_eq!(out.sends(), [(DEV_B, move_to(0, 960, 1920, 540, 1080))]);
        // Fokus lain saat Remote: A -> C manual.
        let req_b = rig.active_req(DEV_B).unwrap();
        let out = rig.focus_cmd(FocusTarget::Peer(DEV_C));
        assert_eq!(out.ends(), [(DEV_B, req_b)]);
        let out = rig.advance(LIFETIME);
        assert_eq!(out.requests()[0].0, DEV_C);
        rig.grant(DEV_C);
        // Fokus ke Local kembali ke posisi berangkat.
        let req_c = rig.active_req(DEV_C).unwrap();
        let out = rig.focus_cmd(FocusTarget::Local);
        assert_eq!(out.ends(), [(DEV_C, req_c)]);
        assert_eq!(out.releases(), [(None, Some((OS_X + 700, OS_Y + 300)))]);
        assert_local(&rig, "fokus Local");
    }

    #[test]
    fn manual_focus_waits_for_held_gives_up_and_busy_is_refused() {
        let mut rig = RouterRig::observe();
        rig.hold_hidden(KEY_A);
        assert!(rig
            .focus_cmd(FocusTarget::Peer(DEV_B))
            .requests()
            .is_empty());
        assert!(rig.advance_ms(100).is_empty());
        let mut out = rig.release_hidden(KEY_A);
        out.extend(rig.advance(HELD_POLL));
        assert_eq!(out.requests().len(), 1);
        // Pindah fokus saat Switching: ditolak.
        let out = rig.focus_cmd(FocusTarget::Peer(DEV_C));
        assert_eq!(out.unavailable(), [UnavailableReason::Busy]);

        let mut rig = RouterRig::observe();
        rig.hold_hidden(KEY_A);
        rig.focus_cmd(FocusTarget::Peer(DEV_B));
        let out = rig.advance(GRANT);
        assert_eq!(out.unavailable(), [UnavailableReason::Held]);
        assert_local(&rig, "menyerah");
    }

    // ------------------------------------------------------------ Remote

    #[test]
    fn virtual_cursor_is_clamped_and_move_to_vs_motion() {
        let mut rig = RouterRig::observe();
        rig.enter_b(1000);
        // Bawah B tidak punya rute: jepit pada baris terakhir.
        let out = rig.motion(0, 5000);
        assert_eq!(
            out.sends(),
            [(
                DEV_B,
                Input::MoveTo {
                    monitor: 0,
                    x: 0,
                    y: 65535
                }
            )]
        );
        assert!(rig.motion(0, 10).sends().is_empty(), "terjepit");
        let out = rig.motion(100, -1079);
        assert_eq!(out.sends(), [(DEV_B, move_to(0, 100, 1920, 0, 1080))]);
        // Tujuan tanpa POINTER_ABSOLUTE: Motion efektif (sudah dijepit).
        let mut p = peer_params(1);
        p.pointer_absolute = false;
        rig.online(DEV_B, p);
        assert_eq!(
            rig.motion(10, -50).sends(),
            [(DEV_B, Input::Motion { dx: 10, dy: 0 })]
        );
        assert_eq!(
            rig.scroll(0, 120).sends(),
            [(DEV_B, Input::Scroll { dx: 0, dy: 120 })]
        );
    }

    // ------------------------------------------------------------ Broadcast

    fn bcast(rig: &mut RouterRig) -> (u64, u64) {
        rig.pointer(OS_X + 500, OS_Y + 400);
        let out = rig.broadcast(&[(DEV_B, 3), (DEV_C, 7)], Mode::Both);
        let rc = out.requests();
        assert_eq!(rc.len(), 2);
        assert_eq!(rc[0].2, LeasePurpose::Broadcast { monitor: 3 });
        assert_eq!(rc[1].2, LeasePurpose::Broadcast { monitor: 7 });
        assert!(out.captures().is_empty());
        (rc[0].1, rc[1].1)
    }

    #[test]
    fn broadcast_members_join_per_granted_and_pointer_uses_all_monitors() {
        let mut rig = RouterRig::observe();
        let (rb, rc) = bcast(&mut rig);
        let out = rig.grant(DEV_B);
        assert_eq!(out.joined_peers(), [DEV_B]);
        assert_eq!(
            out.joined[0].session,
            Session {
                connection: 1,
                lease: 1
            }
        );
        assert_eq!(out.joined[0].req, rb);
        assert_eq!(out.captures(), [CaptureMode::Suppress]);
        assert_eq!(
            out.focus_changes(),
            [FocusView::Broadcast {
                members: vec![DEV_B]
            }]
        );
        // Anggota kedua: tanpa Suppress ulang.
        let out = rig.grant(DEV_C);
        assert_eq!(out.joined_peers(), [DEV_C]);
        assert_eq!(out.joined[0].req, rc);
        assert!(out.captures().is_empty());
        assert_eq!(
            out.focus_changes(),
            [FocusView::Broadcast {
                members: vec![DEV_B, DEV_C]
            }]
        );
        // Tidak ada Send: semuanya lewat antrean.
        assert!(rig.motion(10, 0).sends().is_empty());
        let expected = Input::MoveTo {
            monitor: ALL_MONITORS,
            x: normalize(510, 1920),
            y: normalize(400, 1080),
        };
        assert_eq!(rig.take_queued(DEV_B), [expected]);
        assert_eq!(rig.take_queued(DEV_C), [expected]);
        rig.press(KEY_A);
        rig.release(KEY_A);
        assert_eq!(
            rig.take_queued(DEV_C),
            [Input::Down(KEY_A), Input::Up(KEY_A)]
        );
        assert_eq!(rig.inv.stats.queue_unpaired_ups, 0);
    }

    #[test]
    fn broadcast_keyboard_mode_does_not_queue_pointer_input() {
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 500, OS_Y + 400);
        let rc = rig.broadcast(&[(DEV_B, 0)], Mode::Keyboard).requests();
        rig.lease(DEV_B, rc[0].1, LeaseEvent::Granted);
        rig.motion(5, 5);
        rig.press(BUTTON_1);
        rig.press(KEY_A);
        assert_eq!(rig.take_queued(DEV_B), [Input::Down(KEY_A)]);
    }

    #[test]
    fn broadcast_member_lost_by_any_cause_does_not_stall_the_others() {
        for cause in 0..4 {
            let mut rig = RouterRig::observe();
            bcast(&mut rig);
            rig.grant(DEV_B);
            rig.grant(DEV_C);
            let out = match cause {
                0 => rig.expire(DEV_C),
                1 => rig.ended(DEV_C, EndReason::Locked),
                2 => rig.deny(DEV_C, DenyReason::TakenOver),
                _ => rig.offline(DEV_C),
            };
            assert!(out.ends().is_empty(), "lease sudah mati ({cause})");
            assert_eq!(
                out.focus_changes(),
                [FocusView::Broadcast {
                    members: vec![DEV_B]
                }]
            );
            assert_eq!(rig.router.capture_mode(), CaptureMode::Suppress);
            rig.press(KEY_A);
            assert_eq!(rig.take_queued(DEV_B), [Input::Down(KEY_A)]);
            // Anggota terakhir habis: kembali Local, antrean tertutup.
            rig.expire(DEV_B);
            assert_local(&rig, "anggota habis");
            assert!(rig.queue_closed(DEV_B));
        }
    }

    #[test]
    fn broadcast_unanswered_member_times_out_and_denied_member_does_not_block() {
        let mut rig = RouterRig::observe();
        let (_, rc) = bcast(&mut rig);
        rig.grant(DEV_B);
        assert_eq!(rig.router.next_deadline(), Some(rig.now() + GRANT));
        rig.advance(GRANT);
        assert_eq!(
            rig.router.focus(),
            FocusView::Broadcast {
                members: vec![DEV_B]
            }
        );
        // C terlambat: EndLease, tidak masuk.
        let out = rig.lease(DEV_C, rc, LeaseEvent::Granted);
        assert_eq!(out.ends(), [(DEV_C, rc)]);
        assert!(out.joined.is_empty());

        let mut rig = RouterRig::observe();
        bcast(&mut rig);
        rig.deny(DEV_B, DenyReason::Busy);
        let out = rig.grant(DEV_C);
        assert_eq!(out.joined_peers(), [DEV_C]);
        assert_eq!(out.captures(), [CaptureMode::Suppress]);
    }

    #[test]
    fn broadcast_with_all_members_denied_or_expired_stays_local() {
        let mut rig = RouterRig::observe();
        bcast(&mut rig);
        rig.deny(DEV_B, DenyReason::Busy);
        let out = rig.deny(DEV_C, DenyReason::NoPermission);
        assert!(out.captures().is_empty());
        assert_local(&rig, "semua ditolak");
        // Broadcast baru dapat dimulai lagi.
        assert_eq!(
            rig.broadcast(&[(DEV_B, 0)], Mode::Keyboard)
                .requests()
                .len(),
            1
        );
        // Tidak ada yang menjawab sampai tenggat: kembali Local.
        rig.advance(GRANT);
        assert_local(&rig, "tenggat tanpa anggota");
    }

    #[test]
    fn returning_member_does_not_rejoin_automatically() {
        let mut rig = RouterRig::observe();
        bcast(&mut rig);
        rig.grant(DEV_B);
        rig.grant(DEV_C);
        let out = rig.offline(DEV_C);
        assert!(out.ends().is_empty() && out.requests().is_empty());
        let out = rig.online(DEV_C, peer_params(5));
        assert!(out.requests().is_empty() && out.joined.is_empty());
        assert_eq!(
            rig.router.focus(),
            FocusView::Broadcast {
                members: vec![DEV_B]
            }
        );
        assert!(rig.advance(LIFETIME).requests().is_empty());
    }

    #[test]
    fn broadcast_reselection_many_times_on_one_connection_is_accepted() {
        // (1) mulai-berhenti berulang.
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 500, OS_Y + 400);
        let mut last = 0;
        for round in 0..6 {
            let req = rig.broadcast(&[(DEV_B, 0)], Mode::Both).requests()[0].1;
            let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
            assert_eq!(out.joined.len(), 1, "putaran {round}: harus masuk");
            let session = out.joined[0].session;
            assert_eq!(session.connection, 1);
            assert!(session.lease > last, "grant counter naik");
            last = session.lease;
            let out = rig.broadcast(&[], Mode::Both);
            assert_eq!(out.ends(), [(DEV_B, req)], "putaran {round}");
            assert_local(&rig, "berhenti");
        }
        // (2) pemilihan ulang pada kelompok yang berjalan (monitor B berganti).
        let mut rig = RouterRig::observe();
        let (rb, _) = bcast(&mut rig);
        rig.grant(DEV_B);
        assert!(rig
            .broadcast(&[(DEV_B, 3), (DEV_C, 7)], Mode::Both)
            .is_empty());
        let (mut req, mut last) = (rb, 1);
        for round in 0..6u16 {
            let out = rig.broadcast(&[(DEV_B, 10 + round), (DEV_C, 7)], Mode::Keyboard);
            assert_eq!(out.ends(), [(DEV_B, req)], "putaran {round}");
            let rc = out.requests();
            assert_eq!(rc.len(), 1);
            assert_eq!(
                rc[0].2,
                LeasePurpose::Broadcast {
                    monitor: 10 + round
                }
            );
            req = rc[0].1;
            let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
            assert_eq!(out.joined.len(), 1, "putaran {round}: masuk lagi");
            assert_eq!(out.joined[0].session.connection, 1);
            assert!(out.joined[0].session.lease > last);
            last = out.joined[0].session.lease;
        }
        assert_eq!(
            rig.router.focus(),
            FocusView::Broadcast {
                members: vec![DEV_B]
            }
        );
    }

    #[test]
    fn broadcast_select_accepts_rising_grants_and_rejects_replays() {
        let mut b = Broadcast::new(Mode::Both, NonZeroUsize::new(8).unwrap()).unwrap();
        let mut old: Option<TargetInput> = None;
        for lease in 1..=8u64 {
            let q = b
                .select(
                    DEV_B,
                    Session {
                        connection: 1,
                        lease,
                    },
                    true,
                )
                .unwrap_or_else(|| panic!("lease {lease} harus diterima"));
            if let Some(prev) = old.replace(q) {
                assert_eq!(
                    prev.try_recv(),
                    Err(TryRecvError::Disconnected),
                    "lama dibatalkan"
                );
            }
        }
        assert!(b
            .select(
                DEV_B,
                Session {
                    connection: 1,
                    lease: 8
                },
                true
            )
            .is_none());
        assert!(b
            .select(
                DEV_B,
                Session {
                    connection: 1,
                    lease: 3
                },
                true
            )
            .is_none());
        assert!(b
            .select(
                DEV_B,
                Session {
                    connection: 1,
                    lease: 0
                },
                true
            )
            .is_none());
        assert!(b
            .select(
                DEV_C,
                Session {
                    connection: 1,
                    lease: 1
                },
                false
            )
            .is_none());
        // Koneksi baru boleh mulai dari lease kecil lagi.
        let q = b
            .select(
                DEV_B,
                Session {
                    connection: 2,
                    lease: 1,
                },
                true,
            )
            .expect("koneksi baru");
        assert!(b.dispatch(Input::Down(KEY_A)).is_empty());
        assert_eq!(q.try_recv(), Ok(Input::Down(KEY_A)));
    }

    #[test]
    fn broadcast_chord_releases_modifiers_then_ends_every_lease() {
        let mut rig = RouterRig::observe();
        let (rb, rc) = bcast(&mut rig);
        rig.grant(DEV_B);
        rig.grant(DEV_C);
        rig.press(LCTRL);
        assert_eq!(rig.take_queued(DEV_B), [Input::Down(LCTRL)]);
        let out = rig.chord();
        let e = out.ends();
        assert_eq!(e.len(), 2);
        assert!(e.contains(&(DEV_B, rb)) && e.contains(&(DEV_C, rc)));
        assert_eq!(out.releases().len(), 1);
        assert_eq!(out.focus_changes(), [FocusView::Local]);
        // Up sampai ke antrean (pekerja menguras), lalu antrean tertutup.
        assert_eq!(rig.take_queued(DEV_B), [Input::Up(LCTRL)]);
        assert!(rig.queue_closed(DEV_B));
    }

    /// Remote(B) lalu `BroadcastStart{B, C}`: lepas tuts di B, `EndLease` B,
    /// tunggu `Ended`/masa lease, baru `RequestLease` Broadcast.
    fn start_broadcast_from_remote(rig: &mut RouterRig, req_b: u64) -> Outs {
        rig.press(LCTRL);
        let out = rig.broadcast(&[(DEV_B, 3), (DEV_C, 7)], Mode::Both);
        assert_eq!(out.sends(), [(DEV_B, Input::Up(LCTRL))]);
        assert_eq!(out.ends(), [(DEV_B, req_b)]);
        assert!(out.requests().is_empty(), "tunggu Ended dari A");
        assert!(out.unavailable().is_empty());
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        assert_eq!(rig.router.capture_mode(), CaptureMode::Suppress);
        assert!(rig.motion(3, 3).sends().is_empty(), "jeda: input dibuang");
        out
    }

    #[test]
    fn broadcast_starts_from_remote_via_a_to_b_for_both_detection_modes() {
        for detect in BOTH {
            for via_ended in [true, false] {
                let mut rig = RouterRig::new(detect);
                let req_b = rig.enter_b(300);
                start_broadcast_from_remote(&mut rig, req_b);
                let out = if via_ended {
                    rig.lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released))
                } else {
                    assert!(rig.advance(LIFETIME - Duration::from_millis(1)).is_empty());
                    rig.advance_ms(1)
                };
                let rc = out.requests();
                assert_eq!(rc.len(), 2, "{detect:?}");
                assert_eq!(
                    (rc[0].0, rc[0].2),
                    (DEV_B, LeasePurpose::Broadcast { monitor: 3 })
                );
                assert_eq!(
                    (rc[1].0, rc[1].2),
                    (DEV_C, LeasePurpose::Broadcast { monitor: 7 })
                );
                assert_ne!(rc[0].1, req_b, "lease baru, bukan lease A");
                assert!(out.sends().is_empty() && out.joined.is_empty());
                if !via_ended {
                    // Ended terlambat dari A tidak mengganggu.
                    assert!(rig
                        .lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released))
                        .is_empty());
                }
                // Tidak ada Send ke peer tanpa lease Granted.
                assert!(rig.motion(5, 5).sends().is_empty());
                assert!(rig.press(KEY_A).sends().is_empty());
                assert!(rig.release(KEY_A).sends().is_empty());
                // Ctrl yang ditekan di A dilepas secara fisik; tanpa itu join menunggu.
                assert!(rig.release(LCTRL).sends().is_empty());
                let out = rig.grant(DEV_B);
                assert_eq!(out.joined_peers(), [DEV_B]);
                assert_eq!(rig.router.capture_mode(), CaptureMode::Suppress);
                let out = rig.grant(DEV_C);
                assert_eq!(out.joined_peers(), [DEV_C]);
                assert_eq!(
                    rig.router.focus(),
                    FocusView::Broadcast {
                        members: vec![DEV_B, DEV_C]
                    }
                );
                // Chord ReturnLocal: akhiri semua lease; Release membawa aktivasi awal.
                let out = rig.chord();
                let e = out.ends();
                assert_eq!(e.len(), 2, "{detect:?}");
                assert!(e.contains(&(DEV_B, rc[0].1)) && e.contains(&(DEV_C, rc[1].1)));
                assert_eq!(out.focus_changes(), [FocusView::Local]);
                assert_local(&rig, "chord Broadcast dari Remote");
                match detect {
                    Detect::Barriers => {
                        assert_eq!(out.releases().len(), 1);
                        assert_eq!(out.releases()[0].0, Some(1), "aktivasi awal");
                    }
                    Detect::Observe => assert_eq!(out.releases().len(), 1),
                }
            }
        }
    }

    #[test]
    fn broadcast_from_remote_ends_with_force_local_carrying_the_activation() {
        let mut rig = RouterRig::barriers();
        let req_b = rig.enter_b(300);
        start_broadcast_from_remote(&mut rig, req_b);
        rig.lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released));
        rig.grant(DEV_B);
        let out = rig.force_local(ForceReason::Overflow);
        assert_eq!(out.releases().len(), 1);
        assert_eq!(out.releases()[0].0, Some(1));
        assert_local(&rig, "ForceLocal");
    }

    #[test]
    fn broadcast_from_remote_all_members_denied_returns_local_with_release() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            let req_b = rig.enter_b(300);
            start_broadcast_from_remote(&mut rig, req_b);
            rig.lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released));
            rig.deny(DEV_B, DenyReason::Busy);
            let out = rig.deny(DEV_C, DenyReason::Busy);
            assert!(out.sends().is_empty());
            assert_local(&rig, "semua anggota gagal");
            assert_eq!(out.releases().len(), 1, "{detect:?}");
            if detect == Detect::Barriers {
                assert_eq!(out.releases()[0].0, Some(1));
            }
        }
    }

    #[test]
    fn broadcast_from_remote_peer_offline_during_the_gap() {
        for detect in BOTH {
            // Anggota C offline: dibuang; B tetap diminta sesudah Ended.
            let mut rig = RouterRig::new(detect);
            let req_b = rig.enter_b(300);
            start_broadcast_from_remote(&mut rig, req_b);
            assert!(rig.offline(DEV_C).requests().is_empty());
            let rc = rig
                .lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released))
                .requests();
            assert_eq!(rc.len(), 1, "{detect:?}");
            assert_eq!(rc[0].0, DEV_B);

            // Peer lama (A=B) offline: lanjut tanpa menunggu Ended; B bukan anggota lagi.
            let mut rig = RouterRig::new(detect);
            let req_b = rig.enter_b(300);
            start_broadcast_from_remote(&mut rig, req_b);
            let rc = rig.offline(DEV_B).requests();
            assert_eq!(rc.len(), 1, "{detect:?}");
            assert_eq!(
                (rc[0].0, rc[0].2),
                (DEV_C, LeasePurpose::Broadcast { monitor: 7 })
            );

            // Semua anggota offline: fail_switch kembali Local.
            let mut rig = RouterRig::new(detect);
            let req_b = rig.enter_b(300);
            start_broadcast_from_remote(&mut rig, req_b);
            rig.offline(DEV_C);
            let out = rig.offline(DEV_B);
            assert!(out.requests().is_empty() && out.sends().is_empty());
            assert_local(&rig, "semua anggota offline");
            // Ended yang datang sesudahnya tidak mengganggu.
            assert!(rig.advance(LIFETIME * 2).requests().is_empty());
            assert_local(&rig, "sesudah tenggat");
        }
    }

    #[test]
    fn broadcast_from_remote_with_only_old_peer_offline_fails_back_local() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            rig.enter_b(300);
            rig.broadcast(&[(DEV_C, 7)], Mode::Both);
            let rc = rig.offline(DEV_B).requests();
            assert_eq!((rc.len(), rc[0].0), (1, DEV_C), "{detect:?}");
            // C menolak: Local.
            rig.deny(DEV_C, DenyReason::Busy);
            assert_local(&rig, "C menolak");
        }
    }

    #[test]
    fn broadcast_from_remote_validates_like_local() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            rig.enter_b(300);
            assert_eq!(
                rig.broadcast(&[], Mode::Both).unavailable(),
                [UnavailableReason::NoMembers]
            );
            // Tetap Remote(B): input masih diteruskan.
            assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B), "{detect:?}");
            assert_eq!(rig.press(KEY_A).sends(), [(DEV_B, Input::Down(KEY_A))]);
        }
    }

    #[test]
    fn broadcast_unapproved_member_is_ended_not_joined() {
        let mut rig = RouterRig::observe();
        let mut p = peer_params(1);
        p.broadcast_approved = false;
        rig.online(DEV_B, p);
        rig.pointer(OS_X + 500, OS_Y + 400);
        let rc = rig
            .broadcast(&[(DEV_B, 0), (DEV_C, 0)], Mode::Both)
            .requests();
        let out = rig.lease(DEV_B, rc[0].1, LeaseEvent::Granted);
        assert_eq!(out.ends(), [(DEV_B, rc[0].1)]);
        assert!(out.joined.is_empty() && out.captures().is_empty());
        let out = rig.lease(DEV_C, rc[1].1, LeaseEvent::Granted);
        assert_eq!(out.joined_peers(), [DEV_C]);
    }

    #[test]
    fn broadcast_stop_busy_and_held_states() {
        let mut rig = RouterRig::observe();
        let (rb, _) = bcast(&mut rig);
        rig.grant(DEV_B);
        assert_eq!(
            rig.focus_cmd(FocusTarget::Peer(DEV_C)).unavailable(),
            [UnavailableReason::Busy]
        );
        let out = rig.broadcast_stop();
        assert!(out.ends().contains(&(DEV_B, rb)));
        assert_local(&rig, "BroadcastStop");
        assert_eq!(
            rig.broadcast(&[], Mode::Both).unavailable(),
            [UnavailableReason::NoMembers]
        );
        // Broadcast saat ada tuts tertahan: menunggu lalu menyerah.
        rig.hold_hidden(KEY_A);
        assert!(rig
            .broadcast(&[(DEV_B, 0)], Mode::Both)
            .requests()
            .is_empty());
        let out = rig.advance(GRANT);
        assert_eq!(out.unavailable(), [UnavailableReason::Held]);
        assert_local(&rig, "Broadcast menyerah");
    }

    // ------------------------------------------------------------ sumber sebagai probe

    #[test]
    fn scripted_source_control_is_the_held_probe_end_to_end() {
        for detect in BOTH {
            let mut rig = RouterRig::with_source(detect);
            rig.source().set_any_held(true);
            // Tahan lewat sumber (bukan model rig): router tetap menunda.
            let out = rig.cross_right(500);
            assert!(out.requests().is_empty(), "{detect:?}");
            rig.source().set_any_held(false);
            let out = rig.advance(HELD_POLL);
            match detect {
                // Aktivasi sudah tersimpan: permintaan keluar saat bebas. (Tidak
                // memicu aktivasi kedua: itu bukan skenario uji ini, dan sumber
                // akan mengabaikan pelepasan aktivasi yang sudah tergantikan.)
                Detect::Barriers => assert_eq!(out.requests().len(), 1),
                // Lintas yang tertahan tidak diingat: harus menekan tepi lagi.
                Detect::Observe => {
                    assert!(out.requests().is_empty());
                    assert_eq!(rig.cross_right(500).requests().len(), 1);
                }
            }
            rig.grant(DEV_B);
            assert_eq!(rig.source().last_mode(), Some(CaptureMode::Suppress));
            let out = rig.chord();
            assert_eq!(out.focus_changes(), [FocusView::Local]);
            assert!(rig.source().ignored_releases().is_empty());
        }
    }

    // ------------------------------------------------------------ pemeriksa

    #[test]
    fn checker_detects_each_class_of_violation() {
        let none = BTreeSet::new();
        let online = |inv: &mut Invariants| {
            inv.note_in(&RouterIn::PeerOnline {
                peer: DEV_B,
                params: peer_params(1),
            });
        };
        // Send tanpa lease.
        let mut inv = Invariants::new();
        online(&mut inv);
        let send = RouterOut::Send {
            peer: DEV_B,
            input: Input::Motion { dx: 1, dy: 1 },
        };
        assert!(inv.check_out(&send, &none).is_err());
        // Send setelah Granted: boleh; setelah Ended: tidak.
        inv.check_out(
            &RouterOut::RequestLease {
                peer: DEV_B,
                req: 1,
                purpose: LeasePurpose::Focus,
            },
            &none,
        )
        .unwrap();
        assert!(inv.check_out(&send, &none).is_err(), "belum Granted");
        inv.note_in(&RouterIn::Lease {
            peer: DEV_B,
            req: 1,
            event: LeaseEvent::Granted,
        });
        inv.check_out(&send, &none).unwrap();
        // Up tanpa Down; Up berpasangan setelah Down.
        let up = RouterOut::Send {
            peer: DEV_B,
            input: Input::Up(KEY_A),
        };
        assert!(inv.check_out(&up, &none).is_err());
        let down = RouterOut::Send {
            peer: DEV_B,
            input: Input::Down(KEY_A),
        };
        inv.check_out(&down, &none).unwrap();
        inv.check_out(&up, &none).unwrap();
        // Tukar Ctrl/Cmd: Up harus memakai usage yang sama dengan Down terkirim.
        let down = RouterOut::Send {
            peer: DEV_B,
            input: Input::Down(LCMD),
        };
        inv.check_out(&down, &none).unwrap();
        let wrong = RouterOut::Send {
            peer: DEV_B,
            input: Input::Up(LCTRL),
        };
        assert!(inv.check_out(&wrong, &none).is_err());
        // Setelah lease berakhir: tidak ada Send lagi.
        inv.note_in(&RouterIn::Lease {
            peer: DEV_B,
            req: 1,
            event: LeaseEvent::Expired,
        });
        assert!(inv.check_out(&send, &none).is_err());
        // BroadcastJoined tanpa Granted / dengan lease sesi mundur.
        let (_q, queue) = {
            let mut b = Broadcast::new(Mode::Both, NonZeroUsize::new(2).unwrap()).unwrap();
            let q = b
                .select(
                    DEV_B,
                    Session {
                        connection: 1,
                        lease: 1,
                    },
                    true,
                )
                .unwrap();
            (b, q)
        };
        let join = RouterOut::BroadcastJoined {
            peer: DEV_B,
            req: 2,
            session: Session {
                connection: 1,
                lease: 1,
            },
            queue,
        };
        inv.check_out(
            &RouterOut::RequestLease {
                peer: DEV_B,
                req: 2,
                purpose: LeasePurpose::Broadcast { monitor: 0 },
            },
            &none,
        )
        .unwrap();
        assert!(inv.check_out(&join, &none).is_err(), "tanpa Granted");
        inv.note_in(&RouterIn::Lease {
            peer: DEV_B,
            req: 2,
            event: LeaseEvent::Granted,
        });
        inv.check_out(&join, &none).unwrap();
        // req mundur; RequestLease ke peer offline; rev mundur.
        let again = RouterOut::RequestLease {
            peer: DEV_B,
            req: 2,
            purpose: LeasePurpose::Focus,
        };
        assert!(inv.check_out(&again, &none).is_err());
        let off = RouterOut::RequestLease {
            peer: DEV_C,
            req: 9,
            purpose: LeasePurpose::Focus,
        };
        assert!(inv.check_out(&off, &none).is_err());
        let bars = |rev| RouterOut::SetBarriers {
            rev,
            barriers: vec![],
        };
        inv.check_out(&bars(2), &none).unwrap();
        assert!(inv.check_out(&bars(2), &none).is_err());
        // Masuk Suppress dengan tuts tertahan; Down baru untuk tuts tertahan sejak sebelum masuk.
        let mut inv = Invariants::new();
        online(&mut inv);
        let held: BTreeSet<Control> = [KEY_A].into_iter().collect();
        assert!(inv
            .check_out(&RouterOut::SetCapture(CaptureMode::Suppress), &held)
            .is_err());
        inv.check_out(
            &RouterOut::RequestLease {
                peer: DEV_B,
                req: 1,
                purpose: LeasePurpose::Focus,
            },
            &none,
        )
        .unwrap();
        inv.note_in(&RouterIn::Lease {
            peer: DEV_B,
            req: 1,
            event: LeaseEvent::Granted,
        });
        let redown = RouterOut::Send {
            peer: DEV_B,
            input: Input::Down(KEY_A),
        };
        assert!(inv.check_out(&redown, &held).is_err());
        inv.note_physical_up(KEY_A);
        inv.check_out(&redown, &none).unwrap();
        // EndLease untuk req tak dikenal.
        let end = RouterOut::EndLease {
            peer: DEV_B,
            req: 99,
        };
        assert!(inv.check_out(&end, &none).is_err());
    }

    #[test]
    #[should_panic(expected = "pelanggaran invarian router")]
    fn rig_panics_when_a_step_violates_an_invariant() {
        // Rig dipaksa melihat keluaran yang tidak sah: lewat pemeriksa langsung.
        let mut rig = RouterRig::observe();
        let held: BTreeSet<Control> = [KEY_A].into_iter().collect();
        let r = rig
            .inv
            .check_out(&RouterOut::SetCapture(CaptureMode::Suppress), &held);
        if let Err(msg) = r {
            rig.fail(&msg);
        }
    }

    // ------------------------------------------------------------ acak

    fn random_walk(detect: Detect, source: bool, seeds: std::ops::Range<u64>, steps: u32) -> Stats {
        let mut total = Stats::default();
        for seed in seeds {
            let mut rng = XorShift::new(seed);
            let mut rig = if source {
                RouterRig::with_source(detect)
            } else {
                RouterRig::new(detect)
            };
            for _ in 0..steps {
                rig.random_step(&mut rng);
            }
            let s = rig.inv.stats;
            total.requests += s.requests;
            total.sends += s.sends;
            total.joined += s.joined;
            total.ends += s.ends;
            total.entries += s.entries;
            total.releases += s.releases;
            total.entry_repeats += s.entry_repeats;
            if source && detect == Detect::Barriers && !rig.source().ignored_releases().is_empty() {
                rig.fail(&format!(
                    "seed {seed}: router melepas aktivasi yang bukan aktivasi saat ini: {:?}",
                    rig.source().ignored_releases()
                ));
            }
        }
        total
    }

    #[test]
    fn random_walk_pointer_observe_with_invariants() {
        let s = random_walk(Detect::Observe, false, 0..96, 400);
        assert!(s.requests > 100 && s.sends > 100 && s.entries > 20, "{s:?}");
        assert!(s.joined > 0, "{s:?}");
        assert!(s.entry_repeats > 0, "{s:?}");
    }

    #[test]
    fn random_walk_barriers_with_invariants() {
        // Pada sumber berpenghalang Broadcast tidak pernah dimulai (butuh aktivasi
        // saat Local, yang tidak pernah ada), jadi `joined` tidak dituntut di sini.
        let s = random_walk(Detect::Barriers, false, 100..164, 400);
        assert!(s.requests > 100 && s.sends > 50 && s.entries > 20, "{s:?}");
        assert!(s.entry_repeats > 0, "{s:?}");
    }

    #[test]
    fn random_walk_with_scripted_source_for_both_detection_modes() {
        let a = random_walk(Detect::Observe, true, 200..232, 400);
        let b = random_walk(Detect::Barriers, true, 300..364, 400);
        assert!(a.entries > 5 && b.entries > 5, "{a:?} {b:?}");
        assert!(a.sends > 20 && b.sends > 20, "{a:?} {b:?}");
    }

    // ------------------------------------------------------ pointer bersama

    /// Rig cara (a) dengan B dan C sebagai peer bersama, kursor di tengah A.
    fn shared_rig(source: bool) -> RouterRig {
        let mut rig = if source {
            RouterRig::with_source(Detect::Observe)
        } else {
            RouterRig::observe()
        };
        rig.online(DEV_B, shared_params(1));
        rig.online(DEV_C, shared_params(2));
        rig.pointer(OS_X + 700, OS_Y + 300);
        rig
    }

    #[test]
    fn follow_with_scripted_source_suppresses_without_park_and_fails_open() {
        let mut rig = shared_rig(true);
        let out = rig.follow(DEV_B);
        assert_eq!(out.requests()[0].2, LeasePurpose::Follow);
        assert_local(&rig, "menunggu grant");
        let out = rig.grant(DEV_B);
        assert_eq!(out.kinds(), ["cap", "focus"]);
        assert_eq!(rig.source().last_mode(), Some(CaptureMode::Suppress));
        assert!(rig.source().parks().is_empty());
        assert_eq!(
            rig.motion(4000, -9).sends(),
            [(DEV_B, Input::Motion { dx: 4000, dy: -9 })]
        );
        assert_eq!(rig.press(KEY_A).sends(), [(DEV_B, Input::Down(KEY_A))]);
        // Lease hilang: kursor lokal kembali di tempat semula, tanpa Up/EndLease.
        let out = rig.expire(DEV_B);
        assert_eq!(out.kinds(), ["rel", "focus"]);
        assert_eq!(out.releases(), [(None, Some((OS_X + 700, OS_Y + 300)))]);
        assert_local(&rig, "lease Follow kedaluwarsa");
        rig.release(KEY_A);

        // Suppress ditolak sumber (mis. Secure Input): batch grant gugur, lease
        // diakhiri, tetap lokal.
        rig.source().reject_suppress(true);
        rig.follow(DEV_B);
        let req = rig.pending_req(DEV_B).unwrap();
        let out = rig.grant(DEV_B);
        assert_eq!(out.ends(), [(DEV_B, req)]);
        assert!(out.sends().is_empty());
        assert_local(&rig, "Suppress ditolak");
    }

    #[test]
    fn holder_edge_handoff_from_injected_motion_then_raw_motion() {
        let mut rig = shared_rig(true);
        // Pengikut mendorong kursor layar ini ke tepi kanan lalu keluar.
        assert!(rig.injected(OS_X + 1918, OS_Y + 400, 30, 0).is_empty());
        let out = rig.injected(OS_X + 1919, OS_Y + 400, 6, 0);
        assert_eq!(
            out.requests()
                .iter()
                .map(|r| (r.0, r.2))
                .collect::<Vec<_>>(),
            [(DEV_B, LeasePurpose::Focus)]
        );
        // Selama Switching/Remote umpan itu diabaikan.
        assert!(rig.injected(OS_X + 5, OS_Y + 5, -1900, 0).is_empty());
        let out = rig.grant(DEV_B);
        assert_eq!(out.kinds(), ["cap", "warp", "focus", "send"]);
        assert_eq!(out.sends(), [(DEV_B, move_to(0, 0, 1920, 400, 1080))]);
        assert!(rig.injected(OS_X + 1919, OS_Y + 400, 6, 0).is_empty());
        // Sesudah MoveTo masuk: gerakan mentah, tanpa lintas balik.
        assert_eq!(
            rig.motion(-300, 2).sends(),
            [(DEV_B, Input::Motion { dx: -300, dy: 2 })]
        );
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_B));
        // Pemegang baru mengambil alih (yield): fokus Local, kursor di tempat berangkat.
        let out = rig.focus_cmd(FocusTarget::Local);
        assert_eq!(out.kinds(), ["end", "rel", "focus"]);
        assert_local(&rig, "yield");
    }

    #[test]
    fn shared_only_limits_crossing_focus_and_broadcast_to_shared_peers() {
        let mut rig = RouterRig::observe();
        rig.online(DEV_C, shared_params(2));
        rig.shared_only(true);
        assert!(rig.cross_right(300).requests().is_empty());
        assert_eq!(
            rig.focus_cmd(FocusTarget::Peer(DEV_B)).unavailable(),
            [UnavailableReason::NoSource]
        );
        assert_eq!(
            rig.broadcast(&[(DEV_B, 0)], Mode::Both).unavailable(),
            [UnavailableReason::NoMembers]
        );
        assert_eq!(
            rig.focus_cmd(FocusTarget::Peer(DEV_C)).requests()[0].0,
            DEV_C
        );
        rig.grant(DEV_C);
        // Sudah di peer bersama: `SharedOnly` berulang tidak mengganggu.
        assert!(rig.shared_only(true).is_empty());
        assert_eq!(rig.router.focus(), FocusView::Peer(DEV_C));
    }

    #[test]
    fn checker_rejects_absolute_placement_on_a_follow_lease() {
        let none = BTreeSet::new();
        let mut inv = Invariants::new();
        inv.note_in(&RouterIn::PeerOnline {
            peer: DEV_B,
            params: shared_params(1),
        });
        inv.check_out(
            &RouterOut::RequestLease {
                peer: DEV_B,
                req: 1,
                purpose: LeasePurpose::Follow,
            },
            &none,
        )
        .unwrap();
        inv.note_in(&RouterIn::Lease {
            peer: DEV_B,
            req: 1,
            event: LeaseEvent::Granted,
        });
        let motion = RouterOut::Send {
            peer: DEV_B,
            input: Input::Motion { dx: 1, dy: 1 },
        };
        inv.check_out(&motion, &none).unwrap();
        let entry = RouterOut::SendEntry {
            peer: DEV_B,
            input: move_to(0, 0, 1920, 0, 1080),
        };
        assert!(inv.check_out(&entry, &none).is_err());
    }

    /// Jalan acak dengan peer bersama: langkah pointer bersama diselingi
    /// `random_step` (yang juga mengembalikan peer ke non-bersama sesekali).
    #[test]
    fn random_walk_shared_pointer_with_invariants() {
        let mut follows = 0;
        let mut total = Stats::default();
        for (source, seeds) in [(false, 400..464), (true, 500..532)] {
            for seed in seeds {
                let mut rng = XorShift::new(seed);
                let mut rig = shared_rig(source);
                for _ in 0..400 {
                    let peer = if rng.below(2) == 0 { DEV_B } else { DEV_C };
                    match rng.below(12) {
                        0 | 1 => {
                            let out = rig.follow(peer);
                            follows += out
                                .requests()
                                .iter()
                                .filter(|r| r.2 == LeasePurpose::Follow)
                                .count();
                        }
                        2 => {
                            let (x, y) = (1900 + rng.below(20) as i32, rng.below(700) as i32);
                            let out = rig.injected(OS_X + x, OS_Y + y, rng.below(9) as i32 - 2, 0);
                            assert!(out.sends().is_empty(), "seed {seed}: {out:?}");
                        }
                        3 => {
                            rig.shared_only(rng.below(3) == 0);
                        }
                        4 => {
                            rig.online(peer, shared_params(1 + rng.below(3)));
                        }
                        _ => rig.random_step(&mut rng),
                    }
                }
                total.sends += rig.inv.stats.sends;
                total.entries += rig.inv.stats.entries;
            }
        }
        assert!(follows > 100, "{follows}");
        assert!(total.sends > 100 && total.entries > 50, "{total:?}");
    }

    // ------------------------------------------------ regresi review WS-13

    /// M-1: `Granted` tertunda lalu `Ended` untuk req itu saat tuts sudah lepas:
    /// tidak ada `Send`, `SetCapture`, atau fokus `Peer` untuk lease mati.
    #[test]
    fn deferred_granted_then_ended_same_event_sends_nothing() {
        for detect in BOTH {
            let mut rig = RouterRig::new(detect);
            let req = rig.cross_right(300).requests()[0].1;
            rig.hold_hidden(KEY_A);
            let out = rig.grant(DEV_B);
            assert!(
                out.sends().is_empty() && out.captures().is_empty(),
                "tertunda"
            );
            // Tuts lepas tanpa event (tanpa tick), lalu Ended untuk lease itu.
            rig.hidden.remove(&KEY_A);
            rig.sync_held();
            let out = rig.lease(DEV_B, req, LeaseEvent::Ended(EndReason::Released));
            assert!(out.sends().is_empty(), "{detect:?}: {:?}", out.out);
            assert!(out.captures().is_empty(), "{detect:?}: {:?}", out.out);
            assert!(
                !out.focus_changes().contains(&FocusView::Peer(DEV_B)),
                "{detect:?}: {:?}",
                out.out
            );
            assert_local(&rig, "Ended untuk Granted tertunda");
        }
    }

    /// M-1 (Broadcast): anggota `Granted` tertunda lalu `Ended` pada event yang
    /// sama: tidak ada `BroadcastJoined` maupun `SetCapture`.
    #[test]
    fn bcast_deferred_granted_then_ended_same_event_joins_nothing() {
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 500, OS_Y + 400);
        let req = rig.broadcast(&[(DEV_B, 0)], Mode::Both).requests()[0].1;
        rig.hold_hidden(KEY_A);
        let out = rig.lease(DEV_B, req, LeaseEvent::Granted);
        assert!(
            out.joined.is_empty() && out.captures().is_empty(),
            "tertunda"
        );
        rig.hidden.remove(&KEY_A);
        rig.sync_held();
        let out = rig.lease(DEV_B, req, LeaseEvent::Ended(EndReason::Released));
        assert!(out.joined.is_empty(), "{:?}", out.joined);
        assert!(out.captures().is_empty(), "{:?}", out.out);
        assert!(out.sends().is_empty(), "{:?}", out.out);
        assert_local(&rig, "Ended untuk anggota Granted tertunda");
    }

    /// M-2: tuts yang masih ditahan fisik saat A -> B (lintas tepi atau fokus
    /// manual, kedua cara deteksi, tujuan dengan/tanpa tukar Ctrl/Cmd) tidak
    /// menghasilkan `Down` baru di tujuan; `Up`-nya dibuang; tekan baru terkirim.
    #[test]
    fn held_key_across_a_to_b_repeat_down_is_not_sent() {
        for detect in BOTH {
            for manual in [false, true] {
                for swap in [false, true] {
                    let mut rig = RouterRig::new(detect);
                    if swap {
                        let mut p = peer_params(2);
                        p.swap_ctrl_cmd = true;
                        rig.online(DEV_C, p);
                    }
                    let req_b = rig.enter_b(300);
                    assert_eq!(rig.press(KEY_A).sends(), [(DEV_B, Input::Down(KEY_A))]);
                    assert_eq!(rig.press(LCTRL).sends(), [(DEV_B, Input::Down(LCTRL))]);
                    let out = if manual {
                        rig.focus_cmd(FocusTarget::Peer(DEV_C))
                    } else {
                        rig.motion(1919, 0);
                        rig.motion(5, 0)
                    };
                    assert_eq!(out.ends(), [(DEV_B, req_b)], "{detect:?} {manual}");
                    // Tuts ditekan selama jeda juga tertahan saat masuk C.
                    assert!(rig.press(LCMD).sends().is_empty());
                    rig.lease(DEV_B, req_b, LeaseEvent::Ended(EndReason::Released));
                    let out = rig.grant(DEV_C);
                    assert_eq!(out.focus_changes(), [FocusView::Peer(DEV_C)]);
                    let what = format!("{detect:?} manual={manual} swap={swap}");
                    // Auto-repeat dari tuts yang masih ditahan fisik.
                    for c in [KEY_A, LCTRL, LCMD] {
                        let out = rig.input(Input::Down(c));
                        assert!(out.sends().is_empty(), "{what}: {c:?} {:?}", out.sends());
                    }
                    for c in [KEY_A, LCTRL, LCMD] {
                        let out = rig.release(c);
                        assert!(out.sends().is_empty(), "{what}: {c:?} {:?}", out.sends());
                    }
                    // Tekan baru sesudah lepas terkirim seperti biasa.
                    let sent = if swap { LCMD } else { LCTRL };
                    assert_eq!(
                        rig.press(LCTRL).sends(),
                        [(DEV_C, Input::Down(sent))],
                        "{what}"
                    );
                    assert_eq!(
                        rig.release(LCTRL).sends(),
                        [(DEV_C, Input::Up(sent))],
                        "{what}"
                    );
                    assert_eq!(
                        rig.press(KEY_A).sends(),
                        [(DEV_C, Input::Down(KEY_A))],
                        "{what}"
                    );
                }
            }
        }
    }

    /// m-1: pilih ulang Broadcast dengan mode yang tidak lagi meneruskan tuts
    /// yang sedang tertahan: `Up`-nya dikirim sebelum mode berganti.
    #[test]
    fn broadcast_reselect_mode_change_releases_held_controls() {
        let mut rig = RouterRig::observe();
        rig.pointer(OS_X + 500, OS_Y + 400);
        let req = rig.broadcast(&[(DEV_B, 0)], Mode::Both).requests()[0].1;
        rig.lease(DEV_B, req, LeaseEvent::Granted);
        rig.press(KEY_A);
        rig.press(BUTTON_1);
        assert_eq!(
            rig.take_queued(DEV_B),
            [Input::Down(KEY_A), Input::Down(BUTTON_1)]
        );
        rig.broadcast(&[(DEV_B, 0)], Mode::Pointer);
        assert_eq!(
            rig.take_queued(DEV_B),
            [Input::Up(KEY_A)],
            "Up sebelum ganti mode"
        );
        rig.release(KEY_A);
        rig.release(BUTTON_1);
        assert_eq!(rig.take_queued(DEV_B), [Input::Up(BUTTON_1)]);
        assert!(rig.take_queued(DEV_B).is_empty());
    }

    #[test]
    fn xorshift_is_deterministic_and_bounded() {
        let mut a = XorShift::new(7);
        let mut b = XorShift::new(7);
        let mut c = XorShift::new(8);
        let xs: Vec<u64> = (0..50).map(|_| a.below(1000)).collect();
        let ys: Vec<u64> = (0..50).map(|_| b.below(1000)).collect();
        let zs: Vec<u64> = (0..50).map(|_| c.below(1000)).collect();
        assert_eq!(xs, ys);
        assert_ne!(xs, zs);
        assert!(xs.iter().all(|x| *x < 1000));
    }
}
