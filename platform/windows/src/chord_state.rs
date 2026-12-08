//! Pemrosesan input Windows. Panggilan Win32 ada di `capture.rs`
//! sehingga logika berikut dapat diuji di platform lain.
//! - `ChordState`: chord darurat + watchdog (`Chord::matches`, tanpa tabel nama tuts sendiri).
//! - `translate_key`/`translate_mouse`: bidang `KBDLLHOOKSTRUCT`/`MSLLHOOKSTRUCT` -> `KeyEv`/`MouseEv`
//!   (konstanta dikunci ke `windows-sys` lewat `const` assert di capture.rs).
//! - `Core`: mesin mode (`Observe`/`Suppress`), pelacak tuts/tombol, delta mentah, chord, watchdog,
//!   pompa antrean (U-3(n)). Callback hook memanggil `Core::key`/`Core::mouse` dan menelan event
//!   bila jawabannya `true`. Hanya dalam mode pointer bersama (`ChordState::shared`), gerak hasil
//!   injeksi sendiri (`tagged`) ditelan saat `Suppress` (jangkar tak boleh bergeser) dan di
//!   `Observe` memperbarui `last_pt`; di luar mode itu event `tagged` lolos tanpa disentuh.
//! - `hook_stalled`: deteksi hook dicopot sistem (kecocokan-port.md, T-7).

use crate::monitor_layout::{self, PhysicalMonitor};
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tetituts::lease::{Control, Input};
use tetituts::ports::{CaptureMode, Captured, Chord, ChordAction, ChordMods, ForceReason};
use tetituts::proto::MonitorInfo;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChordState {
    chord: Chord,
    watchdog: Option<Duration>,
    pub(crate) suppress_since: Option<Instant>,
    /// Mode pointer bersama (`CaptureControl::set_hide_cursor`). Mati: perilaku klasik persis.
    pub(crate) shared: bool,
}

impl Default for ChordState {
    /// Keadaan awal tiap `start`: `Chord::default()`, watchdog mati, mode pointer bersama mati.
    fn default() -> Self {
        Self {
            chord: Chord::default(),
            watchdog: None,
            suppress_since: None,
            shared: false,
        }
    }
}

impl ChordState {
    /// Chord tak sah → `InvalidInput` dan chord lama TETAP.
    pub(crate) fn set_chord(&mut self, chord: &Chord) -> io::Result<()> {
        if !chord.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Input capture: the shortcut requires a recognized key and a modifier",
            ));
        }
        self.chord = chord.clone();
        Ok(())
    }

    /// `Some(Duration::ZERO)` → `InvalidInput` dan nilai lama TETAP.
    pub(crate) fn set_watchdog(&mut self, max: Option<Duration>) -> io::Result<()> {
        if max == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Input capture: the watchdog timeout must be greater than zero",
            ));
        }
        self.watchdog = max;
        Ok(())
    }

    pub(crate) fn chord(&self) -> &Chord {
        &self.chord
    }

    pub(crate) fn watchdog(&self) -> Option<Duration> {
        self.watchdog
    }

    /// `Down` tuts non-modifier dengan modifier tertahan `held` cocok dengan chord?
    pub(crate) fn matches(&self, held: ChordMods, usage: u16) -> bool {
        self.chord.matches(held, usage)
    }

    /// Periode `Suppress` yang mulai pada `since` melampaui watchdog pada `now`?
    pub(crate) fn watchdog_expired(&self, since: Instant, now: Instant) -> bool {
        self.watchdog
            .is_some_and(|max| now.saturating_duration_since(since) >= max)
    }
}

// ------------------------------------------------------------ penerjemah event (murni)

pub(crate) const LLKHF_EXTENDED: u32 = 0x01;
pub(crate) const LLKHF_UP: u32 = 0x80;
pub(crate) const VK_PACKET: u32 = 0xe7;
pub(crate) const WM_MOUSEMOVE: u32 = 0x0200;
pub(crate) const WM_LBUTTONDOWN: u32 = 0x0201;
pub(crate) const WM_LBUTTONUP: u32 = 0x0202;
pub(crate) const WM_RBUTTONDOWN: u32 = 0x0204;
pub(crate) const WM_RBUTTONUP: u32 = 0x0205;
pub(crate) const WM_MBUTTONDOWN: u32 = 0x0207;
pub(crate) const WM_MBUTTONUP: u32 = 0x0208;
pub(crate) const WM_MOUSEWHEEL: u32 = 0x020a;
pub(crate) const WM_XBUTTONDOWN: u32 = 0x020b;
pub(crate) const WM_XBUTTONUP: u32 = 0x020c;
pub(crate) const WM_MOUSEHWHEEL: u32 = 0x020e;

/// Event keyboard hook yang sudah diterjemahkan. `usage` = HID usage; `None` = tuts tak
/// terpetakan (tetap ditelan dalam `Suppress`, tidak dilaporkan). `tagged` = hasil injeksi sendiri.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyEv {
    pub usage: Option<u16>,
    pub down: bool,
    pub tagged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MouseKind {
    Move(i32, i32),
    /// Tombol 1 kiri, 2 kanan, 3 tengah, 4 dan 5 tombol tambahan.
    Button(u8, bool),
    /// Satuan 1/120 takik, positif = kiri/atas.
    Wheel {
        dx: i32,
        dy: i32,
    },
    /// Pesan lain tidak diteruskan.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MouseEv {
    pub kind: MouseKind,
    pub tagged: bool,
}

/// Scan code set 1 (dengan awalan `0xe0` untuk extended) -> HID usage, kebalikan
/// `keymap::scan_code`. Pencarian linear (~230 langkah) agar peta hanya punya satu sumber.
pub(crate) fn usage_for_scan(scan: u16) -> Option<u16> {
    (0x04_u16..=0xe7).find(|&u| crate::keymap::scan_code(u) == Some(scan))
}

/// VK_PACKET carries a UTF-16 code unit in the hook's scan field.
pub(crate) fn hardware_scan(vk: u32, scan: u32) -> Option<u32> {
    (vk != VK_PACKET).then_some(scan)
}

/// `scan`/`flags` dari `KBDLLHOOKSTRUCT`. Scan > 0xff (mis. Ctrl palsu AltGr 0x21d) tidak dipetakan.
pub(crate) fn translate_key(vk: u32, scan: u32, flags: u32, extra: usize, tag: usize) -> KeyEv {
    let extended = flags & LLKHF_EXTENDED != 0;
    let usage = crate::keymap::usage_for_virtual_key(vk).or_else(|| {
        let scan = u16::from(u8::try_from(hardware_scan(vk, scan)?).ok()?);
        let full = if extended { 0xe000 | scan } else { scan };
        // NumLock tiba sebagai 0xe045 atau 0x45; Right Shift kadang 0xe036.
        let normal = match full {
            0x45 => 0xe045,
            0xe036 => 0x36,
            other => other,
        };
        usage_for_scan(normal)
    });
    KeyEv {
        usage,
        down: flags & LLKHF_UP == 0,
        tagged: extra == tag,
    }
}

/// Mode pointer bersama: tuts browser/volume/media/launch (`VK_BROWSER_BACK..=VK_LAUNCH_APP2`)
/// yang tak terpetakan tidak bisa diteruskan; pengikut membiarkannya bekerja lokal alih-alih
/// ditelan lalu hilang. Ctrl palsu AltGr dan tuts tak terpetakan lain tetap ditelan.
pub(crate) fn local_only_key(vk: u32, ev: KeyEv) -> bool {
    !ev.tagged && ev.usage.is_none() && (0xa6..=0xb7).contains(&vk)
}

/// `msg` = wParam hook; `mouse_data` = `MSLLHOOKSTRUCT.mouseData` (delta roda di kata tinggi, bertanda).
pub(crate) fn translate_mouse(
    msg: u32,
    x: i32,
    y: i32,
    mouse_data: u32,
    extra: usize,
    tag: usize,
) -> MouseEv {
    let wheel = i32::from((mouse_data >> 16) as u16 as i16);
    let kind = match msg {
        WM_MOUSEMOVE => MouseKind::Move(x, y),
        WM_LBUTTONDOWN => MouseKind::Button(1, true),
        WM_LBUTTONUP => MouseKind::Button(1, false),
        WM_RBUTTONDOWN => MouseKind::Button(2, true),
        WM_RBUTTONUP => MouseKind::Button(2, false),
        WM_MBUTTONDOWN => MouseKind::Button(3, true),
        WM_MBUTTONUP => MouseKind::Button(3, false),
        WM_XBUTTONDOWN | WM_XBUTTONUP => match mouse_data >> 16 {
            1 => MouseKind::Button(4, msg == WM_XBUTTONDOWN),
            2 => MouseKind::Button(5, msg == WM_XBUTTONDOWN),
            _ => MouseKind::Other,
        },
        WM_MOUSEWHEEL => MouseKind::Wheel { dx: 0, dy: wheel },
        // Windows: positif = kanan; K-1: positif = kiri.
        WM_MOUSEHWHEEL => MouseKind::Wheel {
            dx: wheel.saturating_neg(),
            dy: 0,
        },
        _ => MouseKind::Other,
    };
    MouseEv {
        kind,
        tagged: extra == tag,
    }
}

/// Hook dianggap dicopot sistem bila input terakhir (`GetLastInputInfo`) lebih baru dari callback
/// hook terakhir lebih dari `STALL_MS` (kedua nilai: tick ms, melingkar 32 bit).
pub(crate) const STALL_MS: i32 = 1500;

pub(crate) fn hook_stalled(last_input: u32, last_hook: u32) -> bool {
    (last_input.wrapping_sub(last_hook) as i32) > STALL_MS
}

/// Titik jangkar `Suppress`: pusat monitor yang memuat `pt` (bila tak ada: monitor utama, lalu yang pertama).
pub(crate) fn center_of(monitors: &[PhysicalMonitor], pt: (i32, i32)) -> Option<(i32, i32)> {
    let m = monitor_at(monitors, pt)?;
    Some((m.x + (m.w / 2) as i32, m.y + (m.h / 2) as i32))
}

/// Monitor yang memuat `pt` (bila tak ada: monitor utama, lalu yang pertama).
fn monitor_at(monitors: &[PhysicalMonitor], pt: (i32, i32)) -> Option<&PhysicalMonitor> {
    let has = |m: &&PhysicalMonitor| {
        let (x, y) = (i64::from(pt.0), i64::from(pt.1));
        x >= i64::from(m.x)
            && x < i64::from(m.x) + i64::from(m.w)
            && y >= i64::from(m.y)
            && y < i64::from(m.y) + i64::from(m.h)
    };
    monitors
        .iter()
        .find(has)
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or(monitors.first())
}

/// Jepit `(x, y)` ke dalam monitor terdekat bila titik hook `WM_MOUSEMOVE` sedikit melampaui
/// batas monitor (MSLLHOOKSTRUCT mengirim kandidat sebelum klip OS).
fn clamp_to_monitors(monitors: &[PhysicalMonitor], x: i32, y: i32) -> (i32, i32) {
    if monitors.is_empty() {
        return (x, y);
    }
    let px = i64::from(x);
    let py = i64::from(y);
    let mut best: Option<(i128, (i32, i32))> = None;
    for m in monitors {
        let min_x = i64::from(m.x);
        let min_y = i64::from(m.y);
        let max_x = min_x + i64::from(m.w).max(1) - 1;
        let max_y = min_y + i64::from(m.h).max(1) - 1;
        let cx = px.clamp(min_x, max_x);
        let cy = py.clamp(min_y, max_y);
        if cx == px && cy == py {
            return (x, y);
        }
        let dx = i128::from(px - cx);
        let dy = i128::from(py - cy);
        let dist2 = dx * dx + dy * dy;
        if best.is_none_or(|(b, _)| dist2 < b) {
            best = Some((dist2, (cx as i32, cy as i32)));
        }
    }
    best.map_or((x, y), |(_, pt)| pt)
}

/// Piksel fisik -> piksel logis (`Motion` dalam piksel logis pengendali) = `fisik * 96 / dpi`.
/// `rem` = sisa bertanda (dalam satuan 1/dpi, dibulatkan ke nol) agar gerak lambat tidak hilang
/// dan arah negatif simetris; pola yang sama dengan `scroll::Accumulator`.
fn scale_axis(rem: &mut i32, physical: i32, dpi: u32) -> i32 {
    let dpi = i64::from(if dpi == 0 { 96 } else { dpi });
    let total = i64::from(*rem) + i64::from(physical) * 96;
    let out = total / dpi;
    *rem = (total - out * dpi) as i32; // |sisa| < dpi
    out.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

// ------------------------------------------------------------ mesin capture (murni)

/// Lama penelanan Up/auto-repeat tuts yang ditelan sesudah turun dari `Suppress`.
const CHORD_TAIL: Duration = Duration::from_secs(3);
/// Batas antrean macet dalam `Suppress` sebelum turun ke `Observe` (`Overflow`).
const OVERFLOW_AFTER: Duration = Duration::from_millis(250);

/// Sebab turun dari `Suppress` ke `Observe` tanpa menunggu router.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Demote {
    Chord,
    TapTimeout,
    Watchdog,
    Overflow,
}

impl Demote {
    fn captured(self) -> Captured {
        match self {
            Demote::Chord => Captured::Chord(ChordAction::ReturnLocal),
            Demote::TapTimeout => Captured::ForceLocal(ForceReason::TapTimeout),
            Demote::Watchdog => Captured::ForceLocal(ForceReason::Watchdog),
            Demote::Overflow => Captured::ForceLocal(ForceReason::Overflow),
        }
    }
}

/// Siapa yang melihat `Down` sebuah tuts/tombol: `Local` = lolos ke aplikasi lokal (Up-nya juga
/// harus lolos agar tidak tersangkut), `Captured` = ditelan (Up-nya ditelan juga).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    None,
    Local,
    Captured,
}

/// Menyerahkan `Captured` ke antrean engine tanpa pernah memblokir (U-3(n)).
struct Pump {
    tx: SyncSender<Captured>,
    backlog: VecDeque<Captured>,
    motion: (i32, i32),
    scroll: (i32, i32),
    pointer: Option<(i32, i32)>,
    at: Instant,
    gone: bool,
    stalled_since: Option<Instant>,
}

impl Pump {
    fn new(tx: SyncSender<Captured>, now: Instant) -> Self {
        Pump {
            tx,
            backlog: VecDeque::new(),
            motion: (0, 0),
            scroll: (0, 0),
            pointer: None,
            at: now,
            gone: false,
            stalled_since: None,
        }
    }

    fn pending(&self) -> bool {
        !self.backlog.is_empty()
            || self.motion != (0, 0)
            || self.scroll != (0, 0)
            || self.pointer.is_some()
    }

    fn motion(&mut self, dx: i32, dy: i32, now: Instant) {
        self.motion = (
            self.motion.0.saturating_add(dx),
            self.motion.1.saturating_add(dy),
        );
        self.at = now;
        self.flush(now);
    }

    fn scroll(&mut self, dx: i32, dy: i32, now: Instant) {
        self.scroll = (
            self.scroll.0.saturating_add(dx),
            self.scroll.1.saturating_add(dy),
        );
        self.at = now;
        self.flush(now);
    }

    fn pointer(&mut self, x: i32, y: i32, now: Instant) {
        self.pointer = Some((x, y));
        self.at = now;
        self.flush(now);
    }

    /// `Down`/`Up`/`Chord`/`ForceLocal`/`Stopped`: tidak boleh dibuang; gabungan tertunda
    /// dipindah dulu ke backlog agar urutan terjaga.
    fn essential(&mut self, c: Captured, now: Instant) {
        self.spill();
        self.backlog.push_back(c);
        self.flush(now);
    }

    fn spill(&mut self) {
        let at = self.at;
        if self.motion != (0, 0) {
            let (dx, dy) = std::mem::take(&mut self.motion);
            self.backlog.push_back(Captured::Input {
                input: Input::Motion { dx, dy },
                at,
            });
        }
        if self.scroll != (0, 0) {
            let (dx, dy) = std::mem::take(&mut self.scroll);
            self.backlog.push_back(Captured::Input {
                input: Input::Scroll { dx, dy },
                at,
            });
        }
        if let Some((x, y)) = self.pointer.take() {
            self.backlog.push_back(Captured::Pointer { x, y, at });
        }
    }

    fn send(&mut self, c: Captured) -> bool {
        match self.tx.try_send(c) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => {
                self.gone = true;
                false
            }
        }
    }

    fn flush(&mut self, now: Instant) {
        self.drain();
        if self.pending() && !self.gone {
            self.stalled_since.get_or_insert(now);
        } else {
            self.stalled_since = None;
        }
    }

    fn drain(&mut self) {
        while let Some(front) = self.backlog.front().copied() {
            if !self.send(front) {
                return;
            }
            self.backlog.pop_front();
        }
        let at = self.at;
        if self.motion != (0, 0) {
            let (dx, dy) = self.motion;
            let input = Input::Motion { dx, dy };
            if !self.send(Captured::Input { input, at }) {
                return;
            }
            self.motion = (0, 0);
        }
        if self.scroll != (0, 0) {
            let (dx, dy) = self.scroll;
            let input = Input::Scroll { dx, dy };
            if !self.send(Captured::Input { input, at }) {
                return;
            }
            self.scroll = (0, 0);
        }
        if let Some((x, y)) = self.pointer {
            if !self.send(Captured::Pointer { x, y, at }) {
                return;
            }
            self.pointer = None;
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Seluruh keputusan capture satu sesi `start`. Hanya utas hook yang menyentuhnya.
pub(crate) struct Core {
    pump: Pump,
    state: Arc<Mutex<ChordState>>,
    mode: CaptureMode,
    keys: [Held; 256],
    buttons: [Held; 6],
    anchor: (i32, i32),
    suppress_from: Option<(i32, i32)>,
    raw_input: bool,
    last_raw_at: Option<Instant>,
    last_pt: Option<(i32, i32)>,
    monitors: Vec<PhysicalMonitor>,
    /// `monitor_layout::arrange(&monitors)` (indeks sejajar), dihitung sekali di `set_monitors`.
    logical: Vec<MonitorInfo>,
    /// Sisa skala `Motion` per sumbu (lihat `scale_axis`).
    motion_rem: (i32, i32),
    emergency_tail: Option<(u16, Instant)>,
    restore: bool,
}

impl Core {
    pub(crate) fn new(
        tx: SyncSender<Captured>,
        state: Arc<Mutex<ChordState>>,
        now: Instant,
    ) -> Self {
        Core {
            pump: Pump::new(tx, now),
            state,
            mode: CaptureMode::Observe,
            keys: [Held::None; 256],
            buttons: [Held::None; 6],
            anchor: (0, 0),
            suppress_from: None,
            raw_input: false,
            last_raw_at: None,
            last_pt: None,
            monitors: Vec::new(),
            logical: Vec::new(),
            motion_rem: (0, 0),
            emergency_tail: None,
            restore: false,
        }
    }

    pub(crate) fn mode(&self) -> CaptureMode {
        self.mode
    }

    /// Mode pointer bersama aktif (`ChordState::shared`).
    pub(crate) fn shared(&self) -> bool {
        lock(&self.state).shared
    }

    pub(crate) fn set_raw_input(&mut self, on: bool) {
        self.raw_input = on;
    }

    pub(crate) fn set_entry_origin(&mut self, from: (i32, i32)) {
        self.suppress_from = Some(from);
    }

    pub(crate) fn reset_pointer(&mut self) {
        self.last_pt = None;
        self.motion_rem = (0, 0);
    }

    pub(crate) fn clear_local_lctrl(&mut self) {
        if self.keys[0xe0] == Held::Local {
            self.keys[0xe0] = Held::None;
        }
    }

    pub(crate) fn set_monitors(&mut self, monitors: Vec<PhysicalMonitor>) {
        self.logical = monitor_layout::arrange(&monitors);
        self.monitors = monitors;
        if self.mode == CaptureMode::Suppress && !self.monitors.is_empty() {
            let inside = self.monitors.iter().any(|m| {
                let (x, y) = (i64::from(self.anchor.0), i64::from(self.anchor.1));
                x >= i64::from(m.x)
                    && x < i64::from(m.x) + i64::from(m.w)
                    && y >= i64::from(m.y)
                    && y < i64::from(m.y) + i64::from(m.h)
            });
            if !inside {
                if let Some(new_anchor) = center_of(&self.monitors, self.anchor) {
                    self.anchor = new_anchor;
                }
            }
        }
    }

    /// Delta fisik -> `Motion` logis pada monitor yang memuat `at`; `(0, 0)` bila belum cukup.
    fn scaled_motion(&mut self, dx: i32, dy: i32, at: (i32, i32)) -> (i32, i32) {
        let dpi = monitor_at(&self.monitors, at).map_or(96, |m| m.dpi);
        (
            scale_axis(&mut self.motion_rem.0, dx, dpi),
            scale_axis(&mut self.motion_rem.1, dy, dpi),
        )
    }

    pub(crate) fn monitors(&self) -> &[PhysicalMonitor] {
        &self.monitors
    }

    /// Konsumen (penerima `Captured`) sudah pergi.
    pub(crate) fn consumer_gone(&self) -> bool {
        self.pump.gone
    }

    /// `true` tepat sekali sesudah turun dari `Suppress`: pemanggil memulihkan kursor.
    pub(crate) fn take_restore(&mut self) -> bool {
        std::mem::take(&mut self.restore)
    }

    /// Posisi kursor lokal yang harus dipertahankan selama `Suppress`.
    pub(crate) fn suppress_anchor(&self) -> Option<(i32, i32)> {
        (self.mode == CaptureMode::Suppress).then_some(self.anchor)
    }

    /// Sinkronkan modifier tertahan dari OS (bit i = usage `0xe0 + i`): modifier fisik yang tak
    /// terlihat hook menjadi `Local`, yang sudah lepas dibersihkan.
    pub(crate) fn seed_mods(&mut self, mask: u8) {
        for i in 0..8u8 {
            let slot = &mut self.keys[usize::from(0xe0 + i)];
            match (mask & (1 << i) != 0, *slot) {
                (true, Held::None) => *slot = Held::Local,
                (false, Held::Local) => *slot = Held::None,
                _ => {}
            }
        }
    }

    fn mods(&self) -> ChordMods {
        let down = |u: usize| self.keys[u] != Held::None || self.keys[u + 4] != Held::None;
        ChordMods {
            ctrl: down(0xe0),
            shift: down(0xe1),
            alt: down(0xe2),
            meta: down(0xe3),
        }
    }

    pub(crate) fn can_suppress(&self, physical_held: bool) -> bool {
        !physical_held
            && self
                .keys
                .iter()
                .chain(&self.buttons)
                .all(|h| *h == Held::None)
    }

    fn leave_suppress(&mut self) {
        self.mode = CaptureMode::Observe;
        lock(&self.state).suppress_since = None;
        self.last_pt = None;
        self.suppress_from = None;
        self.motion_rem = (0, 0);
        self.restore = true;
    }

    /// Idempoten: periode yang sudah berjalan tidak dimulai ulang (watchdog).
    pub(crate) fn enter_suppress(&mut self, now: Instant, anchor: (i32, i32)) {
        if self.mode == CaptureMode::Suppress {
            return;
        }
        self.mode = CaptureMode::Suppress;
        lock(&self.state).suppress_since = Some(now);
        self.anchor = anchor;
        self.suppress_from = None;
        self.motion_rem = (0, 0);
        self.last_pt = None;
        self.emergency_tail = None;
        for h in self.keys.iter_mut().chain(self.buttons.iter_mut()) {
            if *h == Held::Captured {
                *h = Held::None;
            }
        }
    }

    pub(crate) fn enter_observe(&mut self, _now: Instant) {
        if self.mode == CaptureMode::Suppress {
            self.leave_suppress();
        } else {
            self.reset_pointer();
        }
    }

    /// Turun dari `Suppress` dan lapor; `false` bila memang sudah `Observe`.
    pub(crate) fn demote(&mut self, why: Demote, now: Instant) -> bool {
        if self.mode != CaptureMode::Suppress {
            return false;
        }
        self.leave_suppress();
        self.pump.essential(why.captured(), now);
        true
    }

    /// Laporkan sumber mati (`Stopped`); tidak boleh dibuang.
    pub(crate) fn stopped(&mut self, why: tetituts::ports::StopReason, now: Instant) {
        lock(&self.state).suppress_since = None;
        self.pump.essential(Captured::Stopped(why), now);
    }

    pub(crate) fn pending(&self) -> bool {
        self.pump.pending()
    }

    /// Callback keyboard. `true` = telan event (callback mengembalikan nilai bukan nol).
    pub(crate) fn key(&mut self, ev: KeyEv, now: Instant) -> bool {
        if ev.tagged {
            return false;
        }
        let suppress = self.mode == CaptureMode::Suppress;
        let Some(usage) = ev.usage else {
            return suppress;
        };
        let i = usize::from(usage);
        if ev.down {
            // Pertahankan pemulihan Down baru tuts darurat bila Up chord hilang.
            // Batas ini tidak menghapus pemilik tuts/tombol lain atau Up tertunda.
            if !suppress
                && self
                    .emergency_tail
                    .is_some_and(|(key, until)| key == usage && now >= until)
            {
                self.keys[i] = Held::None;
                self.emergency_tail = None;
            }
            match self.keys[i] {
                Held::Captured => return true,  // auto-repeat tuts yang ditelan
                Held::Local => return suppress, // auto-repeat tuts yang sudah lolos lokal
                Held::None => {}
            }
            if !suppress {
                self.keys[i] = Held::Local;
                return false;
            }
            self.keys[i] = Held::Captured;
            let chord = !crate::keymap::is_modifier(usage) && {
                let m = self.mods();
                lock(&self.state).matches(m, usage)
            };
            if chord {
                self.emergency_tail = Some((usage, now + CHORD_TAIL));
                self.demote(Demote::Chord, now);
            } else {
                self.pump.essential(
                    Captured::Input {
                        input: Input::Down(Control::Key(usage)),
                        at: now,
                    },
                    now,
                );
            }
            true
        } else {
            if self.emergency_tail.is_some_and(|(key, _)| key == usage) {
                self.emergency_tail = None;
            }
            match std::mem::replace(&mut self.keys[i], Held::None) {
                Held::Captured => {
                    if suppress {
                        self.pump.essential(
                            Captured::Input {
                                input: Input::Up(Control::Key(usage)),
                                at: now,
                            },
                            now,
                        );
                    }
                    true
                }
                _ => false,
            }
        }
    }

    fn using_raw_motion(&self, now: Instant) -> bool {
        self.raw_input
            && self
                .last_raw_at
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(500))
    }

    /// Delta relatif mentah dari `WM_INPUT` (`RIM_TYPEMOUSE` non-absolut).
    pub(crate) fn raw_motion(&mut self, dx: i32, dy: i32, now: Instant) {
        self.last_raw_at = Some(now);
        if (dx, dy) == (0, 0) {
            return;
        }
        let at = if self.mode == CaptureMode::Suppress {
            self.anchor
        } else {
            self.last_pt.unwrap_or((0, 0))
        };
        let (lx, ly) = self.scaled_motion(dx, dy, at);
        if (lx, ly) != (0, 0) {
            self.pump.motion(lx, ly, now);
        }
    }

    /// Callback mouse. `true` = telan event.
    pub(crate) fn mouse(&mut self, ev: MouseEv, now: Instant) -> bool {
        let suppress = self.mode == CaptureMode::Suppress;
        if ev.tagged {
            let MouseKind::Move(x, y) = ev.kind else {
                return false;
            };
            if !lock(&self.state).shared {
                return false; // klasik: event suntikan sendiri lolos tanpa disentuh
            }
            if suppress {
                // Gerak suntikan yang masih antre saat kita baru masuk `Suppress` akan menggeser
                // kursor dari jangkar (tick berikutnya: `Watchdog`): telan.
                return true;
            }
            // Kursor pindah oleh suntikan: gerak fisik berikutnya tidak boleh melaporkan
            // perpindahan itu sebagai deltanya sendiri.
            self.last_pt = Some(clamp_to_monitors(&self.monitors, x, y));
            return false;
        }
        match ev.kind {
            MouseKind::Move(x, y) => {
                if suppress {
                    if self.using_raw_motion(now) {
                        return true;
                    }
                    // Tolak event basi yang masih di antrean tepi tepat sebelum SetCursorPos berlaku.
                    if let Some(from) = self.suppress_from {
                        let far = (from.0.saturating_sub(self.anchor.0)).abs() > 64
                            || (from.1.saturating_sub(self.anchor.1)).abs() > 64;
                        let near_from = (x.saturating_sub(from.0)).abs() <= 32
                            && (y.saturating_sub(from.1)).abs() <= 32;
                        let recent = lock(&self.state).suppress_since.is_some_and(|s| {
                            now.saturating_duration_since(s) < Duration::from_millis(35)
                        });
                        if far && near_from && recent {
                            return true;
                        }
                        self.suppress_from = None;
                    }
                    // Kursor beku di jangkar (event ditelan): delta = posisi - jangkar.
                    let (dx, dy) = (
                        x.saturating_sub(self.anchor.0),
                        y.saturating_sub(self.anchor.1),
                    );
                    if (dx, dy) != (0, 0) {
                        let (lx, ly) = self.scaled_motion(dx, dy, self.anchor);
                        if (lx, ly) != (0, 0) {
                            self.pump.motion(lx, ly, now);
                        }
                    }
                    return true;
                }
                let clamped = clamp_to_monitors(&self.monitors, x, y);
                if !self.using_raw_motion(now) {
                    if let Some((px, py)) = self.last_pt {
                        let (dx, dy) = (x.saturating_sub(px), y.saturating_sub(py));
                        if (dx, dy) != (0, 0) {
                            let (lx, ly) = self.scaled_motion(dx, dy, clamped);
                            if (lx, ly) != (0, 0) {
                                self.pump.motion(lx, ly, now);
                            }
                        }
                    }
                }
                self.last_pt = Some(clamped);
                if let Some((lx, ly)) = monitor_layout::to_logical_in(
                    &self.monitors,
                    &self.logical,
                    clamped.0,
                    clamped.1,
                ) {
                    self.pump.pointer(lx, ly, now);
                }
                false
            }
            MouseKind::Button(n, down) => {
                let b = usize::from(n);
                if down {
                    if self.buttons[b] != Held::None {
                        if !suppress && self.buttons[b] == Held::Captured {
                            // Ekor chord: klik baru di Observe harus diperlakukan sebagai Local agar Up-nya tidak ditelan.
                            self.buttons[b] = Held::Local;
                        } else {
                            return suppress; // pengulangan tak lazim: jangan dilaporkan dua kali
                        }
                    } else {
                        self.buttons[b] = if suppress {
                            Held::Captured
                        } else {
                            Held::Local
                        };
                    }
                    self.pump.essential(
                        Captured::Input {
                            input: Input::Down(Control::Button(u16::from(n))),
                            at: now,
                        },
                        now,
                    );
                    return suppress;
                }
                let was = std::mem::replace(&mut self.buttons[b], Held::None);
                // Suppress: hanya Up tombol yang Down-nya tertangkap dilaporkan; Observe: semua.
                let report = if suppress {
                    was == Held::Captured
                } else {
                    was != Held::Captured
                };
                if report {
                    self.pump.essential(
                        Captured::Input {
                            input: Input::Up(Control::Button(u16::from(n))),
                            at: now,
                        },
                        now,
                    );
                }
                was == Held::Captured // Up tombol yang lolos lokal juga lolos (tak tersangkut)
            }
            MouseKind::Wheel { dx, dy } => {
                self.pump.scroll(dx, dy, now);
                suppress
            }
            MouseKind::Other => suppress,
        }
    }

    /// Pemeriksaan berkala (di luar callback): kosongkan antrean, lalu watchdog dan antrean macet.
    pub(crate) fn tick(&mut self, now: Instant) -> Option<Demote> {
        self.pump.flush(now);
        if self.mode != CaptureMode::Suppress {
            return None;
        }
        let expired = {
            let state = lock(&self.state);
            state
                .suppress_since
                .is_some_and(|since| state.watchdog_expired(since, now))
        };
        let why = if expired {
            Demote::Watchdog
        } else if self
            .pump
            .stalled_since
            .is_some_and(|s| now.saturating_duration_since(s) >= OVERFLOW_AFTER)
        {
            Demote::Overflow
        } else {
            return None;
        };
        self.demote(why, now);
        Some(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad_chords() -> [Chord; 2] {
        [
            Chord {
                key: "Nope".into(),
                ..Chord::default()
            },
            Chord {
                ctrl: false,
                alt: false,
                shift: false,
                meta: false,
                key: "Escape".into(),
            },
        ]
    }

    #[test]
    fn starts_with_default_chord_and_no_watchdog() {
        let s = ChordState::default();
        assert_eq!(s.chord(), &Chord::default());
        assert_eq!(s.watchdog(), None);
    }

    #[test]
    fn invalid_chord_is_rejected_and_old_one_stays() {
        let mut s = ChordState::default();
        let good = Chord {
            ctrl: true,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyQ".into(),
        };
        s.set_chord(&good).unwrap();
        for bad in bad_chords() {
            let err = s.set_chord(&bad).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(s.chord(), &good);
        }
    }

    #[test]
    fn zero_watchdog_is_rejected_and_old_one_stays() {
        let mut s = ChordState::default();
        s.set_watchdog(Some(Duration::from_secs(5))).unwrap();
        let err = s.set_watchdog(Some(Duration::ZERO)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(s.watchdog(), Some(Duration::from_secs(5)));
        s.set_watchdog(None).unwrap();
        assert_eq!(s.watchdog(), None);
    }

    #[test]
    fn restart_returns_to_defaults() {
        let mut s = ChordState::default();
        s.set_chord(&Chord {
            key: "KeyQ".into(),
            ..Chord::default()
        })
        .unwrap();
        s.set_watchdog(Some(Duration::from_secs(1))).unwrap();
        // `start` membuat Control (dan ChordState) baru
        assert_eq!(ChordState::default(), ChordState::default());
        assert_ne!(s, ChordState::default());
        s = ChordState::default();
        assert_eq!(s.chord(), &Chord::default());
        assert_eq!(s.watchdog(), None);
    }

    #[test]
    fn matching_goes_through_chord_matches() {
        let mut s = ChordState::default();
        let exact = ChordMods {
            ctrl: true,
            alt: true,
            shift: true,
            meta: false,
        };
        assert!(s.matches(exact, 0x29));
        assert!(!s.matches(
            ChordMods {
                meta: true,
                ..exact
            },
            0x29
        ));
        assert!(!s.matches(
            ChordMods {
                shift: false,
                ..exact
            },
            0x29
        ));
        assert!(!s.matches(exact, 0x2a));
        s.set_chord(&Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyL".into(),
        })
        .unwrap();
        let win = ChordMods {
            meta: true,
            ..ChordMods::default()
        };
        assert!(s.matches(win, 0x0f));
        assert!(!s.matches(exact, 0x29));
    }

    #[test]
    fn watchdog_expires_only_when_set() {
        let t0 = Instant::now();
        let mut s = ChordState::default();
        assert!(!s.watchdog_expired(t0, t0 + Duration::from_secs(3600)));
        s.set_watchdog(Some(Duration::from_secs(2))).unwrap();
        assert!(!s.watchdog_expired(t0, t0 + Duration::from_millis(1999)));
        assert!(s.watchdog_expired(t0, t0 + Duration::from_secs(2)));
        // jam mundur tidak memicu
        assert!(!s.watchdog_expired(t0 + Duration::from_secs(5), t0));
    }

    // ---- penerjemah

    const TAG: usize = 0x5465_7469;

    #[test]
    fn translate_key_maps_scan_codes_and_flags() {
        let k = |scan, flags, extra| translate_key(0, scan, flags, extra, TAG);
        assert_eq!(k(0x1e, 0, 0).usage, Some(0x04)); // A
        assert!(k(0x1e, 0, 0).down);
        assert!(!k(0x1e, LLKHF_UP, 0).down);
        assert_eq!(k(0x48, LLKHF_EXTENDED, 0).usage, Some(0x52)); // panah atas
        assert_eq!(k(0x48, 0, 0).usage, Some(0x60)); // numpad 8 (bukan panah)
        assert_eq!(k(0x1d, LLKHF_EXTENDED, 0).usage, Some(0xe4)); // Ctrl kanan
        assert_eq!(k(0x45, LLKHF_EXTENDED, 0).usage, Some(0x53)); // NumLock bergaya extended
        assert_eq!(k(0x21d, 0, 0).usage, None); // Ctrl palsu AltGr
        assert_eq!(k(0x7e, 0, 0).usage, None);
        assert!(k(0x1e, 0, TAG).tagged);
        assert!(!k(0x1e, 0, 0).tagged);
        for scan in [0x37, 0x54] {
            assert_eq!(translate_key(0x2c, scan, 0, 0, TAG).usage, Some(0x46));
        }
    }

    #[test]
    fn unicode_packets_do_not_alias_physical_keys() {
        let (mut core, rx, _, now) = core(8);
        core.enter_suppress(now, (0, 0));
        for flags in [0, LLKHF_UP] {
            // U+0031 and the physical N key both carry 0x31 in the hook's scan field.
            let packet = translate_key(VK_PACKET, 0x31, flags, 0, TAG);
            assert_eq!(packet.usage, None);
            assert!(core.key(packet, now));
            let physical_n = translate_key(0x4e, 0x31, flags, 0, TAG);
            assert!(core.key(physical_n, now));
        }
        assert_eq!(
            inputs(&drain(&rx)),
            [
                Input::Down(Control::Key(0x11)),
                Input::Up(Control::Key(0x11))
            ]
        );
        // U+021D also collides with the hook's synthetic AltGr Ctrl scan code.
        assert_eq!(hardware_scan(VK_PACKET, 0x21d), None);
        assert_eq!(hardware_scan(0xa2, 0x21d), Some(0x21d));
    }

    #[test]
    fn local_only_key_is_untagged_unmapped_media_range_only() {
        let ev = |vk, scan, flags, extra| translate_key(vk, scan, flags, extra, TAG);
        for vk in 0xa6..=0xb7 {
            assert!(local_only_key(vk, ev(vk, 0, 0, 0)), "{vk:#x}");
            assert!(local_only_key(vk, ev(vk, 0, LLKHF_UP, 0)), "{vk:#x}");
            assert!(!local_only_key(vk, ev(vk, 0, 0, TAG)), "{vk:#x}"); // injeksi sendiri
        }
        // Ctrl palsu AltGr (VK_LCONTROL, scan 0x21d), Pause, dan tetangga rentang: tetap ditelan.
        for (vk, scan) in [(0xa2, 0x21d), (0x13, 0x45), (0xa5, 0), (0xb8, 0)] {
            assert!(!local_only_key(vk, ev(vk, scan, 0, 0)), "{vk:#x}");
        }
        // Tuts terpetakan tidak pernah lolos lewat jalur ini, apa pun VK-nya.
        assert!(!local_only_key(0xad, ev(0xad, 0x1e, 0, 0)));
    }

    #[test]
    fn usage_for_scan_inverts_keymap() {
        for u in 0..=0xffu16 {
            if let Some(s) = crate::keymap::scan_code(u) {
                assert_eq!(usage_for_scan(s), Some(u), "{u:#x}");
            }
        }
    }

    #[test]
    fn translate_mouse_maps_buttons_wheel_and_tag() {
        let m = |msg, data, extra| translate_mouse(msg, 5, 6, data, extra, TAG);
        assert_eq!(m(WM_MOUSEMOVE, 0, 0).kind, MouseKind::Move(5, 6));
        assert_eq!(m(WM_LBUTTONDOWN, 0, 0).kind, MouseKind::Button(1, true));
        assert_eq!(m(WM_RBUTTONUP, 0, 0).kind, MouseKind::Button(2, false));
        assert_eq!(m(WM_MBUTTONDOWN, 0, 0).kind, MouseKind::Button(3, true));
        assert_eq!(
            m(WM_XBUTTONDOWN, 1 << 16, 0).kind,
            MouseKind::Button(4, true)
        );
        assert_eq!(
            m(WM_XBUTTONUP, 2 << 16, 0).kind,
            MouseKind::Button(5, false)
        );
        let up = 120u32 << 16;
        let down = u32::from((-120i16) as u16) << 16;
        assert_eq!(
            m(WM_MOUSEWHEEL, up, 0).kind,
            MouseKind::Wheel { dx: 0, dy: 120 }
        );
        assert_eq!(
            m(WM_MOUSEWHEEL, down, 0).kind,
            MouseKind::Wheel { dx: 0, dy: -120 }
        );
        // roda kanan Windows (+) = kanan; K-1: positif = kiri
        assert_eq!(
            m(WM_MOUSEHWHEEL, up, 0).kind,
            MouseKind::Wheel { dx: -120, dy: 0 }
        );
        assert_eq!(
            m(WM_MOUSEHWHEEL, down, 0).kind,
            MouseKind::Wheel { dx: 120, dy: 0 }
        );
        assert!(m(WM_MOUSEMOVE, 0, TAG).tagged);
    }

    #[test]
    fn hook_stall_detection_is_wrap_safe() {
        assert!(!hook_stalled(1000, 1000));
        assert!(!hook_stalled(1000, 2000)); // hook lebih baru dari input
        assert!(!hook_stalled(2500, 1000)); // tepat 1500: belum
        assert!(hook_stalled(2501, 1000));
        assert!(hook_stalled(100, u32::MAX - 2000)); // melewati batas 32 bit
        assert!(!hook_stalled(u32::MAX - 100, 50)); // hook "di masa depan" bukan macet
    }

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> PhysicalMonitor {
        PhysicalMonitor {
            id: id.into(),
            x,
            y,
            w,
            h,
            dpi: 96,
            primary,
        }
    }

    #[test]
    fn center_of_prefers_containing_then_primary() {
        let ms = [
            mon("a", 0, 0, 1920, 1080, true),
            mon("b", 1920, 0, 1000, 800, false),
        ];
        assert_eq!(center_of(&ms, (2000, 10)), Some((2420, 400)));
        assert_eq!(center_of(&ms, (-5, -5)), Some((960, 540))); // di luar: utama
        assert_eq!(center_of(&[], (0, 0)), None);
    }

    // ---- mesin

    use std::sync::mpsc::{sync_channel, Receiver};

    const CTRL: u16 = 0xe0;
    const SHIFT: u16 = 0xe1;
    const ALT: u16 = 0xe2;
    const ESC: u16 = 0x29;
    const KEY_A: u16 = 0x04;

    fn core(cap: usize) -> (Core, Receiver<Captured>, Arc<Mutex<ChordState>>, Instant) {
        let (tx, rx) = sync_channel(cap);
        let st = Arc::new(Mutex::new(ChordState::default()));
        let t0 = Instant::now();
        (Core::new(tx, Arc::clone(&st), t0), rx, st, t0)
    }

    fn kev(usage: u16, down: bool) -> KeyEv {
        KeyEv {
            usage: Some(usage),
            down,
            tagged: false,
        }
    }

    fn mev(kind: MouseKind) -> MouseEv {
        MouseEv {
            kind,
            tagged: false,
        }
    }

    fn drain(rx: &Receiver<Captured>) -> Vec<Captured> {
        rx.try_iter().collect()
    }

    fn inputs(v: &[Captured]) -> Vec<Input> {
        v.iter()
            .filter_map(|c| match c {
                Captured::Input { input, .. } => Some(*input),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn observe_passes_everything_reports_pointer_and_buttons_not_keys() {
        let (mut c, rx, _, t) = core(64);
        c.set_monitors(vec![mon("a", 0, 0, 1920, 1080, true)]);
        assert!(!c.key(kev(KEY_A, true), t));
        assert!(!c.key(kev(KEY_A, false), t));
        assert!(!c.mouse(mev(MouseKind::Move(100, 100)), t)); // pertama: hanya posisi
        assert!(!c.mouse(mev(MouseKind::Move(103, 98)), t));
        assert!(!c.mouse(mev(MouseKind::Button(1, true)), t));
        assert!(!c.mouse(mev(MouseKind::Button(1, false)), t));
        assert!(!c.mouse(mev(MouseKind::Wheel { dx: 0, dy: 120 }), t));
        c.tick(t);
        let got = drain(&rx);
        let ins = inputs(&got);
        assert!(ins.contains(&Input::Motion { dx: 3, dy: -2 }));
        assert!(ins.contains(&Input::Down(Control::Button(1))));
        assert!(ins.contains(&Input::Up(Control::Button(1))));
        assert!(ins.contains(&Input::Scroll { dx: 0, dy: 120 }));
        assert!(!ins
            .iter()
            .any(|i| matches!(i, Input::Down(Control::Key(_)) | Input::Up(Control::Key(_)))));
        assert!(got
            .iter()
            .any(|c| matches!(c, Captured::Pointer { x: 103, y: 98, .. })));
    }

    #[test]
    fn observe_never_detects_the_chord() {
        let (mut c, rx, _, t) = core(64);
        for u in [CTRL, ALT, SHIFT] {
            assert!(!c.key(kev(u, true), t));
        }
        assert!(!c.key(kev(ESC, true), t));
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn k1_local_ctrl_or_click_between_probe_and_ack_blocks_grant() {
        let (mut c, _rx, _, t) = core(16);
        assert!(!c.can_suppress(true));
        assert!(c.can_suppress(false));
        assert!(!c.key(kev(CTRL, true), t));
        assert!(!c.can_suppress(false));
        assert!(!c.mouse(mev(MouseKind::Button(1, true)), t));
        assert!(!c.key(kev(CTRL, false), t));
        assert!(!c.can_suppress(false));
        assert!(!c.mouse(mev(MouseKind::Button(1, false)), t));
        assert!(c.can_suppress(false));
    }

    #[test]
    fn k1_windows_remote_up_after_long_hold_stays_remote() {
        let (mut c, rx, _, t) = core(8);
        c.enter_suppress(t, (1, 1));
        assert!(c.key(kev(KEY_A, true), t));
        c.enter_observe(t);
        assert!(c.key(kev(KEY_A, false), t + Duration::from_secs(10)));
        assert_eq!(inputs(&drain(&rx)), [Input::Down(Control::Key(KEY_A))]);
    }

    #[test]
    fn k1_marker_keeps_first_boundary_and_clears_on_demotion() {
        let (mut c, _rx, state, t) = core(8);
        assert_eq!(lock(&state).suppress_since, None);
        c.enter_suppress(t, (1, 1));
        c.enter_suppress(t + Duration::from_secs(1), (2, 2));
        assert_eq!(lock(&state).suppress_since, Some(t));
        c.demote(Demote::Watchdog, t + Duration::from_secs(2));
        assert_eq!(lock(&state).suppress_since, None);
    }

    #[test]
    fn suppress_swallows_and_reports_keys_and_ignores_autorepeat() {
        let (mut c, rx, _, t) = core(64);
        c.enter_suppress(t, (500, 500));
        assert!(c.key(kev(KEY_A, true), t));
        assert!(c.key(kev(KEY_A, true), t)); // auto-repeat: ditelan, tak dilaporkan lagi
        assert!(c.key(kev(KEY_A, false), t));
        assert!(c.key(
            KeyEv {
                usage: None,
                down: true,
                tagged: false
            },
            t
        )); // tak terpetakan: ditelan
        let ins = inputs(&drain(&rx));
        assert_eq!(
            ins,
            vec![
                Input::Down(Control::Key(KEY_A)),
                Input::Up(Control::Key(KEY_A))
            ]
        );
    }

    #[test]
    fn tagged_events_are_ignored_even_in_suppress() {
        let (mut c, rx, _, t) = core(64);
        c.enter_suppress(t, (500, 500));
        let tk = KeyEv {
            usage: Some(KEY_A),
            down: true,
            tagged: true,
        };
        assert!(!c.key(tk, t));
        let tm = MouseEv {
            kind: MouseKind::Move(900, 900),
            tagged: true,
        };
        assert!(!c.mouse(tm, t));
        assert!(drain(&rx).is_empty());
        assert_eq!(c.mode(), CaptureMode::Suppress);
    }

    #[test]
    fn shared_tagged_move_is_swallowed_in_suppress() {
        let (mut c, rx, st, t) = core(64);
        lock(&st).shared = true;
        c.enter_suppress(t, (500, 500));
        let tagged = |kind| MouseEv { kind, tagged: true };
        // Gerak suntikan ditelan (jangkar tetap) tanpa dilaporkan; tombol/roda suntikan lolos.
        assert!(c.mouse(tagged(MouseKind::Move(900, 900)), t));
        assert!(!c.mouse(tagged(MouseKind::Button(1, true)), t));
        assert!(!c.mouse(tagged(MouseKind::Wheel { dx: 0, dy: 120 }), t));
        c.tick(t);
        assert!(drain(&rx).is_empty());
        assert_eq!(c.mode(), CaptureMode::Suppress);
        assert!(c.can_suppress(false)); // tombol suntikan tidak dilacak
    }

    #[test]
    fn tagged_move_in_observe_rebases_the_next_physical_delta_only_when_shared() {
        // (mode pointer bersama, delta gerak fisik sesudah gerak suntikan ke (999, 500))
        for (shared, want) in [(true, (0, 3)), (false, (899, 403))] {
            let (mut c, rx, st, t) = core(64);
            lock(&st).shared = shared;
            c.set_monitors(vec![mon("a", 0, 0, 1000, 1000, true)]);
            assert!(!c.mouse(mev(MouseKind::Move(100, 100)), t));
            c.tick(t);
            drain(&rx);
            let tm = MouseEv {
                kind: MouseKind::Move(999, 500),
                tagged: true,
            };
            assert!(!c.mouse(tm, t)); // lolos, tak dilaporkan
            c.tick(t);
            assert!(drain(&rx).is_empty());
            assert!(!c.mouse(mev(MouseKind::Move(999, 503)), t));
            c.tick(t);
            assert_eq!(motions(&rx), want, "shared={shared}");
        }
    }

    fn mon_dpi(dpi: u32) -> PhysicalMonitor {
        PhysicalMonitor {
            dpi,
            ..mon("a", 0, 0, 3840, 2160, true)
        }
    }

    fn motions(rx: &Receiver<Captured>) -> (i32, i32) {
        inputs(&drain(rx))
            .iter()
            .fold((0, 0), |(ax, ay), i| match i {
                Input::Motion { dx, dy } => (ax + dx, ay + dy),
                _ => (ax, ay),
            })
    }

    fn suppress_move(dpi: u32, moves: &[(i32, i32)]) -> (i32, i32) {
        let (mut c, rx, _, t) = core(64);
        c.set_monitors(vec![mon_dpi(dpi)]);
        c.enter_suppress(t, (500, 500));
        for &(dx, dy) in moves {
            assert!(c.mouse(mev(MouseKind::Move(500 + dx, 500 + dy)), t));
        }
        c.tick(t);
        motions(&rx)
    }

    #[test]
    fn suppress_motion_is_scaled_to_logical_pixels_by_anchor_dpi() {
        // 192 dpi (200%): fisik (+10,+4) -> logis (5,2)
        assert_eq!(suppress_move(192, &[(10, 4)]), (5, 2));
        // 96 dpi tetap 1:1
        assert_eq!(suppress_move(96, &[(10, 4), (-3, 1)]), (7, 5));
        // dua gerak +1 di 192 dpi -> tepat satu Motion{1,0} (sisa tidak hilang)
        let (mut c, rx, _, t) = core(64);
        c.set_monitors(vec![mon_dpi(192)]);
        c.enter_suppress(t, (500, 500));
        assert!(c.mouse(mev(MouseKind::Move(501, 500)), t));
        c.tick(t);
        assert!(inputs(&drain(&rx)).is_empty());
        assert!(c.mouse(mev(MouseKind::Move(501, 500)), t));
        c.tick(t);
        assert_eq!(inputs(&drain(&rx)), vec![Input::Motion { dx: 1, dy: 0 }]);
        // 144 dpi (150%): tiga gerak +1 -> total 2 (96/144 per langkah, sisa dibawa)
        assert_eq!(suppress_move(144, &[(1, 0), (1, 0), (1, 0)]), (2, 0));
        // negatif simetris
        assert_eq!(suppress_move(192, &[(-10, -4)]), (-5, -2));
        assert_eq!(suppress_move(192, &[(-1, 0), (-1, 0)]), (-1, 0));
        assert_eq!(suppress_move(144, &[(-1, 0), (-1, 0), (-1, 0)]), (-2, 0));
        // arah berlawanan mengurangi sisa, bukan melompat
        assert_eq!(suppress_move(192, &[(1, 0), (-1, 0)]), (0, 0));
    }

    #[test]
    fn observe_motion_is_scaled_by_dpi_of_the_monitor_containing_pt() {
        let (mut c, rx, _, t) = core(64);
        c.set_monitors(vec![mon_dpi(192)]);
        assert!(!c.mouse(mev(MouseKind::Move(100, 100)), t)); // pertama: hanya posisi
        assert!(!c.mouse(mev(MouseKind::Move(110, 104)), t));
        c.tick(t);
        assert_eq!(motions(&rx), (5, 2));
        // dua gerak +1: tepat satu langkah logis
        assert!(!c.mouse(mev(MouseKind::Move(111, 104)), t));
        assert!(!c.mouse(mev(MouseKind::Move(112, 104)), t));
        c.tick(t);
        assert_eq!(motions(&rx), (1, 0));
        // Pointer tetap lewat to_logical_in (hasil arrange tersimpan di set_monitors)
        assert!(drain(&rx).is_empty());
        c.mouse(mev(MouseKind::Move(200, 200)), t);
        c.tick(t);
        assert!(drain(&rx)
            .iter()
            .any(|c| matches!(c, Captured::Pointer { x: 100, y: 100, .. })));
    }

    /// primer 96 dpi PERTAMA, monitor kedua 192 dpi; DPI dipilih per monitor (jangkar / `pt`),
    /// bukan monitor pertama atau primer.
    #[test]
    fn motion_dpi_is_taken_from_the_monitor_under_anchor_or_pt() {
        let two = || {
            vec![
                mon("p", 0, 0, 1920, 1080, true),
                PhysicalMonitor {
                    dpi: 192,
                    ..mon("s", 1920, 0, 3840, 2160, false)
                },
            ]
        };
        let suppress_at = |anchor: (i32, i32)| {
            let (mut c, rx, _, t) = core(64);
            c.set_monitors(two());
            c.enter_suppress(t, anchor);
            assert!(c.mouse(mev(MouseKind::Move(anchor.0 + 10, anchor.1 + 4)), t));
            c.tick(t);
            motions(&rx)
        };
        assert_eq!(suppress_at((3000, 500)), (5, 2)); // jangkar di monitor 192 dpi
        assert_eq!(suppress_at((500, 500)), (10, 4)); // jangkar di monitor 96 dpi
        let observe = |from: (i32, i32)| {
            let (mut c, rx, _, t) = core(64);
            c.set_monitors(two());
            assert!(!c.mouse(mev(MouseKind::Move(from.0, from.1)), t));
            assert!(!c.mouse(mev(MouseKind::Move(from.0 + 10, from.1 + 4)), t));
            c.tick(t);
            motions(&rx)
        };
        assert_eq!(observe((3000, 500)), (5, 2)); // `pt` di monitor 192 dpi
        assert_eq!(observe((500, 500)), (10, 4)); // `pt` di monitor 96 dpi: 1:1
    }

    #[test]
    fn observe_auto_repeat_of_a_locally_held_key_is_not_swallowed() {
        let (mut c, _rx, _, t) = core(64);
        assert!(!c.key(kev(KEY_A, true), t));
        assert!(!c.key(kev(KEY_A, true), t)); // auto-repeat lokal: lolos
        assert!(!c.key(kev(KEY_A, false), t));
    }

    #[test]
    fn button_up_captured_in_suppress_is_swallowed_unreported_after_demotion() {
        let (mut c, rx, _, t) = core(64);
        c.enter_suppress(t, (500, 500));
        assert!(c.mouse(mev(MouseKind::Button(1, true)), t)); // tertangkap
        c.tick(t);
        assert_eq!(inputs(&drain(&rx)), vec![Input::Down(Control::Button(1))]);
        assert!(c.demote(Demote::Watchdog, t));
        drain(&rx);
        assert_eq!(c.mode(), CaptureMode::Observe);
        // Up di Observe: ditelan (Down-nya tertangkap) dan TIDAK dilaporkan
        assert!(c.mouse(mev(MouseKind::Button(1, false)), t));
        c.tick(t);
        assert!(inputs(&drain(&rx)).is_empty());
    }

    #[test]
    fn key_held_from_observe_releases_locally_after_suppress_starts() {
        let (mut c, rx, _, t) = core(64);
        assert!(!c.key(kev(KEY_A, true), t)); // lokal
        c.enter_suppress(t, (500, 500));
        assert!(c.key(kev(KEY_A, true), t)); // repeat lokal ditelan
        assert!(!c.key(kev(KEY_A, false), t)); // Up lolos: tidak tersangkut
        assert!(drain(&rx).is_empty());
    }

    #[test]
    fn suppress_motion_is_delta_from_anchor_and_keeps_it_until_release() {
        let (mut c, rx, _, t) = core(64);
        assert_eq!(c.suppress_anchor(), None);
        c.enter_suppress(t, (500, 500));
        assert_eq!(c.suppress_anchor(), Some((500, 500)));
        assert!(c.mouse(mev(MouseKind::Move(507, 496)), t));
        assert!(c.mouse(mev(MouseKind::Move(500, 500)), t)); // sudah di jangkar: delta nol
        assert_eq!(c.suppress_anchor(), Some((500, 500)));
        assert_eq!(inputs(&drain(&rx)), vec![Input::Motion { dx: 7, dy: -4 }]);
        // Pointer tidak dikirim dalam Suppress
        c.set_monitors(vec![mon("a", 0, 0, 1920, 1080, true)]);
        c.mouse(mev(MouseKind::Move(600, 600)), t);
        assert!(!drain(&rx)
            .iter()
            .any(|c| matches!(c, Captured::Pointer { .. })));
        c.enter_observe(t);
        assert_eq!(c.suppress_anchor(), None);
    }

    #[test]
    fn suppress_buttons_and_wheel() {
        let (mut c, rx, _, t) = core(64);
        assert!(!c.mouse(mev(MouseKind::Button(2, true)), t)); // lokal, Observe
        c.enter_suppress(t, (0, 0));
        assert!(!c.mouse(mev(MouseKind::Button(2, false)), t)); // Up lokal lolos
        assert!(c.mouse(mev(MouseKind::Button(1, true)), t));
        assert!(c.mouse(mev(MouseKind::Button(1, false)), t));
        assert!(c.mouse(mev(MouseKind::Wheel { dx: 120, dy: -120 }), t));
        assert!(c.mouse(mev(MouseKind::Other), t));
        c.tick(t);
        let ins = inputs(&drain(&rx));
        // Down/Up Observe tombol 2 dilaporkan lebih dulu (Observe melaporkan tombol)
        assert_eq!(ins[0], Input::Down(Control::Button(2)));
        assert!(ins.contains(&Input::Down(Control::Button(1))));
        assert!(ins.contains(&Input::Up(Control::Button(1))));
        assert!(ins.contains(&Input::Scroll { dx: 120, dy: -120 }));
        assert!(!ins.contains(&Input::Up(Control::Button(2))));
    }

    fn press_chord(c: &mut Core, t: Instant) -> bool {
        for u in [CTRL, ALT, SHIFT] {
            assert!(c.key(kev(u, true), t));
        }
        c.key(kev(ESC, true), t)
    }

    #[test]
    fn chord_demotes_to_observe_swallows_key_and_reports_only_return_local() {
        let (mut c, rx, _, t) = core(64);
        c.enter_suppress(t, (0, 0));
        assert!(press_chord(&mut c, t));
        assert_eq!(c.mode(), CaptureMode::Observe);
        assert!(c.take_restore());
        assert!(!c.take_restore());
        // auto-repeat dan Up tuts chord ditelan; Up modifier juga (lokal tak pernah melihat Down-nya)
        assert!(c.key(kev(ESC, true), t));
        assert!(c.key(kev(ESC, false), t));
        for u in [CTRL, ALT, SHIFT] {
            assert!(c.key(kev(u, false), t));
        }
        // setelah itu tuts normal lolos
        assert!(!c.key(kev(KEY_A, true), t));
        let got = drain(&rx);
        assert!(got.contains(&Captured::Chord(ChordAction::ReturnLocal)));
        assert_eq!(
            got.iter()
                .filter(|c| matches!(c, Captured::Chord(_)))
                .count(),
            1
        );
        // chord sendiri tidak pernah dilaporkan sebagai Down Esc
        assert!(!inputs(&got).contains(&Input::Down(Control::Key(ESC))));
    }

    #[test]
    fn chord_needs_exact_modifier_set_and_uses_configured_chord() {
        let (mut c, rx, st, t) = core(64);
        c.enter_suppress(t, (0, 0));
        for u in [CTRL, ALT, SHIFT, 0xe3] {
            c.key(kev(u, true), t); // + Win: himpunan lebih besar
        }
        assert!(c.key(kev(ESC, true), t));
        assert_eq!(c.mode(), CaptureMode::Suppress);
        assert!(inputs(&drain(&rx)).contains(&Input::Down(Control::Key(ESC))));
        // chord kustom Win+L, modifier sisi kanan juga dihitung
        st.lock()
            .unwrap()
            .set_chord(&Chord {
                ctrl: false,
                alt: false,
                shift: false,
                meta: true,
                key: "KeyL".into(),
            })
            .unwrap();
        let (mut c, rx, st2, t) = core(64);
        *st2.lock().unwrap() = st.lock().unwrap().clone();
        c.enter_suppress(t, (0, 0));
        c.key(kev(0xe7, true), t); // Win kanan
        assert!(c.key(kev(0x0f, true), t));
        assert_eq!(c.mode(), CaptureMode::Observe);
        assert!(drain(&rx).contains(&Captured::Chord(ChordAction::ReturnLocal)));
    }

    #[test]
    fn chord_tail_expires_so_a_lost_up_does_not_kill_the_key() {
        let (mut c, _rx, _, t) = core(64);
        c.enter_suppress(t, (0, 0));
        assert!(press_chord(&mut c, t));
        assert!(c.key(kev(ESC, true), t + Duration::from_secs(2))); // masih ekor
        assert!(!c.key(kev(ESC, true), t + Duration::from_secs(4))); // ekor habis: Down baru lolos
    }

    #[test]
    fn watchdog_demotes_once_and_only_when_set() {
        let (mut c, rx, st, t) = core(64);
        c.enter_suppress(t, (0, 0));
        assert_eq!(c.tick(t + Duration::from_secs(3600)), None);
        st.lock()
            .unwrap()
            .set_watchdog(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(c.tick(t + Duration::from_millis(1999)), None);
        assert_eq!(c.tick(t + Duration::from_secs(2)), Some(Demote::Watchdog));
        assert_eq!(c.mode(), CaptureMode::Observe);
        assert_eq!(c.tick(t + Duration::from_secs(9)), None);
        assert_eq!(
            drain(&rx),
            vec![Captured::ForceLocal(ForceReason::Watchdog)]
        );
        // enter_suppress idempoten tidak memulai ulang periode
        c.enter_suppress(t + Duration::from_secs(10), (0, 0));
        c.enter_suppress(t + Duration::from_secs(11), (0, 0));
        assert_eq!(c.tick(t + Duration::from_secs(12)), Some(Demote::Watchdog));
    }

    #[test]
    fn full_queue_coalesces_motion_keeps_essentials_and_overflows_after_250ms() {
        let (mut c, rx, _, t) = core(1);
        c.enter_suppress(t, (0, 0));
        assert!(c.key(kev(KEY_A, true), t)); // mengisi antrean (kapasitas 1)
        for i in 1..=5 {
            c.mouse(mev(MouseKind::Move(i, 0)), t); // digabung di akumulator
        }
        assert!(c.key(kev(KEY_A, false), t)); // esensial ditahan, bukan dibuang
        assert_eq!(c.tick(t + Duration::from_millis(100)), None);
        assert_eq!(
            c.tick(t + Duration::from_millis(251)),
            Some(Demote::Overflow)
        );
        let mut all = Vec::new();
        for _ in 0..10 {
            all.extend(drain(&rx));
            c.tick(t + Duration::from_millis(300));
        }
        assert_eq!(
            all,
            vec![
                Captured::Input {
                    input: Input::Down(Control::Key(KEY_A)),
                    at: t
                },
                Captured::Input {
                    input: Input::Motion { dx: 15, dy: 0 },
                    at: t
                },
                Captured::Input {
                    input: Input::Up(Control::Key(KEY_A)),
                    at: t
                },
                Captured::ForceLocal(ForceReason::Overflow),
            ]
        );
    }

    #[test]
    fn hook_loss_demotes_with_tap_timeout_and_stopped_is_queued() {
        let (mut c, rx, _, t) = core(64);
        assert!(!c.demote(Demote::TapTimeout, t)); // Observe: tak ada yang dilaporkan
        c.enter_suppress(t, (0, 0));
        assert!(c.demote(Demote::TapTimeout, t));
        c.stopped(tetituts::ports::StopReason::Fatal, t);
        assert_eq!(
            drain(&rx),
            vec![
                Captured::ForceLocal(ForceReason::TapTimeout),
                Captured::Stopped(tetituts::ports::StopReason::Fatal)
            ]
        );
    }

    #[test]
    fn seed_mods_tracks_physical_modifiers_for_the_chord() {
        let (mut c, rx, _, t) = core(64);
        c.seed_mods(0b0000_0111); // Ctrl, Shift, Alt kiri sudah tertahan
        c.enter_suppress(t, (0, 0));
        assert!(c.key(kev(ESC, true), t));
        assert_eq!(c.mode(), CaptureMode::Observe);
        assert!(drain(&rx).contains(&Captured::Chord(ChordAction::ReturnLocal)));
        c.seed_mods(0); // modifier Local dibersihkan, yang Captured (ditelan) tidak disentuh
    }

    /// `spill` membangun ulang Scroll/Pointer gabungan dengan komponen dan urutan benar.
    #[test]
    fn pump_spill_rebuilds_scroll_and_pointer_in_order() {
        let (tx, rx) = sync_channel(1);
        let t = Instant::now();
        let mut p = Pump::new(tx, t);
        let inp = |input| Captured::Input { input, at: t };
        p.essential(inp(Input::Down(Control::Key(KEY_A))), t); // mengisi antrean
        p.scroll(1, 2, t);
        p.pointer(3, 4, t);
        p.essential(inp(Input::Up(Control::Key(KEY_A))), t);
        let mut got = Vec::new();
        for _ in 0..10 {
            got.extend(rx.try_iter());
            p.flush(t);
        }
        got.extend(rx.try_iter());
        assert_eq!(
            got,
            vec![
                inp(Input::Down(Control::Key(KEY_A))),
                inp(Input::Scroll { dx: 1, dy: 2 }),
                Captured::Pointer { x: 3, y: 4, at: t },
                inp(Input::Up(Control::Key(KEY_A))),
            ]
        );
    }

    #[test]
    fn consumer_gone_is_detected() {
        let (mut c, rx, _, t) = core(1);
        drop(rx);
        c.enter_suppress(t, (0, 0));
        c.key(kev(KEY_A, true), t);
        assert!(c.consumer_gone());
    }

    #[test]
    fn modifier_release_and_reenter_suppress_clears_stale_chord_state() {
        let (mut c, rx, _, t) = core(64);
        c.enter_suppress(t, (0, 0));
        assert!(press_chord(&mut c, t));
        assert_eq!(c.mode(), CaptureMode::Observe);
        let _ = drain(&rx);
        // Lepas semua tombol chord dalam Observe -> tail menelan Up-nya.
        for u in [ESC, SHIFT, ALT, CTRL] {
            assert!(c.key(kev(u, false), t));
        }
        // Masuk Suppress lagi harus bersih: menekan ESC sendiri tidak memicu chord palsu.
        c.enter_suppress(t + Duration::from_secs(4), (0, 0));
        assert!(c.key(kev(ESC, true), t + Duration::from_secs(4)));
        assert_eq!(c.mode(), CaptureMode::Suppress);
        let got = drain(&rx);
        assert!(
            !got.contains(&Captured::Chord(ChordAction::ReturnLocal)),
            "chord palsu setelah modifier dilepas: {got:?}"
        );
        assert!(inputs(&got).contains(&Input::Down(Control::Key(ESC))));
    }
}
