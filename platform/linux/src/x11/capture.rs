//! Capture X11 (sisi pengendali): XInput2 raw events + grab pointer/keyboard di root, dibungkus
//! `InputSource` + `CaptureControl`.
//!
//! KONSTRUKTOR BEKU: `x11::capture::Source::new() -> io::Result<Source>`  (impl `InputSource`;
//! `start` -> `Box<capture::Control>`; `Control` impl `CaptureControl` lengkap termasuk
//! `set_chord`/`set_watchdog`).
//!
//! Berkas ini dikompilasi juga di host non-Linux: logika murni (chord, dekoder, pompa antrean,
//! mesin mode) tidak digerbangi; seluruh pemakaian x11rb ada di `mod xcap` di bawah
//! `#[cfg(target_os = "linux")]`.
//!
//! Mekanisme:
//! - SATU aliran event: XI2 raw (`RawKeyPress/Release`, `RawButtonPress/Release`, `RawMotion`)
//!   dipilih pada root untuk SEMUA device dan hanya salinan slave (deviceid == sourceid) yang
//!   dipakai. TEMUAN (Xvfb): server membungkam raw event salinan master selama ada grab pada
//!   master itu, tetapi raw event slave tetap sampai; karena itu gerak tetap mengalir di tepi
//!   layar dan chord tetap terdeteksi walau grab aktif atau hilang.
//! - `Observe`: tanpa grab. Hanya chord, tombol mouse dan gerak dilaporkan (tidak ditelan) dan posisi
//!   pointer (`QueryPointer`, piksel root = ruang logis `MonitorInfo` X11, skala 1:1) dikirim
//!   sebagai `Captured::Pointer`. Auto-repeat tuts tidak diteruskan (pengulangan dikelola tujuan).
//! - `Suppress`: `GrabKeyboard` + `GrabPointer` di root (owner_events=false) + kursor disembunyikan
//!   (`CursorGuard`) dan dibatasi server ke satu piksel jangkar. Event dilaporkan sebagai
//!   `Input`; aplikasi lokal tidak menerimanya. Grab sibuk -> `Err(WouldBlock)`.
//! - Chord: `Chord::matches` pada Down tuts non-modifier dengan modifier dari pelacak
//!   tuts mentah. Dalam `Suppress`: turun ke `Observe` (pointer dilepas segera), kirim HANYA
//!   `Chord(ReturnLocal)`, dan grab keyboard DIPERTAHANKAN sampai `Up` tuts chord (maks
//!   `CHORD_TAIL`) agar repeat/Up-nya tidak bocor ke aplikasi. Dalam `Observe` hanya
//!   `Chord(ReturnLocal)` dikirim (tuts tidak bisa ditelan tanpa grab).
//! - Watchdog, antrean macet > 250 ms atau backlog > `BACKLOG_MAX` (`Overflow`), dan server X yang
//!   tidak menjawab ping `GetInputFocus` > 3 dtk (`TapTimeout`) menurunkan ke `Observe` tanpa
//!   menunggu router. Koneksi X putus -> `Stopped(Fatal)` (server melepas grab sendiri).
//! - Antrean engine: hanya `try_send`; `Motion`/`Scroll`/`Pointer` digabung saat penuh, esensial
//!   ditahan berurutan di backlog (aturan `InputSource` di ports.rs).
//!
//! BATAS (dicatat untuk GF-X11): tuts media (XF86Audio*) ikut ditelan oleh `GrabKeyboard` tetapi
//! tidak diteruskan (tak punya HID usage K-1); gerakan multitouch/gesture XI2 tidak ditangkap
//! (hanya pointer master); perangkat penunjuk absolut (tablet) memberi nilai mentah absolut,
//! bukan delta; grab yang dicabut paksa server (`XF86Ungrab`) tidak dideteksi (chord tetap
//! bekerja lewat event mentah).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::BTreeSet;
use std::io;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::SyncSender;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tetituts::lease::{Control as Ctl, Input};
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, CaptureQueue as Pump, CaptureSettings, Captured, Chord,
    ChordAction, ChordMods, ForceReason, InputSource, SourceCaps,
};

#[cfg(target_os = "linux")]
use std::sync::Arc;

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("x11::capture: {what} is unsupported on this platform"),
    )
}

fn require_released(held: io::Result<bool>) -> io::Result<()> {
    if held? {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Local input is still held down",
        ));
    }
    Ok(())
}

pub(super) fn verify_anchor(anchor: (i32, i32), actual: io::Result<(i32, i32)>) -> io::Result<()> {
    if actual? != anchor {
        return Err(io::Error::other("jangkar pointer X11 bergeser"));
    }
    Ok(())
}

/// Batas antrean macet dalam `Suppress` sebelum turun ke `Observe` (`Overflow`).
const OVERFLOW_AFTER: Duration = Duration::from_millis(250);
/// Backlog esensial melewati ini -> `Overflow` (antrean tak pernah dikuras).
const BACKLOG_MAX: usize = 1024;
/// Batas keras backlog saat tidak ada yang bisa diturunkan (Observe): event baru dibuang.
const BACKLOG_HARD: usize = 65_536;
/// Lama maksimum penelanan Up/repeat tuts chord sesudah chord terdeteksi.
const CHORD_TAIL: Duration = Duration::from_secs(3);
/// Ping `GetInputFocus` tanpa jawaban selama ini (dalam `Suppress`) = server X macet.
const PING_STALL: Duration = Duration::from_secs(3);
/// Setelah koneksi putus, utas pengawas masih menguras backlog (mis. `Stopped(Fatal)` yang
/// tertahan antrean engine penuh) paling lama ini; konsumen yang tak pernah menguras tidak
/// boleh menggantung utas tanpa batas.
const LOST_DRAIN: Duration = Duration::from_secs(5);

// ------------------------------------------------------------ mesin mode (murni)

/// Sebab turun dari `Suppress` ke `Observe` tanpa menunggu router.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Demote {
    Chord,
    ScreenSaver,
    Watchdog,
    Overflow,
    /// Server X tidak menjawab ping.
    Unresponsive,
}

impl Demote {
    fn captured(self) -> Captured {
        match self {
            Demote::Chord => Captured::Chord(ChordAction::ReturnLocal),
            Demote::Watchdog => Captured::ForceLocal(ForceReason::Watchdog),
            Demote::ScreenSaver => Captured::ForceLocal(ForceReason::CompositorReleased),
            Demote::Overflow => Captured::ForceLocal(ForceReason::Overflow),
            Demote::Unresponsive => Captured::ForceLocal(ForceReason::TapTimeout),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Machine {
    mode: CaptureMode,
    since: Option<Instant>,
}

impl Machine {
    pub(crate) fn new() -> Self {
        Machine {
            mode: CaptureMode::Observe,
            since: None,
        }
    }

    pub(crate) fn mode(&self) -> CaptureMode {
        self.mode
    }

    /// Idempoten: periode `Suppress` yang berjalan tidak dimulai ulang (watchdog).
    pub(crate) fn set_suppress(&mut self, now: Instant) {
        if self.mode != CaptureMode::Suppress {
            self.mode = CaptureMode::Suppress;
            self.since = Some(now);
        }
    }

    pub(crate) fn set_observe(&mut self) {
        self.mode = CaptureMode::Observe;
        self.since = None;
    }

    /// Turun dari `Suppress`; `None` bila sudah `Observe` (tidak ada yang dilaporkan).
    pub(crate) fn demote(&mut self, why: Demote) -> Option<Captured> {
        if self.mode != CaptureMode::Suppress {
            return None;
        }
        self.set_observe();
        Some(why.captured())
    }

    /// Keputusan berkala, hanya dalam `Suppress`. Prioritas: server macet, watchdog, antrean macet.
    pub(crate) fn tick(
        &self,
        now: Instant,
        unresponsive: bool,
        stalled: Option<Duration>,
        backlog: usize,
        watchdog: Option<Duration>,
    ) -> Option<Demote> {
        if self.mode != CaptureMode::Suppress {
            return None;
        }
        if unresponsive {
            return Some(Demote::Unresponsive);
        }
        if let (Some(max), Some(since)) = (watchdog, self.since) {
            if now.saturating_duration_since(since) >= max {
                return Some(Demote::Watchdog);
            }
        }
        if stalled.is_some_and(|s| s >= OVERFLOW_AFTER) || backlog > BACKLOG_MAX {
            return Some(Demote::Overflow);
        }
        None
    }
}

// ------------------------------------------------------------ dekoder event (murni)

/// Event mentah yang sudah diterjemahkan dari XI2 (tuts sudah menjadi HID usage).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Raw {
    Key {
        usage: u16,
        down: bool,
        repeat: bool,
    },
    /// Nomor tombol X11 (1 kiri, 2 tengah, 3 kanan, 4..7 scroll, 8+ tambahan).
    Button { button: u8, down: bool },
    /// Delta mentah (bisa pecahan).
    Motion { dx: f64, dy: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Out {
    Input(Input),
    /// Chord terdeteksi (pemanggil memutuskan: turun bila `Suppress`, lalu kirim `Chord`).
    Chord,
}

fn is_modifier(usage: u16) -> bool {
    (0xe0..=0xe7).contains(&usage)
}

fn clamp_i32(v: f64) -> i32 {
    v.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

#[derive(Debug, Default)]
pub(crate) struct Decoder {
    /// Modifier (HID 0xe0..=0xe7) yang sedang tertahan.
    mods: BTreeSet<u16>,
    /// Tuts chord yang ditelan sampai `Up`-nya (atau batas waktu): (usage, tenggat, ekor-grab).
    /// `ekor-grab` = chord terdeteksi dalam `Suppress`, grab keyboard dipertahankan sampai `Up`.
    swallow: Option<(u16, Instant, bool)>,
    /// Sisa pecahan gerak yang belum menjadi piksel utuh.
    rem: (f64, f64),
}

impl Decoder {
    /// ChordMods dari modifier tertahan, tanpa memandang sisi.
    pub(crate) fn mods(&self) -> ChordMods {
        let any = |l: u16, r: u16| self.mods.contains(&l) || self.mods.contains(&r);
        ChordMods {
            ctrl: any(0xe0, 0xe4),
            shift: any(0xe1, 0xe5),
            alt: any(0xe2, 0xe6),
            meta: any(0xe3, 0xe7),
        }
    }

    /// Sinkronkan pelacak dengan keadaan tuts fisik (mis. `QueryKeymap`).
    pub(crate) fn reseed(&mut self, held_usages: impl IntoIterator<Item = u16>) {
        self.mods = held_usages
            .into_iter()
            .filter(|&u| is_modifier(u))
            .collect();
    }

    /// Ekor chord yang masih butuh grab keyboard.
    pub(crate) fn holds_grab(&self) -> bool {
        self.swallow.is_some_and(|(_, _, grab)| grab)
    }

    pub(crate) fn reset_rem(&mut self) {
        self.rem = (0.0, 0.0);
    }

    pub(crate) fn end_swallow(&mut self) {
        self.swallow = None;
    }

    /// Akhiri penelanan yang lewat batas; `true` bila berakhir.
    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        if self.swallow.is_some_and(|(_, until, _)| now >= until) {
            self.swallow = None;
            return true;
        }
        false
    }

    /// Batas waktu penelanan berikutnya.
    pub(crate) fn swallow_deadline(&self) -> Option<Instant> {
        self.swallow.map(|(_, until, _)| until)
    }

    /// `suppress`: tuts bisa ditelan (grab aktif). Mengembalikan `true` bila ada gerak.
    pub(crate) fn decode(
        &mut self,
        chord: &Chord,
        suppress: bool,
        raw: Raw,
        now: Instant,
        out: &mut dyn FnMut(Out),
    ) -> bool {
        match raw {
            Raw::Key {
                usage,
                down,
                repeat,
            } => {
                if self.swallow.is_some_and(|(u, _, _)| u == usage) {
                    // Repeat/Up tuts chord: ditelan (Up mengakhiri penelanan).
                    if !down {
                        self.swallow = None;
                    }
                    return false;
                }
                if down {
                    if repeat {
                        return false; // pengulangan dikelola tujuan
                    }
                    if is_modifier(usage) {
                        self.mods.insert(usage);
                    } else if chord.matches(self.mods(), usage) {
                        // Up/repeat ditelan di kedua mode; hanya `Suppress` yang punya grab.
                        self.swallow = Some((usage, now + CHORD_TAIL, suppress));
                        out(Out::Chord);
                        return false;
                    }
                    out(Out::Input(Input::Down(Ctl::Key(usage))));
                } else {
                    self.mods.remove(&usage);
                    out(Out::Input(Input::Up(Ctl::Key(usage))));
                }
                false
            }
            Raw::Button { button, down } => {
                match button {
                    4..=7 => {
                        // Scroll lama: hanya Press (Release diabaikan). K-1: positif = kiri/atas.
                        if down {
                            let (dx, dy) = match button {
                                4 => (0, 120),
                                5 => (0, -120),
                                6 => (120, 0),
                                _ => (-120, 0),
                            };
                            out(Out::Input(Input::Scroll { dx, dy }));
                        }
                    }
                    b => {
                        if let Some(k) = super::keymap::button_from_logical(b) {
                            out(Out::Input(if down {
                                Input::Down(Ctl::Button(k))
                            } else {
                                Input::Up(Ctl::Button(k))
                            }));
                        }
                    }
                }
                false
            }
            Raw::Motion { dx, dy } => {
                self.rem.0 += dx;
                self.rem.1 += dy;
                let (ix, iy) = (self.rem.0.trunc(), self.rem.1.trunc());
                self.rem.0 -= ix;
                self.rem.1 -= iy;
                if ix != 0.0 || iy != 0.0 {
                    out(Out::Input(Input::Motion {
                        dx: clamp_i32(ix),
                        dy: clamp_i32(iy),
                    }));
                }
                true
            }
        }
    }
}

/// Delta sumbu `axis` dari nilai valuator XI2: `mask` = bitmask valuator yang ada (kata 32-bit),
/// `values` = nilai untuk bit yang menyala, berurutan naik. `None` bila sumbu tidak ada.
pub(crate) fn valuator(mask: &[u32], values: &[f64], axis: usize) -> Option<f64> {
    let bit = |i: usize| mask.get(i / 32).is_some_and(|w| w >> (i % 32) & 1 != 0);
    if !bit(axis) {
        return None;
    }
    let idx = (0..axis).filter(|&i| bit(i)).count();
    values.get(idx).copied()
}

// ------------------------------------------------------------ keadaan bersama

/// Seluruh keadaan capture di bawah SATU kunci. Panggilan X yang memblokir (roundtrip) tidak
/// boleh dilakukan sambil memegang kunci ini; permintaan tanpa balasan (ungrab) boleh.
pub(crate) struct Core {
    pub(crate) ctl: CaptureSettings,
    pub(crate) machine: Machine,
    pub(crate) decoder: Decoder,
    pub(crate) pump: Pump,
    /// Grab keyboard/pointer yang sedang dipegang koneksi kita.
    pub(crate) kb_held: bool,
    pub(crate) ptr_held: bool,
    // Extended X request sequence of the last successful synchronous grab.
    first_grab_sequence: u64,
    // A late release for this grab must never wake the display or move
    // the pointer over a lock screen. Only a new successful grab resets it.
    skip_release_warp: bool,
    /// Sumber sudah berhenti (stop, koneksi putus, konsumen hilang).
    pub(crate) stopped: bool,
    /// Berhenti karena koneksi putus: `Stopped(Fatal)` harus sampai, jadi utas pengawas menguras dulu.
    pub(crate) lost: bool,
    #[cfg(target_os = "linux")]
    pub(crate) cursor: Option<(super::cursor::CursorGuard, u32)>,
}

impl Core {
    pub(crate) fn new(tx: SyncSender<Captured>) -> Self {
        Core {
            ctl: CaptureSettings::default(),
            machine: Machine::new(),
            decoder: Decoder::default(),
            pump: Pump::new(tx, Instant::now()).with_backlog_limit(BACKLOG_HARD),
            kb_held: false,
            ptr_held: false,
            first_grab_sequence: 0,
            skip_release_warp: false,
            stopped: false,
            lost: false,
            #[cfg(target_os = "linux")]
            cursor: None,
        }
    }

    fn enter_suppress(&mut self, first: u64, now: Instant) {
        self.decoder = Decoder::default();
        self.pump.mode_boundary();
        self.first_grab_sequence = first;
        self.skip_release_warp = false;
        self.machine.set_suppress(now);
    }

    fn enter_observe(&mut self) {
        if self.suppress() {
            self.pump.mode_boundary();
        }
        self.machine.set_observe();
        self.decoder.reset_rem();
    }

    pub(crate) fn suppress(&self) -> bool {
        self.machine.mode() == CaptureMode::Suppress
    }

    /// Grab keyboard harus dipegang: `Suppress`, atau ekor chord (Up tuts chord belum tiba).
    pub(crate) fn want_kb(&self) -> bool {
        self.suppress() || self.decoder.holds_grab()
    }

    pub(crate) fn want_ptr(&self) -> bool {
        self.suppress()
    }

    fn on_x_raw(&mut self, sequence: u64, raw: Raw, now: Instant) -> (Option<Demote>, bool) {
        if sequence < self.first_grab_sequence {
            return (None, false);
        }
        self.on_raw(raw, now)
    }

    /// Terjemahkan satu event mentah. Mengembalikan (penurunan yang diminta, ada gerak).
    /// `Chord` dalam `Suppress` diminta sebagai `Demote::Chord` (pemanggil melepas grab lalu
    /// memanggil [`Core::report`]); dalam `Observe` langsung dikirim.
    pub(crate) fn on_raw(&mut self, raw: Raw, now: Instant) -> (Option<Demote>, bool) {
        let suppress = self.suppress();
        let mut chord = false;
        let Core {
            ctl, decoder, pump, ..
        } = self;
        let moved = decoder.decode(ctl.chord(), suppress, raw, now, &mut |o| match o {
            Out::Chord => chord = true,
            Out::Input(Input::Down(Ctl::Key(_)) | Input::Up(Ctl::Key(_))) if !suppress => {}
            Out::Input(input) => pump.input(input, now),
        });
        if !chord {
            return (None, moved);
        }
        if suppress {
            (Some(Demote::Chord), moved)
        } else {
            self.pump
                .push(Captured::Chord(ChordAction::ReturnLocal), now);
            (None, moved)
        }
    }

    fn anchor_failure(
        &mut self,
        anchor: (i32, i32),
        actual: io::Result<(i32, i32)>,
        raws: &[(u64, Raw)],
        now: Instant,
    ) -> Option<Captured> {
        verify_anchor(anchor, actual).err()?;
        let report = self.begin_demote(Demote::Watchdog)?;
        // Batch gagal tidak boleh diteruskan, tetapi Observe perlu modifier yang aktual.
        for &(sequence, raw) in raws {
            if sequence >= self.first_grab_sequence
                && matches!(raw, Raw::Key { usage, .. } if is_modifier(usage))
            {
                self.decoder
                    .decode(self.ctl.chord(), false, raw, now, &mut |_| {});
            }
        }
        Some(report)
    }

    /// Mulai turun (`Observe`); `Some(laporan)` bila memang turun. Pemanggil melepas grab LALU
    /// memanggil [`Core::report`] (input lokal pulih sebelum engine tahu).
    pub(crate) fn begin_demote(&mut self, why: Demote) -> Option<Captured> {
        let event = self.machine.demote(why)?;
        self.pump.mode_boundary();
        Some(event)
    }

    pub(crate) fn report(&mut self, c: Captured, now: Instant) {
        self.pump.push(c, now);
    }

    /// Keputusan berkala untuk `Suppress`.
    pub(crate) fn tick(&self, now: Instant, unresponsive: bool) -> Option<Demote> {
        self.machine.tick(
            now,
            unresponsive,
            self.pump.stalled_for(now),
            self.pump.backlog_len(),
            self.ctl.watchdog(),
        )
    }

    /// Kapan utas pengawas harus bangun berikutnya.
    pub(crate) fn next_wake(&self, now: Instant) -> Duration {
        let mut wait = Duration::from_millis(500);
        if self.pump.pending() {
            wait = wait.min(Duration::from_millis(5));
        }
        if self.suppress() {
            wait = wait.min(Duration::from_millis(100));
            if let (Some(max), Some(since)) = (self.ctl.watchdog(), self.machine.since) {
                wait = wait.min((since + max).saturating_duration_since(now));
            }
        }
        if let Some(d) = self.decoder.swallow_deadline() {
            wait = wait.min(d.saturating_duration_since(now));
        }
        wait.max(Duration::from_millis(1))
    }
}

pub(crate) struct Shared {
    pub(crate) core: Mutex<Core>,
    pub(crate) cv: Condvar,
    #[cfg(target_os = "linux")]
    transition: Mutex<()>,
    pub(crate) stop: AtomicBool,
    /// Awal ping `GetInputFocus` yang belum dijawab (server macet bila terlalu lama).
    pub(crate) ping_since: Mutex<Option<Instant>>,
}

impl Shared {
    pub(crate) fn new(tx: SyncSender<Captured>) -> Self {
        Shared {
            core: Mutex::new(Core::new(tx)),
            cv: Condvar::new(),
            #[cfg(target_os = "linux")]
            transition: Mutex::new(()),
            stop: AtomicBool::new(false),
            ping_since: Mutex::new(None),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Koneksi X putus: server sudah melepas grab; laporkan `Stopped(Fatal)`.
    pub(crate) fn lost(&self) {
        // The timer reads stop and the fatal backlog under this lock. It must
        // never see stop=true before the lost event has been queued.
        let mut g = self.lock();
        if self.stop.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return; // berhenti atas permintaan
        }
        g.stopped = true;
        g.lost = true;
        g.machine.set_observe();
        g.decoder.end_swallow();
        g.kb_held = false;
        g.ptr_held = false;
        #[cfg(target_os = "linux")]
        {
            g.cursor = None;
        }
        g.report(
            Captured::Stopped(tetituts::ports::StopReason::Fatal),
            Instant::now(),
        );
        drop(g);
        self.cv.notify_all();
    }

    /// Boleh utas pengawas keluar? Setelah `stop`: segera, kecuali berhenti karena koneksi putus
    /// dan backlog (`Stopped(Fatal)`) belum terkirim; itu dikuras sampai `LOST_DRAIN`.
    pub(crate) fn timer_done(
        &self,
        g: &Core,
        now: Instant,
        drain_until: &mut Option<Instant>,
    ) -> bool {
        if !self.stop.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        if !g.lost || g.pump.is_disconnected() || !g.pump.pending() {
            return true;
        }
        now >= *drain_until.get_or_insert(now + LOST_DRAIN)
    }

    pub(crate) fn unresponsive(&self, now: Instant) -> bool {
        self.ping_since
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| now.saturating_duration_since(t) > PING_STALL)
    }
}

// ------------------------------------------------------------ Source / Control

pub struct Source {
    _private: (),
}

impl Source {
    pub fn new() -> io::Result<Source> {
        Ok(Source { _private: () })
    }
}

impl InputSource for Source {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        }
    }

    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        #[cfg(target_os = "linux")]
        {
            Ok(Box::new(xcap::start(events)?))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = events;
            Err(unsupported("start"))
        }
    }
}

/// Kendali capture. Dibuat BARU per `start` (chord bawaan, watchdog `None`).
pub struct Control {
    shared: std::sync::Arc<Shared>,
    #[cfg(target_os = "linux")]
    x: Option<xcap::Side>,
}

impl Control {
    /// Kendali tanpa backend X (hanya status chord/watchdog; konsumen event sudah tiada).
    pub fn new() -> Control {
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        Control {
            shared: std::sync::Arc::new(Shared::new(tx)),
            #[cfg(target_os = "linux")]
            x: None,
        }
    }

    /// Chord yang berlaku sekarang.
    pub fn chord(&self) -> Chord {
        self.shared.lock().ctl.chord().clone()
    }

    /// Watchdog yang berlaku sekarang.
    pub fn watchdog(&self) -> Option<Duration> {
        self.shared.lock().ctl.watchdog()
    }

    /// Mode aktual (turun otomatis tercermin di sini).
    pub fn mode(&self) -> CaptureMode {
        self.shared.lock().machine.mode()
    }

    fn shutdown(&self) {
        #[cfg(target_os = "linux")]
        if let Some(x) = &self.x {
            x.shutdown(&self.shared);
        }
    }
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl CaptureControl for Control {
    fn suppress_started_at(&self) -> Option<Instant> {
        self.shared.lock().machine.since
    }

    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(x) = &self.x {
            return x.set_mode(&self.shared, mode);
        }
        match mode {
            CaptureMode::Observe => Ok(()),
            CaptureMode::Suppress => Err(unsupported("set_mode(Suppress)")),
        }
    }

    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        // caps().barriers == false -> tanpa efek (seperti macOS).
        Ok(())
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        if activation.is_some() {
            return Ok(()); // backend pointer_observe tak punya aktivasi: pelepasan lama diabaikan
        }
        self.set_mode(CaptureMode::Observe)?;
        if self.shared.lock().skip_release_warp {
            return Ok(());
        }
        match at {
            Some((x, y)) => self.warp(x, y),
            None => Ok(()),
        }
    }

    fn warp(&self, x: i32, y: i32) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(x_side) = &self.x {
            return x_side.warp(&self.shared, x, y);
        }
        let _ = (x, y);
        Err(unsupported("warp"))
    }

    fn any_held(&self) -> io::Result<bool> {
        #[cfg(target_os = "linux")]
        if let Some(x) = &self.x {
            return x.any_held(&self.shared);
        }
        Ok(false)
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        self.shared.lock().ctl.set_chord(chord)
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        self.shared.lock().ctl.set_watchdog(max)?;
        self.shared.cv.notify_all(); // utas pengawas menghitung ulang tenggat
        Ok(())
    }

    fn stop(self: Box<Self>) {
        self.shutdown();
    }
}

// ------------------------------------------------------------ backend X (hanya Linux)

#[cfg(target_os = "linux")]
mod xcap {
    use super::super::cursor::{self, CursorGuard};
    use super::super::keymap;
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::Ordering;
    use std::thread::JoinHandle;
    use x11rb::connection::Connection;
    use x11rb::protocol::screensaver::{self, ConnectionExt as _};
    use x11rb::protocol::xinput::{
        ConnectionExt as _, Device, DeviceType, EventMask as XiMask, KeyEventFlags, XIEventMask,
    };
    use x11rb::protocol::xkb::{ConnectionExt as _, NameDetail, ID};
    use x11rb::protocol::xproto::{
        Allow, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, GrabMode,
        GrabStatus, Window, WindowClass,
    };
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;
    use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME};

    /// `XIAllDevices`. Raw event milik master device DIBUNGKAM server selama ada grab pada master
    /// itu (terukur di Xvfb); raw event milik slave device (deviceid == sourceid) tetap sampai.
    /// Jadi kita memilih semua device dan hanya menerima salinan slave (lihat `raw_of`).
    const ALL_DEVICES: u16 = 0;

    fn x_err(what: &str, e: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!("x11::capture: {what}: {e}"))
    }

    /// Sisi X dari satu capture: koneksi bersama (dipakai utas event/pengawas/ping dan metode
    /// kendali), jendela pembangun-bangun, dan utas.
    pub(super) struct Side {
        pub(super) conn: Arc<RustConnection>,
        root: Window,
        wake: Window,
        screen_saver: bool,
        threads: Mutex<Vec<JoinHandle<()>>>,
        done: AtomicBool,
    }

    pub(super) fn start(events: SyncSender<Captured>) -> io::Result<Control> {
        let (conn, screen) = cursor::connect_local()?;
        let refuse = |m: &str| io::Error::new(io::ErrorKind::Unsupported, m.to_string());
        if conn
            .query_extension(b"XWAYLAND")
            .map_err(|e| x_err("QueryExtension", e))?
            .reply()
            .map_err(|e| x_err("QueryExtension", e))?
            .present
        {
            return Err(refuse("XWayland cannot provide native X11 input capture"));
        }
        let xi = conn
            .xinput_xi_query_version(2, 0)
            .map_err(|e| x_err("XIQueryVersion", e))?
            .reply()
            .map_err(|_| refuse("Input capture requires XInput2"))?;
        if xi.major_version < 2 {
            return Err(refuse("Input capture requires XInput2"));
        }
        let xkb = conn
            .xkb_use_extension(1, 0)
            .map_err(|e| x_err("XkbUseExtension", e))?
            .reply()
            .map_err(|e| x_err("XkbUseExtension", e))?;
        if !xkb.supported {
            return Err(refuse("Physical key names require XKB"));
        }
        let names = conn
            .xkb_get_names(ID::USE_CORE_KBD.into(), NameDetail::KEY_NAMES)
            .map_err(|e| x_err("XkbGetNames", e))?
            .reply()
            .map_err(|e| x_err("XkbGetNames", e))?;
        let first = names.first_key;
        let usage_by_code = keymap::usage_by_keycode(
            names
                .value_list
                .key_names
                .ok_or_else(|| x_err("XkbGetNames", "Missing key names"))?
                .into_iter()
                .enumerate()
                .filter_map(|(i, k)| Some((u8::try_from(usize::from(first) + i).ok()?, k.name))),
        );
        let root = conn.setup().roots[screen].root;
        // Some lockers need the keyboard and pointer before they notify
        // logind. Subscribe on the capture connection so we can give both
        // grabs back without waiting for the desktop session to lock.
        let screen_saver = match conn.screensaver_query_version(1, 1) {
            Err(x11rb::errors::ConnectionError::UnsupportedExtension) => false,
            result => {
                result
                    .map_err(|e| x_err("ScreenSaverQueryVersion", e))?
                    .reply()
                    .map_err(|e| x_err("ScreenSaverQueryVersion", e))?;
                conn.screensaver_select_input(root, screensaver::Event::NOTIFY_MASK)
                    .map_err(|e| x_err("ScreenSaverSelectInput", e))?
                    .check()
                    .map_err(|e| x_err("ScreenSaverSelectInput", e))?;
                true
            }
        };
        let wake = conn.generate_id().map_err(|e| x_err("generate_id", e))?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            wake,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .map_err(|e| x_err("CreateWindow", e))?
        .check()
        .map_err(|e| x_err("CreateWindow", e))?;
        conn.xinput_xi_select_events(
            root,
            &[XiMask {
                deviceid: ALL_DEVICES,
                mask: vec![
                    XIEventMask::RAW_KEY_PRESS
                        | XIEventMask::RAW_KEY_RELEASE
                        | XIEventMask::RAW_BUTTON_PRESS
                        | XIEventMask::RAW_BUTTON_RELEASE
                        | XIEventMask::RAW_MOTION,
                ],
            }],
        )
        .map_err(|e| x_err("XISelectEvents", e))?
        .check()
        .map_err(|e| x_err("XISelectEvents", e))?;

        // Slave XTEST dikenali sekali saat start (id perangkat virtual tetap selama server hidup).
        let xtest = Arc::new(xtest_slaves(&conn));
        let conn = Arc::new(conn);
        let shared = Arc::new(Shared::new(events));
        let codes = Arc::new(usage_by_code);
        let side = Side {
            conn: conn.clone(),
            root,
            wake,
            screen_saver,
            threads: Mutex::new(Vec::new()),
            done: AtomicBool::new(false),
        };
        {
            let mut g = shared.lock();
            g.decoder.reseed(held_usages(&conn, &codes)?);
        }
        let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
            std::thread::Builder::new()
                .name(name.into())
                .spawn(f)
                .map_err(|e| x_err("utas", e))
        };
        let handles = vec![
            spawn("tetituts-x11-capture", {
                let (sh, c, codes) = (shared.clone(), conn.clone(), codes.clone());
                Box::new(move || event_loop(&sh, &c, root, wake, &codes, &xtest))
            })?,
            spawn("tetituts-x11-timer", {
                let (sh, c) = (shared.clone(), conn.clone());
                Box::new(move || timer_loop(&sh, &c, root, wake))
            })?,
            spawn("tetituts-x11-ping", {
                let (sh, c) = (shared.clone(), conn.clone());
                Box::new(move || ping_loop(&sh, &c))
            })?,
        ];
        *side.threads.lock().unwrap_or_else(|e| e.into_inner()) = handles;
        Ok(Control {
            shared,
            x: Some(side),
        })
    }

    /// `sourceid` slave "Virtual core XTEST pointer/keyboard" (lewat sinilah `inject::Sink` menyuntik).
    fn xtest_slaves(conn: &RustConnection) -> Vec<u16> {
        let Ok(reply) = conn
            .xinput_xi_query_device(Device::ALL)
            .map_err(drop)
            .and_then(|c| c.reply().map_err(drop))
        else {
            return Vec::new();
        };
        reply
            .infos
            .iter()
            .filter(|d| {
                d.type_ == DeviceType::SLAVE_POINTER || d.type_ == DeviceType::SLAVE_KEYBOARD
            })
            .filter(|d| d.name.ends_with(b" XTEST pointer") || d.name.ends_with(b" XTEST keyboard"))
            .map(|d| d.deviceid)
            .collect()
    }

    /// Tuts yang sedang tertahan (HID) dari `QueryKeymap`.
    fn held_usages(conn: &RustConnection, codes: &BTreeMap<u8, u16>) -> io::Result<Vec<u16>> {
        let reply = conn
            .query_keymap()
            .map_err(|e| x_err("QueryKeymap", e))?
            .reply()
            .map_err(|e| x_err("QueryKeymap", e))?;
        let mut out = Vec::new();
        for (byte, bits) in reply.keys.iter().enumerate() {
            for bit in 0..8 {
                if bits >> bit & 1 != 0 {
                    if let Some(&u) = codes.get(&((byte * 8 + bit) as u8)) {
                        out.push(u);
                    }
                }
            }
        }
        Ok(out)
    }

    fn fp(v: &x11rb::protocol::xinput::Fp3232) -> f64 {
        f64::from(v.integral) + f64::from(v.frac) / 4_294_967_296.0
    }

    /// Satu event X -> `Raw` (tuts tak dipetakan, tombol/gerak tanpa sumbu: `None`).
    ///
    /// Event slave XTEST dibuang selama `inject::own_injection_active()` (injeksi `Sink` sendiri
    /// tidak dicapture ulang, paritas TAG macOS/Windows; GF-X11.2). Input fisik (slave lain)
    /// tak pernah terpengaruh.
    /// ponytail: jendela waktu, bukan asal per event (XI2 raw tak membawanya): injeksi XTEST klien
    /// lain (xdotool, onboard) yang jatuh dalam jendela yang sama ikut terbuang; sebaliknya, bila
    /// utas ini tertinggal > ekor 200 ms (beban/swap), injeksi terakhir sendiri bisa tercapture ulang.
    fn raw_of(ev: &Event, codes: &BTreeMap<u8, u16>, xtest: &[u16]) -> Option<Raw> {
        let source = match ev {
            Event::XinputRawKeyPress(e) | Event::XinputRawKeyRelease(e) => e.sourceid,
            Event::XinputRawButtonPress(e) | Event::XinputRawButtonRelease(e) => e.sourceid,
            Event::XinputRawMotion(e) => e.sourceid,
            _ => return None,
        };
        if xtest.contains(&source) && super::super::inject::own_injection_active() {
            return None;
        }
        let key = |detail: u32, down: bool, flags: KeyEventFlags| {
            let usage = *codes.get(&u8::try_from(detail).ok()?)?;
            Some(Raw::Key {
                usage,
                down,
                repeat: u32::from(flags) & u32::from(KeyEventFlags::KEY_REPEAT) != 0,
            })
        };
        // Salinan master (deviceid != sourceid) dibuang agar tiap event hanya dihitung sekali.
        let slave = |device: u16, source: u16| device == source;
        match ev {
            Event::XinputRawKeyPress(e) if slave(e.deviceid, e.sourceid) => {
                key(e.detail, true, e.flags)
            }
            Event::XinputRawKeyRelease(e) if slave(e.deviceid, e.sourceid) => {
                key(e.detail, false, e.flags)
            }
            Event::XinputRawButtonPress(e) if slave(e.deviceid, e.sourceid) => Some(Raw::Button {
                button: u8::try_from(e.detail).ok()?,
                down: true,
            }),
            Event::XinputRawButtonRelease(e) if slave(e.deviceid, e.sourceid) => {
                Some(Raw::Button {
                    button: u8::try_from(e.detail).ok()?,
                    down: false,
                })
            }
            Event::XinputRawMotion(e) if slave(e.deviceid, e.sourceid) => {
                let raw: Vec<f64> = e.axisvalues_raw.iter().map(fp).collect();
                let dx = valuator(&e.valuator_mask, &raw, 0);
                let dy = valuator(&e.valuator_mask, &raw, 1);
                (dx.is_some() || dy.is_some()).then(|| Raw::Motion {
                    dx: dx.unwrap_or(0.0),
                    dy: dy.unwrap_or(0.0),
                })
            }
            _ => None,
        }
    }

    /// Lepas grab yang tak lagi diinginkan (`want_*`), tanpa balasan (aman dipegang bersama kunci).
    pub(super) fn release_excess(g: &mut Core, conn: &RustConnection) {
        if g.kb_held && !g.want_kb() {
            let _ = conn.ungrab_keyboard(CURRENT_TIME);
            g.kb_held = false;
        }
        if g.ptr_held && !g.want_ptr() {
            let _ = conn.ungrab_pointer(CURRENT_TIME);
            g.ptr_held = false;
        }
        if !g.want_ptr() {
            g.cursor = None; // Drop: tampilkan kursor
        }
        let _ = conn.flush();
    }

    /// Turun ke `Observe`: lepas grab dulu, baru laporkan.
    fn demote(g: &mut Core, conn: &RustConnection, why: Demote, now: Instant) {
        if let Some(c) = g.begin_demote(why) {
            release_excess(g, conn);
            g.report(c, now);
        }
    }

    /// Berhenti total: lepas semua dan bangunkan utas event.
    fn halt(sh: &Shared, g: &mut Core, conn: &RustConnection, wake: Window) {
        sh.stop.store(true, Ordering::SeqCst);
        g.stopped = true;
        g.machine.set_observe();
        g.decoder.end_swallow();
        release_excess(g, conn);
        g.cursor = None;
        let ev =
            ClientMessageEvent::new(32, wake, x11rb::protocol::xproto::AtomEnum::STRING, [0; 5]);
        let _ = conn.send_event(false, wake, EventMask::NO_EVENT, ev);
        let _ = conn.flush();
        sh.cv.notify_all();
    }

    fn event_loop(
        sh: &Shared,
        conn: &RustConnection,
        root: Window,
        wake: Window,
        codes: &BTreeMap<u8, u16>,
        xtest: &[u16],
    ) {
        loop {
            let first = match conn.wait_for_event_with_sequence() {
                Ok(e) => e,
                Err(_) => return sh.lost(),
            };
            let mut raws = Vec::new();
            let mut ev = first;
            let mut saver_started = false;
            // Bound each batch even under a continuous stream of motion.
            // A saver activation is a boundary. Never forward the rest of
            // this batch or hold a chord's keyboard grab over that boundary.
            const EVENTS_PER_BATCH: usize = 256;
            for count in 1..=EVENTS_PER_BATCH {
                let (e, sequence) = ev;
                if matches!(e, Event::ScreensaverNotify(ref n)
                    if n.root == root && matches!(n.state, screensaver::State::ON | screensaver::State::CYCLE))
                {
                    saver_started = true;
                    break;
                }
                raws.extend(raw_of(&e, codes, xtest).map(|raw| (sequence, raw)));
                if count == EVENTS_PER_BATCH {
                    break;
                }
                ev = match conn.poll_for_event_with_sequence() {
                    Ok(Some(next)) => next,
                    Ok(None) => break,
                    Err(_) => return sh.lost(),
                };
            }
            if sh.stop.load(Ordering::SeqCst) {
                return;
            }
            let _transition = sh.transition.lock().unwrap_or_else(|e| e.into_inner());
            if saver_started {
                let mut g = sh.lock();
                g.decoder.end_swallow();
                // WarpPointer resets the X server's idle timer even when the
                // coordinates are unchanged. Ignore delayed cursor restores.
                g.skip_release_warp = true;
                let report = g.begin_demote(Demote::ScreenSaver);
                release_excess(&mut g, conn);
                if let Some(event) = report {
                    g.report(event, Instant::now());
                }
                continue;
            }
            // Verify before forwarding this batch. The timer may still demote during the query.
            let anchor = {
                let g = sh.lock();
                g.cursor
                    .as_ref()
                    .filter(|_| {
                        raws.iter().any(|(seq, raw)| {
                            *seq >= g.first_grab_sequence && matches!(raw, Raw::Motion { .. })
                        })
                    })
                    .map(|(cursor, window)| (cursor.anchor(), *window))
            };
            if let Some((anchor, window)) = anchor {
                let actual = cursor::confined_position(conn, root, window, anchor);
                let mut g = sh.lock();
                let now = Instant::now();
                if let Some(report) = g.anchor_failure(anchor, actual, &raws, now) {
                    release_excess(&mut g, conn);
                    g.report(report, now);
                    continue;
                }
            }
            let mut moved = false;
            let suppressing = {
                let mut g = sh.lock();
                let now = Instant::now();
                for (sequence, raw) in raws {
                    let (d, m) = g.on_x_raw(sequence, raw, now);
                    moved |= m;
                    if let Some(why) = d {
                        demote(&mut g, conn, why, now);
                    }
                    // Up tuts chord / batas ekor: lepas grab keyboard yang tak diperlukan lagi.
                    release_excess(&mut g, conn);
                }
                if g.pump.is_disconnected() {
                    halt(sh, &mut g, conn, wake);
                    return;
                }
                if let Some(why) = g.tick(now, sh.unresponsive(now)) {
                    demote(&mut g, conn, why, now);
                }
                g.suppress()
            };
            if moved && !suppressing {
                // Posisi pointer (roundtrip) di luar kunci; hanya dilaporkan dalam Observe.
                let pos = conn
                    .query_pointer(root)
                    .map_err(drop)
                    .and_then(|c| c.reply().map_err(drop));
                if let Ok(p) = pos {
                    let mut g = sh.lock();
                    if !g.suppress() {
                        g.pump
                            .pointer(i32::from(p.root_x), i32::from(p.root_y), Instant::now());
                    }
                }
            }
        }
    }

    /// Utas pengawas: kuras backlog yang tertahan, tenggat watchdog/overflow/ekor chord.
    fn timer_loop(sh: &Shared, conn: &RustConnection, _root: Window, wake: Window) {
        let mut g = sh.lock();
        let mut drain_until = None;
        loop {
            let now = Instant::now();
            if sh.timer_done(&g, now, &mut drain_until) {
                return;
            }
            if g.decoder.expire(now) {
                release_excess(&mut g, conn);
            }
            g.pump.flush(now);
            if g.pump.is_disconnected() {
                halt(sh, &mut g, conn, wake);
                return;
            }
            if let Some(why) = g.tick(now, sh.unresponsive(now)) {
                demote(&mut g, conn, why, now);
            }
            let wait = g.next_wake(Instant::now());
            g = sh
                .cv
                .wait_timeout(g, wait)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Utas ping: dalam `Suppress`, `GetInputFocus` tiap detik; jawaban yang tak datang membuat
    /// `unresponsive` menyala (dinilai utas pengawas).
    fn ping_loop(sh: &Shared, conn: &RustConnection) {
        loop {
            std::thread::park_timeout(Duration::from_secs(1));
            if sh.stop.load(Ordering::SeqCst) {
                return;
            }
            if !sh.lock().suppress() {
                continue;
            }
            *sh.ping_since.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            let ok = conn
                .get_input_focus()
                .map(|c| c.reply().is_ok())
                .unwrap_or(false);
            *sh.ping_since.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if !ok {
                return; // koneksi putus: utas event melaporkannya
            }
        }
    }

    fn grab_err(what: &str, status: GrabStatus) -> io::Error {
        let kind = if status == GrabStatus::NOT_VIEWABLE {
            io::ErrorKind::Other
        } else {
            io::ErrorKind::WouldBlock // sibuk/beku/waktu tak sah: coba lagi nanti
        };
        io::Error::new(
            kind,
            format!("x11::capture: the server rejected {what} ({status:?})"),
        )
    }

    impl Side {
        fn alive(&self, sh: &Shared) -> io::Result<()> {
            if sh.lock().stopped {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "x11::capture: the source has stopped",
                ));
            }
            Ok(())
        }

        pub(super) fn set_mode(&self, sh: &Shared, mode: CaptureMode) -> io::Result<()> {
            let _transition = sh.transition.lock().unwrap_or_else(|e| e.into_inner());
            self.alive(sh)?;
            match mode {
                CaptureMode::Observe => {
                    let mut g = sh.lock();
                    g.enter_observe();
                    release_excess(&mut g, &self.conn);
                    drop(g);
                    sh.cv.notify_all();
                    Ok(())
                }
                CaptureMode::Suppress => self.suppress(sh),
            }
        }

        fn suppress(&self, sh: &Shared) -> io::Result<()> {
            {
                let g = sh.lock();
                if g.suppress() {
                    return Ok(());
                }
                require_released(Ok(g.kb_held))?;
            }
            let c = &*self.conn;
            // Also cover a saver already running when capture started or
            // a new suppression request racing the notification thread.
            if self.screen_saver {
                let state = c
                    .screensaver_query_info(self.root)
                    .map_err(|e| x_err("ScreenSaverQueryInfo", e))?
                    .reply()
                    .map_err(|e| x_err("ScreenSaverQueryInfo", e))?
                    .state;
                if matches!(
                    screensaver::State::from(state),
                    screensaver::State::ON | screensaver::State::CYCLE
                ) {
                    sh.lock().skip_release_warp = true;
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "The screen saver is active.",
                    ));
                }
            }
            // Freeze both devices in one server request. The logical state remains that
            // delivered locally until either rollback or AllowEvents(AsyncBoth).
            let grab = c
                .grab_keyboard(
                    false,
                    self.root,
                    CURRENT_TIME,
                    GrabMode::SYNC,
                    GrabMode::SYNC,
                )
                .map_err(|e| x_err("GrabKeyboard", e))?;
            let first = grab.sequence_number();
            let status = grab.reply().map_err(|e| x_err("GrabKeyboard", e))?.status;
            if status != GrabStatus::SUCCESS {
                return Err(grab_err("GrabKeyboard", status));
            }
            let mut grabbed_pointer = false;
            let setup = (|| {
                require_released(self.any_held(sh))?;
                let mut cursor = CursorGuard::freeze()?;
                let window = cursor.confinement_window()?;
                let status = c
                    .grab_pointer(
                        false,
                        self.root,
                        EventMask::NO_EVENT,
                        GrabMode::SYNC,
                        GrabMode::SYNC,
                        window,
                        x11rb::NONE,
                        CURRENT_TIME,
                    )
                    .map_err(|e| x_err("GrabPointer", e))?
                    .reply()
                    .map_err(|e| x_err("GrabPointer", e))?
                    .status;
                if status != GrabStatus::SUCCESS {
                    return Err(grab_err("GrabPointer", status));
                }
                grabbed_pointer = true;
                let _ = cursor.hide();
                cursor.reanchor()?;
                c.allow_events(Allow::ASYNC_BOTH, CURRENT_TIME)
                    .map_err(|e| x_err("AllowEvents", e))?
                    .check()
                    .map_err(|e| x_err("AllowEvents", e))?;
                Ok((cursor, window))
            })();
            let mut g = sh.lock();
            let cursor = match setup {
                Ok(cursor) if !g.stopped => cursor,
                other => {
                    if grabbed_pointer {
                        let _ = c.ungrab_pointer(CURRENT_TIME);
                    }
                    let _ = c.ungrab_keyboard(CURRENT_TIME);
                    let _ = c.flush();
                    return Err(other.err().unwrap_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::NotConnected,
                            "x11::capture: the source has stopped",
                        )
                    }));
                }
            };
            g.kb_held = true;
            g.ptr_held = true;
            g.cursor = Some(cursor);
            g.enter_suppress(first, Instant::now());
            drop(g);
            sh.cv.notify_all();
            Ok(())
        }

        pub(super) fn warp(&self, sh: &Shared, x: i32, y: i32) -> io::Result<()> {
            self.alive(sh)?;
            let clamp = |v: i32| v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            self.conn
                .warp_pointer(x11rb::NONE, self.root, 0, 0, 0, 0, clamp(x), clamp(y))
                .map_err(|e| x_err("WarpPointer", e))?;
            self.conn.flush().map_err(|e| x_err("flush", e))
        }

        /// Tuts atau tombol fisik tertahan, dibaca dari server (`QueryKeymap` + mask tombol).
        pub(super) fn any_held(&self, sh: &Shared) -> io::Result<bool> {
            self.alive(sh)?;
            let keys = self
                .conn
                .query_keymap()
                .map_err(|e| x_err("QueryKeymap", e))?
                .reply()
                .map_err(|e| x_err("QueryKeymap", e))?;
            if keys.keys.iter().any(|&b| b != 0) {
                return Ok(true);
            }
            // XI2 exposes the full button mask, including side buttons absent from QueryPointer.
            let masters = self
                .conn
                .xinput_xi_query_device(Device::ALL_MASTER)
                .map_err(|e| x_err("XIQueryDevice", e))?
                .reply()
                .map_err(|e| x_err("XIQueryDevice", e))?;
            let mut pointers = masters
                .infos
                .iter()
                .filter(|d| d.type_ == DeviceType::MASTER_POINTER);
            let pointer = pointers
                .next()
                .ok_or_else(|| x_err("XIQueryDevice", "Missing master pointer"))?;
            if pointers.next().is_some() {
                return Err(unsupported("multiple master pointers"));
            }
            let p = self
                .conn
                .xinput_xi_query_pointer(self.root, pointer.deviceid)
                .map_err(|e| x_err("XIQueryPointer", e))?
                .reply()
                .map_err(|e| x_err("XIQueryPointer", e))?;
            Ok(p.buttons.iter().any(|&word| word != 0))
        }

        pub(super) fn shutdown(&self, sh: &Shared) {
            if self.done.swap(true, Ordering::SeqCst) {
                return;
            }
            {
                let mut g = sh.lock();
                halt(sh, &mut g, &self.conn, self.wake);
            }
            for t in self
                .threads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
            {
                t.thread().unpark();
            }
            // Gabung dengan batas waktu: server X yang macet tidak boleh menggantung pemanggil.
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut threads = self.threads.lock().unwrap_or_else(|e| e.into_inner());
            for t in threads.drain(..) {
                while !t.is_finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(2));
                }
                if t.is_finished() {
                    let _ = t.join();
                }
            }
        }
    }
    #[test]
    #[ignore = "requires a private Xvfb with the MIT-SCREEN-SAVER extension"]
    fn xvfb_capture_yields_to_screen_saver_and_can_resume_after_reset() {
        use x11rb::protocol::xproto::ScreenSaver;
        let (client, screen) = cursor::connect_local().unwrap();
        let root = client.setup().roots[screen].root;
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let control = start(tx).unwrap();
        control.set_mode(CaptureMode::Suppress).unwrap();
        client
            .force_screen_saver(ScreenSaver::ACTIVE)
            .unwrap()
            .check()
            .unwrap();
        let event = rx.recv_timeout(Duration::from_secs(2));
        // The router also asks to put the cursor back at the entry edge.
        // This must leave the screen saver running until the user returns.
        control.release(None, Some((60, 70))).unwrap();
        let denied = control.set_mode(CaptureMode::Suppress);
        // A separate screen locker must be able to take both grabs.
        let keyboard = client
            .grab_keyboard(false, root, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)
            .unwrap()
            .reply()
            .unwrap()
            .status;
        let pointer = client
            .grab_pointer(
                false,
                root,
                EventMask::NO_EVENT,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                x11rb::NONE,
                x11rb::NONE,
                CURRENT_TIME,
            )
            .unwrap()
            .reply()
            .unwrap()
            .status;
        client.ungrab_keyboard(CURRENT_TIME).unwrap();
        client.ungrab_pointer(CURRENT_TIME).unwrap();
        client
            .force_screen_saver(ScreenSaver::RESET)
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(
            event.unwrap(),
            Captured::ForceLocal(ForceReason::CompositorReleased)
        );
        assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            (keyboard, pointer),
            (GrabStatus::SUCCESS, GrabStatus::SUCCESS)
        );
        assert!(control.suppress_started_at().is_none());
        control.set_mode(CaptureMode::Suppress).unwrap();
        control.release(None, Some((60, 70))).unwrap();
        let side = control.x.as_ref().unwrap();
        let pointer = side.conn.query_pointer(root).unwrap().reply().unwrap();
        assert_eq!((pointer.root_x, pointer.root_y), (60, 70));
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_capture_lost_pointer_grab_demotes_before_motion() {
        use x11rb::protocol::xproto::MOTION_NOTIFY_EVENT;
        use x11rb::protocol::xtest::ConnectionExt as _;
        let (client, screen) = cursor::connect_local().unwrap();
        let root = client.setup().roots[screen].root;
        client
            .warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, 500, 500)
            .unwrap()
            .check()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let control = start(tx).unwrap();
        control.set_mode(CaptureMode::Suppress).unwrap();
        control
            .x
            .as_ref()
            .unwrap()
            .conn
            .ungrab_pointer(CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
        client
            .xtest_fake_input(MOTION_NOTIFY_EVENT, 1, 0, root, 12, -5, 0)
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Captured::ForceLocal(ForceReason::Watchdog)
        );
        assert!(control.suppress_started_at().is_none());
        assert_eq!(cursor::query(&client, root).unwrap(), (512, 495));
    }

    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_capture_k1_x11_review_backlogged_click_at_grab() {
        use x11rb::protocol::xproto::{BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT};
        use x11rb::protocol::xtest::ConnectionExt as _;
        let (client, screen) = cursor::connect_local().unwrap();
        let root = client.setup().roots[screen].root;
        let click = |button| {
            for ty in [BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT] {
                client
                    .xtest_fake_input(ty, button, 0, root, 0, 0, 0)
                    .unwrap()
                    .check()
                    .unwrap();
            }
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let control = start(tx).unwrap();
        {
            // Prevent dispatch, including the case where the reader already owns a raw batch.
            let _transition = control.shared.transition.lock().unwrap();
            click(1);
            control
                .x
                .as_ref()
                .unwrap()
                .suppress(&control.shared)
                .unwrap();
        }
        click(2);
        let mut inputs = Vec::new();
        loop {
            if let Captured::Input { input, .. } = rx.recv_timeout(Duration::from_secs(2)).unwrap()
            {
                inputs.push(input);
                if matches!(input, Input::Up(_)) {
                    break;
                }
            }
        }
        // X11 button 2 maps to the middle button (K-1 button 3).
        assert_eq!(
            inputs,
            [Input::Down(Ctl::Button(3)), Input::Up(Ctl::Button(3))]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{sync_channel, Receiver};

    fn chord(key: &str) -> Chord {
        Chord {
            key: key.into(),
            ..Chord::default()
        }
    }

    // ---- status chord/watchdog (dipertahankan dari kerangka)

    #[test]
    fn invalid_chord_rejected_and_old_kept() {
        let c = Control::new();
        c.set_chord(&chord("KeyQ")).unwrap();
        let bad_key = chord("Nope");
        assert_eq!(
            c.set_chord(&bad_key).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let no_mods = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: "KeyQ".into(),
        };
        assert_eq!(
            c.set_chord(&no_mods).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(c.chord(), chord("KeyQ"));
    }

    #[test]
    fn zero_watchdog_rejected_and_old_kept() {
        let c = Control::new();
        c.set_watchdog(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(
            c.set_watchdog(Some(Duration::ZERO)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(c.watchdog(), Some(Duration::from_secs(5)));
        c.set_watchdog(None).unwrap();
        assert_eq!(c.watchdog(), None);
    }

    #[test]
    fn fresh_control_resets_to_defaults() {
        let c = Control::new();
        c.set_chord(&chord("F5")).unwrap();
        c.set_watchdog(Some(Duration::from_secs(1))).unwrap();
        let fresh = Control::new();
        assert_eq!(fresh.chord(), Chord::default());
        assert_eq!(fresh.watchdog(), None);
    }

    #[test]
    fn caps_match_contract() {
        // K-3/kecocokan-port.md:43: x11 = {pointer_observe: true, barriers: false}.
        let s = Source::new().unwrap();
        assert_eq!(
            s.caps(),
            SourceCaps {
                pointer_observe: true,
                barriers: false
            }
        );
    }

    #[test]
    fn k1_marker_reads_callback_clock_and_clears_on_loss() {
        let c = Control::new();
        let now = Instant::now();
        assert_eq!(c.suppress_started_at(), None);
        c.shared.lock().machine.set_suppress(now);
        assert_eq!(c.suppress_started_at(), Some(now));
        c.shared.lost();
        assert_eq!(c.suppress_started_at(), None);
    }

    #[test]
    fn k1_x11_review_delayed_local_click_never_enters_new_grab() {
        let (mut g, rx) = core(16);
        let click = |down| Raw::Button { button: 1, down };
        // The reader has already drained both local events before set_mode wins the lock.
        let local = [(65535, click(true)), (65535, click(false))];
        let now = Instant::now();
        g.first_grab_sequence = 65536;
        g.machine.set_suppress(now);
        for (sequence, raw) in local {
            g.on_x_raw(sequence, raw, now + Duration::from_millis(5));
        }
        assert!(inputs(&rx).is_empty());
        for down in [true, false] {
            g.on_x_raw(65536, click(down), now + Duration::from_millis(6));
        }
        assert_eq!(
            inputs(&rx),
            vec![Input::Down(Ctl::Button(1)), Input::Up(Ctl::Button(1))]
        );
    }

    #[test]
    fn k1_x11_review_physical_query_and_anchor_must_succeed() {
        assert!(require_released(Ok(false)).is_ok());
        assert_eq!(
            require_released(Ok(true)).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            require_released(Err(io::ErrorKind::BrokenPipe.into()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        let (mut g, _) = core(1);
        let anchor = (120, 80);
        for failed in [Ok((121, 80)), Err(io::ErrorKind::BrokenPipe.into())] {
            let now = Instant::now();
            g.machine.set_suppress(now);
            assert!(g.anchor_failure(anchor, Ok(anchor), &[], now).is_none());
            assert_eq!(
                g.anchor_failure(anchor, failed, &[], now),
                Some(Captured::ForceLocal(ForceReason::Watchdog))
            );
            assert!(g.machine.since.is_none());
            assert!(!g.want_ptr() && !g.want_kb());
        }
    }

    #[test]
    fn k1_x11_lost_anchor_keeps_modifier_releases_from_discarded_batch() {
        let (mut g, rx) = core(16);
        let now = Instant::now();
        g.ctl
            .set_chord(&Chord {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
                key: "KeyQ".into(),
            })
            .unwrap();
        g.first_grab_sequence = 40;
        g.machine.set_suppress(now);
        g.on_x_raw(40, key(CTRL, true), now);
        assert_eq!(inputs(&rx), [Input::Down(Ctl::Key(CTRL))]);

        let raws = [
            (41, Raw::Motion { dx: 3.0, dy: 0.0 }),
            (41, key(CTRL, false)),
            (41, key(0x14, true)),
        ];
        let report = g
            .anchor_failure((120, 80), Ok((123, 80)), &raws, now)
            .unwrap();
        g.report(report, now);
        assert_eq!(
            rx.try_recv().unwrap(),
            Captured::ForceLocal(ForceReason::Watchdog)
        );
        assert!(rx.try_recv().is_err());

        g.on_x_raw(42, key(0x14, true), now);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn control_without_backend_is_observe_only() {
        let c = Control::new();
        c.set_mode(CaptureMode::Observe).unwrap();
        assert_eq!(
            c.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        c.set_barriers(1, &[]).unwrap();
        c.release(Some(1), Some((5, 5))).unwrap(); // aktivasi lama: diabaikan
        c.release(None, None).unwrap();
        assert!(c.warp(0, 0).is_err());
        assert!(!c.any_held().unwrap());
        Box::new(c).stop();
    }

    // ---- dekoder

    fn key(usage: u16, down: bool) -> Raw {
        Raw::Key {
            usage,
            down,
            repeat: false,
        }
    }

    /// Jalankan urutan event lewat dekoder; kembalikan keluaran berurutan.
    fn run(d: &mut Decoder, chord: &Chord, suppress: bool, evs: &[Raw]) -> Vec<Out> {
        let now = Instant::now();
        let mut out = Vec::new();
        for &e in evs {
            d.decode(chord, suppress, e, now, &mut |o| out.push(o));
        }
        out
    }

    const CTRL: u16 = 0xe0;
    const SHIFT: u16 = 0xe1;
    const ALT: u16 = 0xe2;
    const META: u16 = 0xe3;
    const ESC: u16 = 0x29;
    const A: u16 = 0x04;

    fn down(u: u16) -> Out {
        Out::Input(Input::Down(Ctl::Key(u)))
    }

    fn up(u: u16) -> Out {
        Out::Input(Input::Up(Ctl::Key(u)))
    }

    #[test]
    fn plain_keys_and_buttons_are_forwarded() {
        let mut d = Decoder::default();
        let c = Chord::default();
        let out = run(
            &mut d,
            &c,
            true,
            &[
                key(A, true),
                key(A, false),
                Raw::Button {
                    button: 1,
                    down: true,
                },
                Raw::Button {
                    button: 3,
                    down: true,
                }, // X kanan -> K-1 2
                Raw::Button {
                    button: 2,
                    down: false,
                }, // X tengah -> K-1 3
                Raw::Button {
                    button: 9,
                    down: true,
                }, // X11 9 = tombol samping kedua
                Raw::Button {
                    button: 10,
                    down: true,
                }, // di luar peta
            ],
        );
        assert_eq!(
            out,
            vec![
                down(A),
                up(A),
                Out::Input(Input::Down(Ctl::Button(1))),
                Out::Input(Input::Down(Ctl::Button(2))),
                Out::Input(Input::Up(Ctl::Button(3))),
                Out::Input(Input::Down(Ctl::Button(5))),
            ]
        );
    }

    #[test]
    fn auto_repeat_is_not_forwarded() {
        let mut d = Decoder::default();
        let c = Chord::default();
        let rep = Raw::Key {
            usage: A,
            down: true,
            repeat: true,
        };
        let out = run(&mut d, &c, true, &[key(A, true), rep, rep, key(A, false)]);
        assert_eq!(out, vec![down(A), up(A)]);
    }

    #[test]
    fn scroll_buttons_follow_k1_signs() {
        let mut d = Decoder::default();
        let c = Chord::default();
        let b = |button, down| Raw::Button { button, down };
        let out = run(
            &mut d,
            &c,
            true,
            &[
                b(4, true),
                b(4, false),
                b(5, true),
                b(6, true),
                b(7, true),
                b(7, false),
            ],
        );
        let s = |dx, dy| Out::Input(Input::Scroll { dx, dy });
        assert_eq!(out, vec![s(0, 120), s(0, -120), s(120, 0), s(-120, 0)]);
    }

    #[test]
    fn motion_keeps_fractions_and_reports_moved() {
        let mut d = Decoder::default();
        let c = Chord::default();
        let now = Instant::now();
        let mut got = Vec::new();
        let mut moved = false;
        for _ in 0..4 {
            moved |= d.decode(
                &c,
                true,
                Raw::Motion { dx: 0.5, dy: -0.25 },
                now,
                &mut |o| got.push(o),
            );
        }
        assert!(moved);
        // 4 x 0.5 = 2 piksel total; 4 x -0.25 = -1 piksel total; tak ada yang hilang.
        let (sx, sy) = got.iter().fold((0, 0), |a, o| match o {
            Out::Input(Input::Motion { dx, dy }) => (a.0 + dx, a.1 + dy),
            _ => a,
        });
        assert_eq!((sx, sy), (2, -1));
        assert!(!d.decode(&c, true, key(A, true), now, &mut |_| {}));
    }

    #[test]
    fn modifiers_come_from_raw_keys_either_side() {
        let mut d = Decoder::default();
        let c = Chord::default();
        run(
            &mut d,
            &c,
            true,
            &[key(0xe4, true), key(0xe5, true), key(0xe6, true)],
        );
        assert_eq!(
            d.mods(),
            ChordMods {
                ctrl: true,
                alt: true,
                shift: true,
                meta: false
            }
        );
        run(&mut d, &c, true, &[key(0xe4, false), key(0xe7, true)]);
        assert_eq!(
            d.mods(),
            ChordMods {
                ctrl: false,
                alt: true,
                shift: true,
                meta: true
            }
        );
        d.reseed([CTRL, A]); // tuts non-modifier diabaikan
        assert_eq!(
            d.mods(),
            ChordMods {
                ctrl: true,
                ..ChordMods::default()
            }
        );
    }

    fn chord_prefix() -> Vec<Raw> {
        vec![key(CTRL, true), key(ALT, true), key(SHIFT, true)]
    }

    #[test]
    fn chord_in_suppress_is_swallowed_with_repeat_and_up() {
        let mut d = Decoder::default();
        let c = Chord::default();
        let mut evs = chord_prefix();
        evs.push(key(ESC, true));
        evs.push(Raw::Key {
            usage: ESC,
            down: true,
            repeat: true,
        });
        evs.push(key(ESC, false));
        evs.extend([key(SHIFT, false), key(ALT, false), key(CTRL, false)]);
        let out = run(&mut d, &c, true, &evs);
        // modifier Down/Up diteruskan; tuts chord TIDAK (Down, repeat, Up); satu Chord.
        assert_eq!(
            out,
            vec![
                down(CTRL),
                down(ALT),
                down(SHIFT),
                Out::Chord,
                up(SHIFT),
                up(ALT),
                up(CTRL)
            ]
        );
        assert!(d.swallow.is_none(), "Up mengakhiri penelanan");
    }

    #[test]
    fn chord_holds_grab_tail_only_in_suppress() {
        let c = Chord::default();
        let mut d = Decoder::default();
        let mut evs = chord_prefix();
        evs.push(key(ESC, true));
        run(&mut d, &c, true, &evs);
        assert!(d.holds_grab());
        // Observe: terdeteksi, Up tetap ditelan, tetapi tanpa grab.
        let mut d = Decoder::default();
        let mut evs = chord_prefix();
        evs.push(key(ESC, true));
        evs.push(key(ESC, false));
        let out = run(&mut d, &c, false, &evs);
        assert!(!d.holds_grab());
        assert_eq!(
            out,
            vec![down(CTRL), down(ALT), down(SHIFT), Out::Chord],
            "dalam Observe hanya Chord yang dikirim untuk tuts chord"
        );
    }

    #[test]
    fn chord_needs_exact_modifiers_and_valid_chord() {
        let c = Chord::default();
        // superset (dengan Meta): tidak cocok, Esc diteruskan biasa
        let mut d = Decoder::default();
        let mut evs = chord_prefix();
        evs.extend([key(META, true), key(ESC, true)]);
        let out = run(&mut d, &c, true, &evs);
        assert!(!out.contains(&Out::Chord));
        assert_eq!(out.last(), Some(&down(ESC)));
        // subset: tidak cocok
        let mut d = Decoder::default();
        let out = run(&mut d, &c, true, &[key(CTRL, true), key(ESC, true)]);
        assert_eq!(out, vec![down(CTRL), down(ESC)]);
        // chord kustom Meta+KeyQ
        let q = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyQ".into(),
        };
        let mut d = Decoder::default();
        let out = run(&mut d, &q, true, &[key(0xe7, true), key(0x14, true)]);
        assert_eq!(out, vec![down(0xe7), Out::Chord]);
    }

    #[test]
    fn chord_swallow_expires() {
        let c = Chord::default();
        let mut d = Decoder::default();
        let t0 = Instant::now();
        let mut evs = chord_prefix();
        evs.push(key(ESC, true));
        for e in evs {
            d.decode(&c, true, e, t0, &mut |_| {});
        }
        assert!(!d.expire(t0 + CHORD_TAIL - Duration::from_millis(1)));
        assert!(d.expire(t0 + CHORD_TAIL));
        assert!(!d.holds_grab());
    }

    #[test]
    fn valuator_maps_mask_bits_to_values() {
        // sumbu 0 dan 1 ada: nilai berurutan
        assert_eq!(valuator(&[0b11], &[3.0, -4.0], 0), Some(3.0));
        assert_eq!(valuator(&[0b11], &[3.0, -4.0], 1), Some(-4.0));
        // hanya sumbu 1 (bit 1) ada: nilai pertama milik sumbu 1
        assert_eq!(valuator(&[0b10], &[7.0], 0), None);
        assert_eq!(valuator(&[0b10], &[7.0], 1), Some(7.0));
        // sumbu scroll (bit 2/3) tidak menggeser x/y
        assert_eq!(valuator(&[0b1101], &[1.0, 9.0, 8.0], 0), Some(1.0));
        assert_eq!(valuator(&[0b1101], &[1.0, 9.0, 8.0], 1), None);
        // bit di kata kedua
        assert_eq!(valuator(&[0, 1], &[5.0], 32), Some(5.0));
        assert_eq!(valuator(&[], &[], 0), None);
        // nilai kurang dari bit yang menyala: tidak panik
        assert_eq!(valuator(&[0b11], &[1.0], 1), None);
    }

    // ---- pompa antrean, overflow, watchdog (jam tiruan)

    fn pump(cap: usize) -> (Pump, Receiver<Captured>) {
        let (tx, rx) = sync_channel(cap);
        (
            Pump::new(tx, Instant::now()).with_backlog_limit(BACKLOG_HARD),
            rx,
        )
    }

    fn inputs(rx: &Receiver<Captured>) -> Vec<Input> {
        rx.try_iter()
            .filter_map(|c| match c {
                Captured::Input { input, .. } => Some(input),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pump_coalesces_motion_and_keeps_essential_in_order() {
        let (mut p, rx) = pump(1);
        let t = Instant::now();
        p.input(Input::Down(Ctl::Key(A)), t); // mengisi antrean (kapasitas 1)
        p.input(Input::Motion { dx: 1, dy: 1 }, t);
        p.input(Input::Motion { dx: 2, dy: 3 }, t); // digabung
        p.input(Input::Up(Ctl::Key(A)), t); // motion tergulir dulu ke backlog
        p.input(Input::Motion { dx: 5, dy: 5 }, t);
        assert!(p.pending());
        let mut got = Vec::new();
        for _ in 0..10 {
            got.extend(inputs(&rx));
            p.flush(t);
        }
        got.extend(inputs(&rx));
        assert_eq!(
            got,
            vec![
                Input::Down(Ctl::Key(A)),
                Input::Motion { dx: 3, dy: 4 },
                Input::Up(Ctl::Key(A)),
                Input::Motion { dx: 5, dy: 5 },
            ]
        );
        assert!(!p.pending());
        assert!(p.stalled_for(t).is_none());
    }

    /// `spill` membangun ulang Scroll/Pointer gabungan dengan komponen dan urutan benar.
    #[test]
    fn pump_spill_rebuilds_scroll_and_pointer_in_order() {
        let (mut p, rx) = pump(1);
        let t = Instant::now();
        p.input(Input::Down(Ctl::Key(A)), t);
        p.input(Input::Scroll { dx: 1, dy: 2 }, t);
        p.pointer(3, 4, t);
        p.input(Input::Up(Ctl::Key(A)), t);
        let mut got = Vec::new();
        for _ in 0..10 {
            got.extend(rx.try_iter());
            p.flush(t);
        }
        got.extend(rx.try_iter());
        let inp = |input| Captured::Input { input, at: t };
        assert_eq!(
            got,
            vec![
                inp(Input::Down(Ctl::Key(A))),
                inp(Input::Scroll { dx: 1, dy: 2 }),
                Captured::Pointer { x: 3, y: 4, at: t },
                inp(Input::Up(Ctl::Key(A))),
            ]
        );
    }

    #[test]
    fn pump_never_drops_essential_and_never_blocks() {
        let (mut p, rx) = pump(1);
        let t = Instant::now();
        for i in 0..500u16 {
            p.input(Input::Down(Ctl::Key(i)), t);
        }
        assert_eq!(p.backlog_len(), 499);
        assert_eq!(p.dropped(), 0);
        let mut n = 0;
        for _ in 0..600 {
            n += inputs(&rx).len();
            p.flush(t);
        }
        assert_eq!(n, 500);
    }

    #[test]
    fn pump_detects_gone_consumer() {
        let (mut p, rx) = pump(1);
        drop(rx);
        p.input(Input::Down(Ctl::Key(A)), Instant::now());
        assert!(p.is_disconnected());
    }

    #[test]
    fn stall_is_measured_from_first_blocked_flush() {
        let (mut p, _rx) = pump(1);
        let t0 = Instant::now();
        p.input(Input::Down(Ctl::Key(1)), t0);
        assert!(p.stalled_for(t0).is_none(), "terkirim: tidak macet");
        p.input(Input::Down(Ctl::Key(2)), t0);
        let later = t0 + Duration::from_millis(300);
        assert_eq!(p.stalled_for(later), Some(Duration::from_millis(300)));
        p.flush(later); // masih macet: awal tidak digeser
        assert_eq!(p.stalled_for(later), Some(Duration::from_millis(300)));
    }

    #[test]
    fn machine_tick_priorities_and_thresholds() {
        let t0 = Instant::now();
        let mut m = Machine::new();
        let wd = Some(Duration::from_secs(10));
        assert_eq!(
            m.tick(t0, true, None, 0, wd),
            None,
            "Observe tak pernah turun"
        );
        m.set_suppress(t0);
        m.set_suppress(t0 + Duration::from_secs(5)); // idempoten: periode tidak diulang
        assert_eq!(
            m.tick(t0 + Duration::from_secs(9), false, None, 0, wd),
            None
        );
        assert_eq!(
            m.tick(t0 + Duration::from_secs(10), false, None, 0, wd),
            Some(Demote::Watchdog)
        );
        assert_eq!(
            m.tick(t0 + Duration::from_secs(99), false, None, 0, None),
            None
        );
        let ms = Duration::from_millis;
        assert_eq!(m.tick(t0, false, Some(ms(249)), 0, None), None);
        assert_eq!(
            m.tick(t0, false, Some(ms(250)), 0, None),
            Some(Demote::Overflow)
        );
        assert_eq!(m.tick(t0, false, None, BACKLOG_MAX, None), None);
        assert_eq!(
            m.tick(t0, false, None, BACKLOG_MAX + 1, None),
            Some(Demote::Overflow)
        );
        // server macet didahulukan atas watchdog dan overflow
        assert_eq!(
            m.tick(t0 + Duration::from_secs(99), true, Some(ms(999)), 0, wd),
            Some(Demote::Unresponsive)
        );
    }

    #[test]
    fn demote_reports_the_right_event_once() {
        let mut m = Machine::new();
        assert_eq!(m.demote(Demote::Watchdog), None, "Observe: tak ada laporan");
        m.set_suppress(Instant::now());
        assert_eq!(
            m.demote(Demote::Watchdog),
            Some(Captured::ForceLocal(ForceReason::Watchdog))
        );
        assert_eq!(m.mode(), CaptureMode::Observe);
        assert_eq!(m.demote(Demote::Watchdog), None);
        for (d, c) in [
            (Demote::Chord, Captured::Chord(ChordAction::ReturnLocal)),
            (
                Demote::Overflow,
                Captured::ForceLocal(ForceReason::Overflow),
            ),
            (
                Demote::Unresponsive,
                Captured::ForceLocal(ForceReason::TapTimeout),
            ),
        ] {
            m.set_suppress(Instant::now());
            assert_eq!(m.demote(d), Some(c));
        }
    }

    // ---- Core: alur lengkap tanpa X

    fn core(cap: usize) -> (Core, Receiver<Captured>) {
        let (tx, rx) = sync_channel(cap);
        (Core::new(tx), rx)
    }

    fn drain(rx: &Receiver<Captured>) -> Vec<Captured> {
        rx.try_iter().collect()
    }

    #[test]
    fn queued_motion_stays_in_its_capture_mode() {
        let (mut c, rx) = core(1);
        let t = Instant::now();
        let remote = t + Duration::from_millis(1);
        let local = remote + Duration::from_millis(1);
        c.pump.input(Input::Motion { dx: 1, dy: 0 }, t); // memenuhi kanal
        c.pump.input(Input::Motion { dx: 2, dy: 0 }, t);
        c.enter_suppress(1, remote);
        c.pump.input(Input::Motion { dx: 3, dy: 0 }, remote);
        c.enter_observe();
        c.pump.input(Input::Motion { dx: 4, dy: 0 }, local);
        for (dx, at) in [(1, t), (2, t), (3, remote), (4, local)] {
            assert_eq!(
                rx.try_recv().unwrap(),
                Captured::Input {
                    input: Input::Motion { dx, dy: 0 },
                    at
                }
            );
            c.pump.flush(local);
        }
        assert!(!c.pump.pending());
    }

    #[test]
    fn core_chord_in_suppress_demotes_and_sends_only_chord() {
        let (mut c, rx) = core(64);
        let t = Instant::now();
        c.machine.set_suppress(t);
        c.kb_held = true;
        c.ptr_held = true;
        let mut why = None;
        for raw in chord_prefix().into_iter().chain([key(ESC, true)]) {
            let (d, _) = c.on_raw(raw, t);
            why = why.or(d);
        }
        assert_eq!(why, Some(Demote::Chord));
        // sebelum laporan: belum ada Chord di antrean, Esc tak pernah dikirim
        let before = drain(&rx);
        assert!(before
            .iter()
            .all(|e| matches!(e, Captured::Input { input: Input::Down(Ctl::Key(u)), .. } if is_modifier(*u))));
        let rep = c.begin_demote(Demote::Chord).unwrap();
        assert_eq!(c.machine.mode(), CaptureMode::Observe);
        assert!(!c.want_ptr());
        assert!(c.want_kb(), "grab keyboard bertahan sampai Up tuts chord");
        c.report(rep, t);
        assert_eq!(drain(&rx), vec![Captured::Chord(ChordAction::ReturnLocal)]);
        // Up tuts chord: ditelan dan grab tak diperlukan lagi
        c.on_raw(key(ESC, false), t);
        assert!(!c.want_kb());
        assert!(drain(&rx).iter().all(|e| !matches!(
            e,
            Captured::Input {
                input: Input::Up(Ctl::Key(ESC)),
                ..
            }
        )));
    }

    #[test]
    fn core_chord_in_observe_sends_chord_directly() {
        let (mut c, rx) = core(64);
        let t = Instant::now();
        for raw in chord_prefix()
            .into_iter()
            .chain([key(ESC, true), key(ESC, false)])
        {
            assert_eq!(c.on_raw(raw, t).0, None);
        }
        let got = drain(&rx);
        assert_eq!(got.last(), Some(&Captured::Chord(ChordAction::ReturnLocal)));
        assert_eq!(
            got.iter()
                .filter(|e| matches!(e, Captured::Chord(_)))
                .count(),
            1
        );
        assert!(!c.want_kb());
    }

    #[test]
    fn core_custom_chord_is_used() {
        let (mut c, rx) = core(64);
        c.ctl.set_chord(&chord("KeyQ")).unwrap(); // Ctrl+Alt+Shift+Q
        let t = Instant::now();
        for raw in chord_prefix()
            .into_iter()
            .chain([key(ESC, true), key(0x14, true)])
        {
            c.on_raw(raw, t);
        }
        let got = drain(&rx);
        // Only the shortcut leaves Observe, never a regular key.
        assert!(!got.iter().any(|e| matches!(
            e,
            Captured::Input {
                input: Input::Down(Ctl::Key(ESC)),
                ..
            }
        )));
        assert_eq!(got.last(), Some(&Captured::Chord(ChordAction::ReturnLocal)));
    }

    #[test]
    fn core_overflow_demotes_after_stall_and_keeps_force_local() {
        let (mut c, rx) = core(1); // konsumen tidak menguras
        let t0 = Instant::now();
        c.machine.set_suppress(t0);
        c.kb_held = true;
        c.ptr_held = true;
        for u in 0..10u16 {
            c.on_raw(key(0x04 + u, true), t0);
        }
        assert_eq!(c.tick(t0 + Duration::from_millis(100), false), None);
        assert_eq!(
            c.tick(t0 + Duration::from_millis(250), false),
            Some(Demote::Overflow)
        );
        let rep = c.begin_demote(Demote::Overflow).unwrap();
        assert!(!c.want_kb() && !c.want_ptr());
        c.report(rep, t0);
        // konsumen akhirnya menguras: semua Down lama, lalu ForceLocal(Overflow); tak ada yang hilang
        let mut all = Vec::new();
        for _ in 0..30 {
            all.extend(drain(&rx));
            c.pump.flush(t0);
        }
        assert_eq!(all.len(), 11);
        assert_eq!(
            all.last(),
            Some(&Captured::ForceLocal(ForceReason::Overflow))
        );
        assert_eq!(c.machine.mode(), CaptureMode::Observe);
    }

    #[test]
    fn core_watchdog_uses_period_start_and_updated_value() {
        let (mut c, _rx) = core(8);
        let t0 = Instant::now();
        c.ctl
            .set_watchdog(Some(Duration::from_millis(100)))
            .unwrap();
        assert_eq!(c.tick(t0 + Duration::from_secs(1), false), None, "Observe");
        c.machine.set_suppress(t0);
        assert_eq!(c.tick(t0 + Duration::from_millis(99), false), None);
        assert_eq!(
            c.tick(t0 + Duration::from_millis(100), false),
            Some(Demote::Watchdog)
        );
        let wake = c.next_wake(t0 + Duration::from_millis(40));
        assert!(wake <= Duration::from_millis(60), "{wake:?}");
    }

    #[test]
    fn lost_fatal_survives_a_full_queue_and_drain_is_bounded() {
        let (tx, rx) = sync_channel(1);
        let sh = Shared::new(tx);
        let t0 = Instant::now();
        sh.lock().pump.pointer(1, 2, t0); // antrean engine (kapasitas 1) penuh
        sh.lost();
        let mut until = None;
        {
            let g = sh.lock();
            assert!(g.pump.pending(), "Stopped(Fatal) tertahan di backlog");
            // utas pengawas TIDAK boleh keluar selagi backlog belum terkirim
            assert!(!sh.timer_done(&g, t0, &mut until));
        }
        // konsumen menguras; pengawas menguras backlog dan baru boleh keluar
        assert!(matches!(rx.try_recv(), Ok(Captured::Pointer { .. })));
        let mut g = sh.lock();
        g.pump.flush(t0);
        assert_eq!(
            rx.try_recv().ok(),
            Some(Captured::Stopped(tetituts::ports::StopReason::Fatal))
        );
        assert!(sh.timer_done(&g, t0, &mut until));
        drop(g);
        // konsumen yang tak pernah menguras: batas waktu, bukan menggantung
        let (tx, _rx) = sync_channel(1);
        let sh = Shared::new(tx);
        sh.lock().pump.pointer(1, 2, t0);
        sh.lost();
        let g = sh.lock();
        let mut until = None;
        assert!(!sh.timer_done(&g, t0, &mut until));
        assert!(sh.timer_done(&g, t0 + LOST_DRAIN + Duration::from_millis(1), &mut until));
        // berhenti atas permintaan (bukan lost): keluar segera walau backlog ada
        let (tx, _rx) = sync_channel(1);
        let sh = Shared::new(tx);
        sh.lock().pump.pointer(1, 2, t0);
        sh.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(sh.timer_done(&sh.lock(), t0, &mut None));
    }

    // ---- uji Xvfb

    #[cfg(target_os = "linux")]
    mod xvfb {
        use super::*;
        use std::collections::BTreeSet;
        use std::sync::mpsc::RecvTimeoutError;
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{
            ConnectionExt as _, GrabMode, GrabStatus, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT,
            KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
        };
        use x11rb::protocol::xtest::ConnectionExt as _;
        use x11rb::rust_connection::RustConnection;
        use x11rb::CURRENT_TIME;

        // Keycode evdev+8 pada keymap Xvfb bawaan.
        const K_A: u8 = 38; // AC01 -> 0x04
        const K_ESC: u8 = 9;
        const K_CTRL: u8 = 37;
        const K_SHIFT: u8 = 50;
        const K_ALT: u8 = 64;

        /// Koneksi uji terpisah (peran "perangkat keras" lewat XTest + klien lain untuk grab).
        struct Rig {
            x: RustConnection,
            root: u32,
            rx: Receiver<Captured>,
            ctl: Option<Box<dyn CaptureControl>>,
            keys: BTreeSet<u8>,
            buttons: BTreeSet<u8>,
        }

        impl Rig {
            fn new(cap: usize) -> Rig {
                // Penanda injeksi `Sink` itu global proses (<= 200 ms sesudah tes yang memakai
                // `Sink`): tunggu lapuk agar tidak menelan injeksi XTEST tes ini.
                let end = Instant::now() + Duration::from_secs(1);
                while crate::x11::inject::own_injection_active() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(
                    !crate::x11::inject::own_injection_active(),
                    "penanda injeksi sendiri tak lapuk"
                );
                let (x, screen) =
                    crate::x11::cursor::connect_local().expect("butuh server X (DISPLAY)");
                let root = x.setup().roots[screen].root;
                let (tx, rx) = sync_channel(cap);
                let ctl = Source::new()
                    .unwrap()
                    .start(tx)
                    .expect("capture start (butuh server X)");
                let r = Rig {
                    x,
                    root,
                    rx,
                    ctl: Some(ctl),
                    keys: BTreeSet::new(),
                    buttons: BTreeSet::new(),
                };
                r.assert_clean();
                r.warp(500, 500);
                r
            }

            /// Server dibagi antar-tes (Xvfb -noreset): mulai dari keadaan bersih atau gagal jelas.
            fn assert_clean(&self) {
                self.wait_until("tuts/tombol tertahan dari tes sebelumnya", || {
                    !self.ctl().any_held().unwrap()
                });
                assert!(
                    self.wait_free(true),
                    "grab keyboard bocor dari tes sebelumnya"
                );
                assert!(
                    self.wait_free(false),
                    "grab pointer bocor dari tes sebelumnya"
                );
            }

            fn ctl(&self) -> &dyn CaptureControl {
                &**self.ctl.as_ref().unwrap()
            }

            fn fake(&self, ty: u8, detail: u8, x: i16, y: i16) {
                self.x
                    .xtest_fake_input(ty, detail, 0, self.root, x, y, 0)
                    .unwrap();
                self.x.flush().unwrap();
            }

            fn key(&mut self, code: u8, down: bool) {
                if down {
                    self.keys.insert(code);
                } else {
                    self.keys.remove(&code);
                }
                self.fake(
                    if down {
                        KEY_PRESS_EVENT
                    } else {
                        KEY_RELEASE_EVENT
                    },
                    code,
                    0,
                    0,
                );
            }

            fn button(&mut self, b: u8, down: bool) {
                if down {
                    self.buttons.insert(b);
                } else {
                    self.buttons.remove(&b);
                }
                self.fake(
                    if down {
                        BUTTON_PRESS_EVENT
                    } else {
                        BUTTON_RELEASE_EVENT
                    },
                    b,
                    0,
                    0,
                );
            }

            fn move_abs(&self, x: i16, y: i16) {
                self.fake(MOTION_NOTIFY_EVENT, 0, x, y);
            }

            fn move_rel(&self, dx: i16, dy: i16) {
                self.fake(MOTION_NOTIFY_EVENT, 1, dx, dy);
            }

            fn warp(&self, x: i16, y: i16) {
                self.x
                    .warp_pointer(x11rb::NONE, self.root, 0, 0, 0, 0, x, y)
                    .unwrap();
                self.x.flush().unwrap();
                self.sync();
            }

            /// Server menerima permintaan dari koneksi berbeda tanpa urutan terjamin: tunggu keadaan.
            fn wait_until(&self, what: &str, mut ok: impl FnMut() -> bool) {
                for _ in 0..150 {
                    if ok() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                panic!("keadaan tak tercapai: {what}");
            }

            fn wait_pos(&self, want: (i16, i16)) {
                self.wait_until(
                    &format!("posisi {want:?}, sekarang {:?}", self.pos()),
                    || self.pos() == want,
                );
            }

            fn wait_held(&self, want: bool) {
                self.wait_until(&format!("any_held == {want}"), || {
                    self.ctl().any_held().unwrap() == want
                });
            }

            fn sync(&self) {
                self.x.get_input_focus().unwrap().reply().unwrap();
            }

            fn pos(&self) -> (i16, i16) {
                let p = self.x.query_pointer(self.root).unwrap().reply().unwrap();
                (p.root_x, p.root_y)
            }

            /// Coba GrabKeyboard dari klien uji (lepas lagi bila berhasil).
            fn try_grab_keyboard(&self) -> GrabStatus {
                let s = self
                    .x
                    .grab_keyboard(
                        true,
                        self.root,
                        CURRENT_TIME,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )
                    .unwrap()
                    .reply()
                    .unwrap()
                    .status;
                if s == GrabStatus::SUCCESS {
                    self.x.ungrab_keyboard(CURRENT_TIME).unwrap();
                    self.x.flush().unwrap();
                }
                s
            }

            fn try_grab_pointer(&self) -> GrabStatus {
                let s = self
                    .x
                    .grab_pointer(
                        true,
                        self.root,
                        x11rb::protocol::xproto::EventMask::NO_EVENT,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                        x11rb::NONE,
                        x11rb::NONE,
                        CURRENT_TIME,
                    )
                    .unwrap()
                    .reply()
                    .unwrap()
                    .status;
                if s == GrabStatus::SUCCESS {
                    self.x.ungrab_pointer(CURRENT_TIME).unwrap();
                    self.x.flush().unwrap();
                }
                s
            }

            /// Tunggu sampai `grab` tidak lagi AlreadyGrabbed (maks 3 dtk).
            fn wait_free(&self, kb: bool) -> bool {
                for _ in 0..150 {
                    let s = if kb {
                        self.try_grab_keyboard()
                    } else {
                        self.try_grab_pointer()
                    };
                    if s == GrabStatus::SUCCESS {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                false
            }

            /// Kumpulkan event sampai `done` benar (atau 5 dtk -> panik berisi yang terkumpul).
            fn collect(&self, mut done: impl FnMut(&Captured) -> bool) -> Vec<Captured> {
                let mut got = Vec::new();
                let end = Instant::now() + Duration::from_secs(5);
                loop {
                    let left = end.saturating_duration_since(Instant::now());
                    match self.rx.recv_timeout(left) {
                        Ok(c) => {
                            let stop = done(&c);
                            got.push(c);
                            if stop {
                                return got;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            panic!("tak ada event yang ditunggu: {got:?}")
                        }
                        Err(RecvTimeoutError::Disconnected) => panic!("kanal putus: {got:?}"),
                    }
                }
            }

            /// Event masukan (bukan Pointer) tanpa waktu, untuk perbandingan.
            fn inputs(got: &[Captured]) -> Vec<Input> {
                got.iter()
                    .filter_map(|c| match c {
                        Captured::Input { input, .. } => Some(*input),
                        _ => None,
                    })
                    .collect()
            }
        }

        impl Drop for Rig {
            fn drop(&mut self) {
                // Bersihkan keadaan server yang dibagi dengan tes lain: lepas tuts/tombol,
                // lepas grab, kursor kembali tampil.
                if let Some(c) = self.ctl.take() {
                    let _ = c.set_mode(CaptureMode::Observe);
                    c.stop();
                }
                for k in std::mem::take(&mut self.keys) {
                    self.fake(KEY_RELEASE_EVENT, k, 0, 0);
                }
                for b in std::mem::take(&mut self.buttons) {
                    self.fake(BUTTON_RELEASE_EVENT, b, 0, 0);
                }
                // Round trip: pelepasan harus sudah diproses server sebelum tes berikutnya mulai.
                if let Ok(c) = self.x.get_input_focus() {
                    let _ = c.reply();
                }
            }
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_observe_reports_pointer_and_raw_motion() {
            let rig = Rig::new(4096);
            rig.move_abs(400, 300);
            rig.collect(|c| matches!(c, Captured::Pointer { x: 400, y: 300, .. }));
            rig.move_rel(7, 3);
            let got = rig.collect(|c| matches!(c, Captured::Pointer { x: 407, y: 303, .. }));
            let (sx, sy) = Rig::inputs(&got).iter().fold((0, 0), |a, i| match i {
                Input::Motion { dx, dy } => (a.0 + dx, a.1 + dy),
                _ => a,
            });
            assert_eq!((sx, sy), (7, 3), "gerak mentah (tanpa akselerasi): {got:?}");
            // Observe tidak memegang grab
            assert!(rig.wait_free(true), "grab keyboard harus bebas");
            assert!(rig.wait_free(false), "grab pointer harus bebas");
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_observe_filters_keys_and_reports_buttons() {
            let mut rig = Rig::new(4096);
            rig.key(K_A, true);
            rig.key(K_A, false);
            rig.button(3, true);
            rig.button(3, false);
            let got = rig.collect(|c| {
                matches!(
                    c,
                    Captured::Input {
                        input: Input::Up(Ctl::Button(2)),
                        ..
                    }
                )
            });
            let i = Rig::inputs(&got);
            assert!(!i.contains(&Input::Down(Ctl::Key(A))), "{i:?}");
            assert!(!i.contains(&Input::Up(Ctl::Key(A))), "{i:?}");
            assert!(
                i.contains(&Input::Down(Ctl::Button(2))),
                "X kanan -> K-1 2: {i:?}"
            );
            assert!(rig.wait_free(true), "grab keyboard harus bebas");
            assert!(!rig.ctl().any_held().unwrap());
        }

        #[test]
        #[ignore = "requires a private Xvfb with the evdev keycode set"]
        fn xvfb_capture_extended_layout_and_side_buttons_without_scroll_aliases() {
            let mut rig = Rig::new(4096);
            rig.warp(500, 500);
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            let mut expected = Vec::new();
            for (code, usage) in [
                (191, 0x68),
                (202, 0x73),
                (127, 0x48),
                (135, 0x65),
                (129, 0x85),
                (97, 0x87),
                (101, 0x88),
                (132, 0x89),
                (100, 0x8a),
                (102, 0x8b),
                (103, 0x8c),
                (130, 0x90),
                (131, 0x91),
                (98, 0x92),
                (99, 0x93),
            ] {
                rig.key(code, true);
                rig.key(code, false);
                expected.extend([Input::Down(Ctl::Key(usage)), Input::Up(Ctl::Key(usage))]);
            }
            for (button, logical) in [(8, 4), (9, 5)] {
                rig.button(button, true);
                rig.button(button, false);
                expected.extend([
                    Input::Down(Ctl::Button(logical)),
                    Input::Up(Ctl::Button(logical)),
                ]);
            }
            rig.move_rel(5, 2);
            let got = rig.collect(|c| {
                matches!(
                    c,
                    Captured::Input {
                        input: Input::Motion { .. },
                        ..
                    }
                )
            });
            expected.push(Input::Motion { dx: 5, dy: 2 });
            assert_eq!(Rig::inputs(&got), expected);
            rig.ctl().set_mode(CaptureMode::Observe).unwrap();
            assert!(rig.wait_free(true) && rig.wait_free(false));
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_suppress_grabs_and_forwards_input() {
            let mut rig = Rig::new(4096);
            rig.warp(500, 500);
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            assert_eq!(rig.try_grab_keyboard(), GrabStatus::ALREADY_GRABBED);
            assert_eq!(rig.try_grab_pointer(), GrabStatus::ALREADY_GRABBED);
            rig.key(K_A, true);
            rig.key(K_A, false);
            rig.button(1, true);
            rig.button(1, false);
            rig.button(4, true);
            rig.button(4, false);
            rig.move_rel(12, -5);
            let got = rig.collect(|c| {
                matches!(
                    c,
                    Captured::Input {
                        input: Input::Motion { .. },
                        ..
                    }
                )
            });
            let i = Rig::inputs(&got);
            assert_eq!(
                i,
                [
                    Input::Down(Ctl::Key(A)),
                    Input::Up(Ctl::Key(A)),
                    Input::Down(Ctl::Button(1)),
                    Input::Up(Ctl::Button(1)),
                    Input::Scroll { dx: 0, dy: 120 },
                    Input::Motion { dx: 12, dy: -5 },
                ]
            );
            // Suppress tidak mengirim Pointer (kursor beku, posisinya tak bermakna)
            assert!(
                !got.iter().any(|c| matches!(c, Captured::Pointer { .. })),
                "{got:?}"
            );
            // The cursor is held again before remote motion is delivered.
            assert_eq!(rig.pos(), (500, 500), "kursor beku di jangkar");
            rig.warp(1, 1);
            assert_eq!(rig.pos(), (500, 500), "confinement restored after motion");
            // Kembali ke Observe memulihkan grab
            rig.ctl().set_mode(CaptureMode::Observe).unwrap();
            assert!(rig.wait_free(true), "grab keyboard harus bebas");
            assert!(rig.wait_free(false), "grab pointer harus bebas");
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_k1_x11_review_local_down_rejects_grab_and_anchor_confines() {
            let mut rig = Rig::new(64);
            rig.key(K_CTRL, true);
            rig.sync();
            assert_eq!(
                rig.ctl()
                    .set_mode(CaptureMode::Suppress)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::WouldBlock
            );
            assert!(rig.ctl().suppress_started_at().is_none());
            assert!(rig.wait_free(true) && rig.wait_free(false));
            rig.key(K_CTRL, false);
            rig.button(8, true);
            rig.sync();
            assert_eq!(
                rig.ctl()
                    .set_mode(CaptureMode::Suppress)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::WouldBlock
            );
            rig.button(8, false);
            rig.sync();
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            let anchor = rig.pos();
            // WarpPointer produces no raw motion: only server confinement can hold here.
            rig.warp(1, 1);
            assert_eq!(rig.pos(), anchor);
            rig.ctl().set_mode(CaptureMode::Observe).unwrap();
            rig.warp(1, 1);
            assert_eq!(rig.pos(), (1, 1));
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_suppress_is_would_block_when_grab_busy() {
            let rig = Rig::new(64);
            // Klien lain memegang pointer.
            let other = rig
                .x
                .grab_pointer(
                    true,
                    rig.root,
                    x11rb::protocol::xproto::EventMask::NO_EVENT,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    x11rb::NONE,
                    x11rb::NONE,
                    CURRENT_TIME,
                )
                .unwrap()
                .reply()
                .unwrap();
            assert_eq!(other.status, GrabStatus::SUCCESS);
            let e = rig.ctl().set_mode(CaptureMode::Suppress).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
            rig.x.ungrab_pointer(CURRENT_TIME).unwrap();
            rig.x.flush().unwrap();
            // grab keyboard yang sempat diambil dikembalikan: tidak ada sisa
            assert!(rig.wait_free(true), "grab keyboard tersisa");
            assert!(rig.wait_free(false));
            // lalu berhasil
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_chord_returns_local_and_swallows_the_chord_key() {
            let mut rig = Rig::new(4096);
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            for k in [K_CTRL, K_ALT, K_SHIFT, K_ESC] {
                rig.key(k, true);
            }
            let got = rig.collect(|c| matches!(c, Captured::Chord(_)));
            // Hanya modifier yang terkirim sebelum Chord; Esc tidak.
            let i = Rig::inputs(&got);
            assert_eq!(
                i,
                vec![down_in(CTRL), down_in(ALT), down_in(SHIFT)],
                "{got:?}"
            );
            assert_eq!(got.last(), Some(&Captured::Chord(ChordAction::ReturnLocal)));
            // Turun ke Observe: pointer bebas, keyboard masih ditahan sampai Esc dilepas.
            assert!(rig.wait_free(false), "grab pointer harus lepas");
            assert_eq!(rig.try_grab_keyboard(), GrabStatus::ALREADY_GRABBED);
            // repeat dan Up Esc ditelan (tidak menjadi Input) lalu grab keyboard lepas
            rig.key(K_ESC, false);
            assert!(
                rig.wait_free(true),
                "grab keyboard lepas setelah Up tuts chord"
            );
            for k in [K_SHIFT, K_ALT, K_CTRL] {
                rig.key(k, false);
            }
            // Observe filters regular keys; synchronize with pointer motion to confirm
            // neither Esc nor any stale chord leaked after releasing the chord keys.
            rig.move_rel(5, 0);
            let tail = rig.collect(|c| matches!(c, Captured::Pointer { .. }));
            let ti = Rig::inputs(&tail);
            assert!(
                !ti.iter()
                    .any(|i| matches!(i, Input::Up(Ctl::Key(_)) | Input::Down(Ctl::Key(_)))),
                "Key leaked in Observe: {ti:?}"
            );
            assert!(!tail.iter().any(|c| matches!(c, Captured::Chord(_))));
            // dapat masuk Suppress lagi
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
        }

        fn down_in(u: u16) -> Input {
            Input::Down(Ctl::Key(u))
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_custom_chord_and_invalid_chord_keep_old() {
            let mut rig = Rig::new(4096);
            rig.ctl().set_chord(&chord("KeyA")).unwrap(); // Ctrl+Alt+Shift+A
            assert!(rig.ctl().set_chord(&chord("Nope")).is_err());
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            for k in [K_CTRL, K_ALT, K_SHIFT, K_A] {
                rig.key(k, true);
            }
            let got = rig.collect(|c| matches!(c, Captured::Chord(_)));
            assert!(!Rig::inputs(&got).contains(&down_in(A)), "{got:?}");
            rig.key(K_A, false);
            assert!(rig.wait_free(true));
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_watchdog_forces_local_and_releases_grab() {
            let rig = Rig::new(4096);
            rig.ctl()
                .set_watchdog(Some(Duration::from_millis(150)))
                .unwrap();
            let t0 = Instant::now();
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            assert_eq!(rig.try_grab_keyboard(), GrabStatus::ALREADY_GRABBED);
            let got = rig.collect(|c| matches!(c, Captured::ForceLocal(_)));
            assert_eq!(
                got.last(),
                Some(&Captured::ForceLocal(ForceReason::Watchdog)),
                "{got:?}"
            );
            assert!(t0.elapsed() < Duration::from_secs(2));
            assert!(rig.wait_free(true) && rig.wait_free(false));
            // sumber tetap hidup: Suppress lagi lalu Observe
            rig.ctl().set_watchdog(None).unwrap();
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            rig.ctl().set_mode(CaptureMode::Observe).unwrap();
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_overflow_forces_local_without_blocking_the_thread() {
            let mut rig = Rig::new(1); // engine tidak menguras
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            for _ in 0..20 {
                rig.key(K_A, true);
                rig.key(K_A, false);
            }
            // tanpa menguras antrean: setelah > 250 ms capture turun sendiri
            assert!(
                rig.wait_free(true) && rig.wait_free(false),
                "grab harus lepas"
            );
            // utas capture tidak terblokir: Control tetap responsif
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            rig.ctl().set_mode(CaptureMode::Observe).unwrap();
            // konsumen menguras: tak ada yang hilang dan ForceLocal(Overflow) ada
            let mut all = Vec::new();
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                all.extend(rig.rx.try_iter());
                if all.contains(&Captured::ForceLocal(ForceReason::Overflow)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                all.contains(&Captured::ForceLocal(ForceReason::Overflow)),
                "{all:?}"
            );
            let downs = Rig::inputs(&all)
                .iter()
                .filter(|i| matches!(i, Input::Down(Ctl::Key(A))))
                .count();
            assert_eq!(downs, 20, "Down tidak boleh hilang");
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_any_held_reads_server_state() {
            let mut rig = Rig::new(4096);
            rig.wait_held(false);
            rig.key(K_A, true);
            rig.wait_held(true);
            rig.key(K_A, false);
            rig.wait_held(false);
            rig.button(1, true);
            rig.wait_held(true); // tombol tertahan
            rig.button(1, false);
            rig.wait_held(false);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_warp_and_release_return_to_local_at_position() {
            let rig = Rig::new(4096);
            rig.ctl().warp(120, 340).unwrap();
            rig.wait_pos((120, 340));
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            rig.ctl().release(None, Some((60, 70))).unwrap();
            rig.wait_pos((60, 70));
            assert!(rig.wait_free(true) && rig.wait_free(false));
            // idempoten
            rig.ctl().release(None, Some((60, 70))).unwrap();
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_stop_and_drop_release_everything() {
            let rig = Rig::new(64);
            // Koneksi capture ditahan terbuka lewat `keep`: grab hanya bisa lepas karena ungrab
            // eksplisit (`halt`), bukan karena server melepasnya saat koneksi putus.
            for explicit in [true, false] {
                let (tx, _rx) = sync_channel(8);
                let ctl = xcap::start(tx).unwrap();
                ctl.set_mode(CaptureMode::Suppress).unwrap();
                assert_eq!(rig.try_grab_keyboard(), GrabStatus::ALREADY_GRABBED);
                let keep = ctl.x.as_ref().unwrap().conn.clone();
                let t0 = Instant::now();
                if explicit {
                    Box::new(ctl).stop();
                } else {
                    drop(ctl);
                }
                assert!(
                    t0.elapsed() < Duration::from_secs(2),
                    "stop tidak boleh menggantung"
                );
                assert!(
                    rig.wait_free(true),
                    "grab keyboard harus bebas (koneksi masih terbuka, explicit={explicit})"
                );
                assert!(
                    rig.wait_free(false),
                    "grab pointer harus bebas (koneksi masih terbuka, explicit={explicit})"
                );
                drop(keep);
            }
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_consumer_gone_releases_grab() {
            let mut rig = Rig::new(4);
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            let (_tx, rx2) = sync_channel(1);
            rig.rx = rx2; // konsumen asli di-drop
            rig.key(K_A, true);
            rig.key(K_A, false);
            assert!(
                rig.wait_free(true) && rig.wait_free(false),
                "grab lepas saat konsumen hilang"
            );
        }

        /// kabel `timer_loop` -> `timer_done`. Koneksi putus (`lost`) saat antrean engine
        /// penuh: utas pengawas sungguhan TIDAK boleh keluar sebelum `Stopped(Fatal)` terkuras.
        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_timer_thread_drains_stopped_fatal_after_lost_with_full_queue() {
            let (tx, rx) = sync_channel(1);
            let ctl = xcap::start(tx).expect("capture start (butuh server X)");
            let t0 = Instant::now();
            ctl.shared.lock().pump.pointer(1, 2, t0); // antrean (kapasitas 1) penuh
            ctl.shared.lost();
            // Beri waktu utas pengawas mengamati `stop`+`lost`; bila ia keluar dini, backlog
            // tidak pernah dikuras oleh siapa pun.
            std::thread::sleep(Duration::from_millis(200));
            let mut got = Vec::new();
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if let Ok(c) = rx.recv_timeout(Duration::from_millis(50)) {
                    let fatal = c == Captured::Stopped(tetituts::ports::StopReason::Fatal);
                    got.push(c);
                    if fatal {
                        break;
                    }
                }
            }
            assert!(
                got.contains(&Captured::Stopped(tetituts::ports::StopReason::Fatal)),
                "Stopped(Fatal) tidak terkuras: {got:?}"
            );
            drop(ctl);
        }

        /// Kumpulkan semua yang datang selama `dur` (tanpa panik bila kosong).
        fn drain_for(rig: &Rig, dur: Duration) -> Vec<Captured> {
            let end = Instant::now() + dur;
            let mut got = Vec::new();
            loop {
                let left = end.saturating_duration_since(Instant::now());
                match rig.rx.recv_timeout(left) {
                    Ok(c) => got.push(c),
                    Err(_) => return got,
                }
            }
        }

        fn inject_a_and_motion(sink: &mut crate::x11::inject::Sink) {
            use tetituts::ports::InputSink;
            sink.dispatch(Input::Down(Ctl::Key(A))).unwrap();
            sink.dispatch(Input::Up(Ctl::Key(A))).unwrap();
            sink.dispatch(Input::Motion { dx: 7, dy: 0 }).unwrap();
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_own_injection_is_not_recaptured() {
            let rig = Rig::new(4096);
            let mut sink = crate::x11::inject::Sink::arm().expect("arm");
            inject_a_and_motion(&mut sink);
            let got = drain_for(&rig, Duration::from_millis(1000));
            assert!(
                !got.iter()
                    .any(|c| matches!(c, Captured::Input { .. } | Captured::Pointer { .. })),
                "LOOPBACK: injeksi sendiri dicapture ulang: {got:?}"
            );
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_foreign_xtest_outside_own_window_is_captured() {
            let mut rig = Rig::new(4096);
            let mut sink = crate::x11::inject::Sink::arm().expect("arm");
            inject_a_and_motion(&mut sink);
            drop(sink);
            // jendela injeksi sendiri lapuk; injeksi XTEST klien lain (Rig) harus tercapture
            std::thread::sleep(Duration::from_millis(500));
            assert!(!crate::x11::inject::own_injection_active());
            drain_for(&rig, Duration::from_millis(100));
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            rig.key(K_A, true);
            rig.key(K_A, false);
            rig.move_rel(7, 0);
            let got = rig.collect(|c| {
                matches!(
                    c,
                    Captured::Input {
                        input: Input::Motion { .. },
                        ..
                    }
                )
            });
            let i = Rig::inputs(&got);
            assert!(
                i.contains(&down_in(A)),
                "XTEST klien lain tercapture: {got:?}"
            );
            assert!(i.contains(&Input::Up(Ctl::Key(A))), "{got:?}");
            assert!(i.contains(&Input::Motion { dx: 7, dy: 0 }), "{got:?}");
        }

        /// review-WS-71-ulang-1 R-1: penanda injeksi sendiri berbatas ekor walau `Sink` masih
        /// menahan tuts: XTEST klien lain > ekor kemudian tercapture, Up sendiri tetap dibuang.
        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_foreign_xtest_while_sink_holds_key_is_captured() {
            use tetituts::ports::InputSink;
            let rig = Rig::new(4096);
            let mut sink = crate::x11::inject::Sink::arm().expect("arm");
            sink.dispatch(Input::Down(Ctl::Key(A))).unwrap();
            // melewati delay autorepeat server (660 ms) dan ekor 200 ms
            std::thread::sleep(Duration::from_millis(1500));
            assert!(
                !crate::x11::inject::own_injection_active(),
                "penanda tak berujung selama A tertahan"
            );
            rig.move_rel(7, 0);
            let mut got = rig.collect(|c| matches!(c, Captured::Pointer { .. }));
            sink.dispatch(Input::Up(Ctl::Key(A))).unwrap();
            got.extend(drain_for(&rig, Duration::from_millis(500)));
            let i = Rig::inputs(&got);
            assert!(
                i.contains(&Input::Motion { dx: 7, dy: 0 }),
                "XTEST klien lain saat Sink menahan tuts tertelan: {got:?}"
            );
            assert!(
                !i.iter()
                    .any(|x| matches!(x, Input::Down(Ctl::Key(A)) | Input::Up(Ctl::Key(A)))),
                "LOOPBACK: tuts tahan sendiri dicapture ulang: {got:?}"
            );
        }

        /// Menahan Xvfb (SIGSTOP) dan SELALU melanjutkannya (juga saat tes panik).
        struct Frozen(String);

        impl Frozen {
            fn xvfb() -> Frozen {
                let pid = crate::x11::xvfb_pid();
                let pid = pid.to_string();
                // `kill` bawaan sh (citra tanpa /bin/kill).
                Self::signal(&pid, "STOP");
                Frozen(pid)
            }

            fn signal(pid: &str, sig: &str) {
                let ok = std::process::Command::new("sh")
                    .args(["-c", &format!("kill -{sig} {pid}")])
                    .status()
                    .is_ok_and(|s| s.success());
                assert!(ok, "kill -{sig} {pid} gagal");
            }
        }

        impl Drop for Frozen {
            fn drop(&mut self) {
                let _ = std::process::Command::new("sh")
                    .args(["-c", &format!("kill -CONT {}", self.0)])
                    .status();
            }
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_unresponsive_server_forces_local() {
            let rig = Rig::new(4096);
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            let frozen = Frozen::xvfb();
            // ping tiap 1 dtk + ambang `PING_STALL` 3 dtk + tick <= 100 ms: ~4-5 dtk
            let t0 = Instant::now();
            let mut got = Vec::new();
            while t0.elapsed() < Duration::from_secs(9) {
                if let Ok(c) = rig.rx.recv_timeout(Duration::from_millis(100)) {
                    let hit = c == Captured::ForceLocal(ForceReason::TapTimeout);
                    got.push(c);
                    if hit {
                        break;
                    }
                }
            }
            let took = t0.elapsed();
            drop(frozen); // SIGCONT sebelum assert apa pun
            assert!(
                got.contains(&Captured::ForceLocal(ForceReason::TapTimeout)),
                "ForceLocal(TapTimeout) tak datang dalam {took:?}: {got:?}"
            );
            assert!(
                took >= PING_STALL,
                "terlalu cepat untuk ambang ping: {took:?}"
            );
            // server jalan lagi: ungrab yang tertunda diproses, grab benar-benar lepas
            assert!(rig.wait_free(true), "grab keyboard harus bebas");
            assert!(rig.wait_free(false), "grab pointer harus bebas");
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_extended_layout_emergency_chord() {
            let mut rig = Rig::new(64);
            rig.ctl().set_chord(&chord("F24")).unwrap();
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
            for k in [K_CTRL, K_ALT, K_SHIFT, 202] {
                rig.key(k, true);
            }
            let got = rig.collect(|event| matches!(event, Captured::Chord(_)));
            assert_eq!(
                Rig::inputs(&got),
                [down_in(CTRL), down_in(ALT), down_in(SHIFT)]
            );
            assert_eq!(got.last(), Some(&Captured::Chord(ChordAction::ReturnLocal)));
            assert!(rig.wait_free(false));
            for k in [202, K_SHIFT, K_ALT, K_CTRL] {
                rig.key(k, false);
            }
            assert!(rig.wait_free(true));
            rig.ctl().set_mode(CaptureMode::Suppress).unwrap();
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_capture_chord_resets_to_default_on_each_start() {
            let rig = Rig::new(64);
            rig.ctl().set_chord(&chord("KeyQ")).unwrap();
            drop(rig);
            let (tx, _rx) = sync_channel(8);
            let ctl = Source::new().unwrap().start(tx).unwrap();
            // chord bawaan Ctrl+Alt+Shift+Esc berlaku lagi: set_chord bawaan diterima, dan
            // pencocokan bawaan terbukti oleh tes chord di atas (tanpa set_chord).
            ctl.set_chord(&Chord::default()).unwrap();
            ctl.stop();
        }
    }
}
