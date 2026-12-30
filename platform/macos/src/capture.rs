//! Capture input macOS (sisi pengendali): tap Quartz pada utas sendiri dengan CFRunLoop,
//! dibungkus sebagai `InputSource` + `CaptureControl`.
//!
//! KONSTRUKTOR BEKU: `capture::Source::new() -> io::Result<Source>`
//! (impl `tetituts::ports::InputSource`; `start` mengembalikan `Box<capture::Control>`
//! sebagai `Box<dyn CaptureControl>`). Tanda tangan tidak boleh berubah.
//!
//! Mode (satu tap hidup pada satu waktu, diganti oleh utas capture):
//! - `Observe`: tap LISTEN-ONLY untuk pointer (moved/dragged/button/scroll) dan
//!   `flagsChanged` saja. TANPA tap keyboard penuh, jadi tuts biasa tidak terlihat
//!   dan chord tidak dideteksi di sini (U-3(k)); event lokal selalu sampai ke aplikasi.
//! - `Suppress`: tap AKTIF (`kCGEventTapOptionDefault`) yang mengembalikan NULL untuk semua
//!   event non-`TAG` (event lokal dijatuhkan), ditambah tap keyboard penuh. `CursorGuard`
//!   memisahkan kursor dari gerak mouse fisik agar kursor tetap diam dan terlihat.
//!   Tambahan aditif (mode pointer bersama): `set_hide_cursor(true)` membuat `Suppress`
//!   berikutnya juga MENYEMBUNYIKAN kursor (`CursorGuard::hide`, ditegaskan ulang tiap
//!   putaran utas); semua jalur keluar menampilkannya lagi lewat penjaga yang sama, dan
//!   kursor dilompatkan ke titik pulih SEBELUM ditampilkan. Mati sejak tiap `start`.
//!   Aplikasi TIDAK perlu berada di depan (jendela tersembunyi/baki, atau aplikasi lain
//!   aktif): Quartz dapat mengabaikan pemisahan itu untuk proses latar, jadi kursor yang
//!   bergeser dikembalikan ke jangkar lewat warp tanpa jeda (callback + putaran utas) dan
//!   dibaca ulang. Hanya jangkar yang TIDAK bisa dipulihkan yang menurunkan ke `Observe`.
//!   Delta mentah dari field `kCGMouseEventDeltaX/Y`. Event bertanda `keymap::TAG`
//!   selalu dilewatkan.
//!
//! Keselamatan (gagal-terbuka):
//! - `kCGEventTapDisabledByTimeout/ByUserInput` dalam `Suppress` -> turun ke `Observe` lalu
//!   `ForceLocal(TapTimeout)`; pengaktifan ulang otomatis HANYA dalam `Observe`.
//! - Secure Input (`IsSecureEventInputEnabled`): `set_mode(Suppress)` -> `Err(WouldBlock)`;
//!   `Suppress` yang berjalan -> `Observe` + `ForceLocal(SecureInput)`. Sumber tetap hidup
//!   dan pulih sendiri (pemantau berkala memastikan tap `Observe` tetap menyala).
//! - Chord darurat (deteksi hanya dalam `Suppress`), watchdog (`set_watchdog`), dan antrean
//!   macet > 250 ms (`ForceLocal(Overflow)`) menurunkan ke `Observe` tanpa menunggu router.
//! - Izin hilang (pemantauan input, atau Aksesibilitas dalam `Suppress`) ->
//!   `Stopped(PermissionLost)`. Semua jalur keluar (stop, `Drop`, galat, izin hilang,
//!   konsumen hilang, panic) memasang ulang input lokal: tap aktif dilepas dan kursor
//!   kembali mengikuti mouse fisik (penjaga `Drop`).
//! - `start` tidak pernah memunculkan dialog izin: tanpa izin -> `Err(PermissionDenied)`.
//! - Antrean (U-3(n)): callback hanya `try_send`, tidak pernah memblokir. Saat penuh,
//!   `Motion`/`Scroll`/`Pointer` digabung dan `Down`/`Up`/`Chord`/`ForceLocal`/`Stopped`
//!   ditahan di backlog berurutan.
//! - `Captured::Pointer` (hanya `Observe`) memuat posisi global Quartz (titik, sudut
//!   kiri-atas layar utama); penyelarasan ke ruang `MonitorInfo` dilakukan lapisan di atasnya.
//!
//! API pub untuk uji-diri (`selftest::input`): `Control::mode()` (mode aktual),
//! `secure_input_enabled()`, `accessibility_trusted()`, `can_listen()`. Mode dipaksa lewat
//! `set_mode`; jalur turun-otomatis diamati lewat `Captured::ForceLocal`/`Chord` di kanal
//! `start`. Keputusan murni (mesin mode, dekoder) diuji tanpa OS di `input_tests`.

use crate::cursor::{self, CursorGuard};
use crate::held::{Decision, HeldFilter, HeldSnapshot, SuppressLog};
use crate::inject::PX_PER_NOTCH as PX;
use crate::keymap::{self, TAG};
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tetituts::lease::{Control as Ctl, Input};
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, CaptureQueue as Pump, CaptureSettings, Captured, Chord,
    ChordAction, ChordMods, ForceReason, HeldSummary, InputSource, SourceCaps, StopReason,
    TapEvent, TapObserver,
};

type Ref = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        callback: extern "C" fn(Ref, u32, Ref, *mut c_void) -> Ref,
        user: *mut c_void,
    ) -> Ref;
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: Ref, field: u32) -> f64;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventGetLocation(event: Ref) -> Point;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGEventTapIsEnabled(tap: Ref) -> bool;
    fn CGSetLocalEventsSuppressionInterval(seconds: f64) -> i32;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    /// Tidak memunculkan dialog (berbeda dari `...WithOptions`). `bool` agar sama dengan
    /// deklarasi di `permissions.rs`.
    fn AXIsProcessTrusted() -> bool;
}
#[link(name = "Carbon", kind = "framework")]
extern "C" {
    /// `Boolean` (u8): ada aplikasi yang sedang memakai Secure Event Input.
    fn IsSecureEventInputEnabled() -> u8;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    static kCFRunLoopCommonModes: *const c_void;
    fn CFMachPortCreateRunLoopSource(allocator: *const c_void, port: Ref, order: isize) -> Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopStop(runloop: Ref);
    fn CFRunLoopAddSource(runloop: Ref, source: Ref, mode: *const c_void);
    fn CFRunLoopRemoveSource(runloop: Ref, source: Ref, mode: *const c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: bool) -> i32;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRelease(value: *const c_void);
}

/// Observe only relative primary-button drag motion during an AppKit file
/// gesture. Never post, modify or suppress events. All callbacks and teardown
/// share the main run loop, which owns the gesture until the port is invalid.
pub(crate) struct FileMotion {
    port: Ref,
    source: Ref,
    gesture: Arc<crate::edge_drop::Gesture>,
}
impl FileMotion {
    pub(crate) fn start(
        gesture: Arc<crate::edge_drop::Gesture>,
        _: objc2::MainThreadMarker,
    ) -> Option<Self> {
        extern "C" fn on_drag(_: Ref, kind: u32, event: Ref, context: Ref) -> Ref {
            // SAFETY: source is removed before the Arc in FileMotion is dropped.
            unsafe {
                let g = &*context.cast::<crate::edge_drop::Gesture>();
                if kind == 6 && !event.is_null() {
                    if CGEventGetIntegerValueField(event, F_TAG) != TAG {
                        g.motion(
                            CGEventGetDoubleValueField(event, F_DX),
                            CGEventGetDoubleValueField(event, F_DY),
                        );
                    }
                } else {
                    g.end(crate::edge_drop::Phase::Cancelled);
                }
            }
            event
        }
        // SAFETY: kCGSessionEventTap, listen only, kCGEventLeftMouseDragged.
        unsafe {
            let port = CGEventTapCreate(
                1,
                0,
                1,
                1 << 6,
                on_drag,
                Arc::as_ptr(&gesture).cast_mut().cast(),
            );
            if port.is_null() {
                return None;
            }
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
            if source.is_null() {
                CFMachPortInvalidate(port);
                CFRelease(port);
                return None;
            }
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(port, true);
            let tap = Self {
                port,
                source,
                gesture,
            };
            CGEventTapIsEnabled(port).then_some(tap)
        }
    }
    pub(crate) fn finish(&self, phase: crate::edge_drop::Phase) {
        self.gesture.end(phase);
    }
}
impl Drop for FileMotion {
    fn drop(&mut self) {
        self.finish(crate::edge_drop::Phase::Cancelled);
        unsafe {
            CGEventTapEnable(self.port, false);
            CFRunLoopRemoveSource(CFRunLoopGetCurrent(), self.source, kCFRunLoopCommonModes);
            CFMachPortInvalidate(self.port);
            CFRelease(self.source);
            CFRelease(self.port);
        }
    }
}

/// Izin pemantauan input saat ini, tanpa meminta atau memunculkan dialog.
pub fn can_listen() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

/// Izin Aksesibilitas saat ini (dibutuhkan tap aktif), tanpa dialog.
pub fn accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Secure Event Input sedang aktif (mis. kolom kata sandi): tap tidak melihat tuts.
pub fn secure_input_enabled() -> bool {
    unsafe { IsSecureEventInputEnabled() != 0 }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------ mesin mode (murni)

/// Batas antrean macet dalam `Suppress` sebelum turun ke `Observe` (`Overflow`).
const OVERFLOW_AFTER: Duration = Duration::from_millis(250);

/// Sebab turun dari `Suppress` ke `Observe` tanpa menunggu router.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Demote {
    TapTimeout,
    SecureInput,
    Watchdog,
    Overflow,
    Chord,
}

impl Demote {
    /// Kejadian yang dilaporkan ke engine setelah input lokal dipulihkan.
    fn captured(self) -> Captured {
        match self {
            Demote::Chord => Captured::Chord(ChordAction::ReturnLocal),
            Demote::TapTimeout => Captured::ForceLocal(ForceReason::TapTimeout),
            Demote::SecureInput => Captured::ForceLocal(ForceReason::SecureInput),
            Demote::Watchdog => Captured::ForceLocal(ForceReason::Watchdog),
            Demote::Overflow => Captured::ForceLocal(ForceReason::Overflow),
        }
    }
}

/// Reaksi callback terhadap `kCGEventTapDisabledBy*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TapAction {
    /// Dalam `Observe`: nyalakan lagi tap (aman, hanya listen-only).
    Reenable,
    /// Dalam `Suppress`: JANGAN nyalakan lagi; turun ke `Observe`.
    Demote,
}

fn tap_disabled_action(suppressing: bool) -> TapAction {
    if suppressing {
        TapAction::Demote
    } else {
        TapAction::Reenable
    }
}

/// Penolakan masuk `Suppress`: izin dulu (permanen), baru Secure Input (sementara).
fn check_suppress(secure: bool, accessibility: bool, listen: bool) -> io::Result<()> {
    if !listen || !accessibility {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Suppressing input requires Accessibility and Input Monitoring permissions",
        ));
    }
    if secure {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Secure Input is active, which blocks active input capture",
        ));
    }
    Ok(())
}

/// Izin yang hilang menghentikan sumber (`Stopped(PermissionLost)`). Aksesibilitas hanya
/// dibutuhkan tap aktif.
fn permission_lost(mode: CaptureMode, listen: bool, accessibility: bool) -> bool {
    !listen || (mode == CaptureMode::Suppress && !accessibility)
}

/// Keadaan mode: apa yang berlaku dan kapan harus turun. Tanpa OS.
#[derive(Debug)]
struct Machine {
    mode: CaptureMode,
    since: Option<Instant>,
}

impl Machine {
    fn new() -> Self {
        Machine {
            mode: CaptureMode::Observe,
            since: None,
        }
    }

    fn mode(&self) -> CaptureMode {
        self.mode
    }

    /// Idempoten: periode `Suppress` yang sudah berjalan tidak dimulai ulang (watchdog).
    fn set_suppress(&mut self, now: Instant) {
        if self.mode != CaptureMode::Suppress {
            self.mode = CaptureMode::Suppress;
            self.since = Some(now);
        }
    }

    fn set_observe(&mut self) {
        self.mode = CaptureMode::Observe;
        self.since = None;
    }

    /// Turun dari `Suppress`; `None` bila memang sudah `Observe` (tidak ada yang dilaporkan).
    fn demote(&mut self, why: Demote) -> Option<Captured> {
        if self.mode != CaptureMode::Suppress {
            return None;
        }
        self.set_observe();
        Some(why.captured())
    }

    /// Keputusan berkala; hanya relevan dalam `Suppress`. Prioritas: Secure Input,
    /// watchdog, antrean macet.
    fn tick(
        &self,
        now: Instant,
        secure: bool,
        stalled: Option<Duration>,
        watchdog: Option<Duration>,
    ) -> Option<Demote> {
        if self.mode != CaptureMode::Suppress {
            return None;
        }
        if secure {
            return Some(Demote::SecureInput);
        }
        if let (Some(max), Some(since)) = (watchdog, self.since) {
            if now.saturating_duration_since(since) >= max {
                return Some(Demote::Watchdog);
            }
        }
        if stalled.is_some_and(|s| s >= OVERFLOW_AFTER) {
            return Some(Demote::Overflow);
        }
        None
    }
}

// ------------------------------------------------------------ dekoder event (murni)

/// Bidang event Quartz yang dibutuhkan dekoder, dibaca callback.
#[derive(Clone, Copy, Debug, Default)]
struct Raw {
    kind: u32,
    keycode: i64,
    autorepeat: i64,
    button_number: i64,
    dx: i64,
    dy: i64,
    /// Delta gerak presisi penuh (`CGEventGetDoubleValueField`). Field bilangan bulat
    /// memotong pecahan, sehingga gerakan pelan/trackpad hilang dan kursor tujuan tersendat.
    fdx: f64,
    fdy: f64,
    scroll_dx: i64,
    scroll_dy: i64,
    /// `kCGScrollWheelEventIsContinuous`: trackpad/Magic Mouse (delta halus dalam piksel).
    scroll_continuous: bool,
    point_dx: i64,
    point_dy: i64,
    flags: u64,
    x: f64,
    y: f64,
}

/// Nomor field Quartz yang dibaca callback.
const F_BUTTON: u32 = 3;
const F_DX: u32 = 4;
const F_DY: u32 = 5;
const F_AUTOREPEAT: u32 = 8;
const F_KEYCODE: u32 = 9;
const F_SCROLL_DY: u32 = 11; // delta baris sumbu 1 (vertikal)
const F_SCROLL_DX: u32 = 12; // delta baris sumbu 2 (horizontal)
const F_TAG: u32 = 42;
const F_CONTINUOUS: u32 = 88;
const F_POINT_DY: u32 = 96; // PointDeltaAxis1 (vertikal)
const F_POINT_DX: u32 = 97; // PointDeltaAxis2 (horizontal)

/// Baca bidang event lewat `field`; `None` untuk event bertanda `TAG` (hasil suntikan kita).
fn raw_from(
    kind: u32,
    field: impl Fn(u32) -> i64,
    fdelta: (f64, f64),
    flags: u64,
    x: f64,
    y: f64,
) -> Option<Raw> {
    if field(F_TAG) == TAG {
        return None;
    }
    Some(Raw {
        kind,
        keycode: field(F_KEYCODE),
        autorepeat: field(F_AUTOREPEAT),
        button_number: field(F_BUTTON),
        dx: field(F_DX),
        dy: field(F_DY),
        fdx: fdelta.0,
        fdy: fdelta.1,
        scroll_dy: field(F_SCROLL_DY),
        scroll_dx: field(F_SCROLL_DX),
        scroll_continuous: field(F_CONTINUOUS) != 0,
        point_dy: field(F_POINT_DY),
        point_dx: field(F_POINT_DX),
        flags,
        x,
        y,
    })
}

/// Pemetaan keluaran dekoder ke `Captured` (satu-satunya tempat; dipakai `Pump` dan tes).
fn captured_of(o: Out, at: Instant) -> Captured {
    match o {
        Out::Input(input) => Captured::Input { input, at },
        Out::Pointer(x, y) => Captured::Pointer { x, y, at },
        Out::Chord => Demote::Chord.captured(),
    }
}

/// Piksel halus -> 1/120 takik dengan `px_per_notch` piksel per takik. Sisa bertanda
/// (|sisa| < px_per_notch, satuan 1/120 takik x px) dibawa di `rem` agar tidak hilang.
fn scroll_from_points(rem: &mut i64, point: i64, px_per_notch: i64) -> i32 {
    let total = rem.saturating_add(point.saturating_mul(120));
    *rem = total % px_per_notch;
    clamp_i32(total / px_per_notch)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Out {
    Input(Input),
    Pointer(i32, i32),
    Chord,
}

fn mods_from_flags(flags: u64) -> ChordMods {
    ChordMods {
        ctrl: flags & keymap::FLAG_CTRL != 0,
        alt: flags & keymap::FLAG_ALT != 0,
        shift: flags & keymap::FLAG_SHIFT != 0,
        meta: flags & keymap::FLAG_META != 0,
    }
}

fn clamp_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[derive(Default)]
struct Decoder {
    /// Tuts chord yang sedang ditelan sampai `Up`-nya.
    swallow: Option<u16>,
    /// Sisa scroll kontinu (sumbu x, y) yang belum menjadi 1/120 takik utuh.
    scroll_rem: (i64, i64),
    /// Sisa pecahan delta gerak (sumbu x, y) yang belum menjadi satu titik utuh.
    motion_rem: (f64, f64),
    /// Bit perangkat modifier yang sudah dilaporkan tertahan.
    held_mods: u64,
}

impl Decoder {
    /// Delta gerak utuh dengan sisa pecahan dibawa ke event berikutnya. Tanpa nilai presisi
    /// (tes, event sintetis) dipakai field bilangan bulat.
    fn motion_delta(&mut self, raw: &Raw) -> (i32, i32) {
        let precise =
            raw.fdx.is_finite() && raw.fdy.is_finite() && (raw.fdx != 0.0 || raw.fdy != 0.0);
        if !precise {
            self.motion_rem = (0.0, 0.0);
            return (clamp_i32(raw.dx), clamp_i32(raw.dy));
        }
        let step = |rem: &mut f64, d: f64| {
            let total = *rem + d;
            let whole = total.trunc();
            *rem = total - whole;
            whole.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        };
        (
            step(&mut self.motion_rem.0, raw.fdx),
            step(&mut self.motion_rem.1, raw.fdy),
        )
    }

    /// `suppress`: tap aktif. Tuts biasa hanya dilihat dalam `Suppress`; `Pointer` hanya
    /// dalam `Observe` (kursor beku dalam `Suppress`, posisinya tak bermakna).
    fn decode(&mut self, chord: &Chord, suppress: bool, raw: &Raw, out: &mut dyn FnMut(Out)) {
        match raw.kind {
            10 | 11 if !suppress => {}
            10 | 11 if keymap::usage_for(raw.keycode).is_some_and(keymap::is_modifier) => {
                self.flags_changed(raw, out);
            }
            10 => {
                // Auto-repeat tidak diteruskan: pengulangan di tujuan dikelola sisi sana.
                let Some(usage) = keymap::usage_for(raw.keycode) else {
                    return;
                };
                if raw.autorepeat != 0 {
                    return;
                }
                if chord.matches(mods_from_flags(raw.flags), usage) {
                    self.swallow = Some(usage);
                    out(Out::Chord);
                    return;
                }
                self.flags_changed(raw, out);
                out(Out::Input(Input::Down(Ctl::Key(usage))));
            }
            11 => {
                let Some(usage) = keymap::usage_for(raw.keycode) else {
                    return;
                };
                if self.swallow == Some(usage) {
                    self.swallow = None;
                    return;
                }
                out(Out::Input(Input::Up(Ctl::Key(usage))));
            }
            12 => self.flags_changed(raw, out),
            1..=4 | 25 | 26 => {
                let button = match raw.kind {
                    1 | 2 => 1,
                    3 | 4 => 2,
                    _ if (2..=4).contains(&raw.button_number) => raw.button_number as u16 + 1,
                    _ => return,
                };
                out(Out::Input(if matches!(raw.kind, 1 | 3 | 25) {
                    Input::Down(Ctl::Button(button))
                } else {
                    Input::Up(Ctl::Button(button))
                }));
            }
            5..=7 | 27 => {
                let (dx, dy) = self.motion_delta(raw);
                if dx != 0 || dy != 0 {
                    out(Out::Input(Input::Motion { dx, dy }));
                }
                if !suppress {
                    // Koordinat monitor memakai batas kanan/bawah eksklusif. Titik
                    // pecahan sebelum batas tetap termasuk sel di sebelah dalam.
                    let px = |v: f64| {
                        let f = v.floor();
                        if !f.is_finite() {
                            0
                        } else {
                            f.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
                        }
                    };
                    out(Out::Pointer(px(raw.x), px(raw.y)));
                }
            }
            22 => {
                // positif = horizontal kiri, vertikal atas (sama dengan Quartz).
                if raw.scroll_continuous {
                    // Kontinu: piksel halus dengan akumulator sisa.
                    let dx = scroll_from_points(&mut self.scroll_rem.0, raw.point_dx, PX);
                    let dy = scroll_from_points(&mut self.scroll_rem.1, raw.point_dy, PX);
                    if dx != 0 || dy != 0 {
                        out(Out::Input(Input::Scroll { dx, dy }));
                    }
                } else {
                    // Diskrit: garis Quartz -> 1/120 takik; sisa kontinu dibuang saat mode berganti.
                    self.scroll_rem = (0, 0);
                    out(Out::Input(Input::Scroll {
                        dx: clamp_i32(raw.scroll_dx.saturating_mul(120)),
                        dy: clamp_i32(raw.scroll_dy.saturating_mul(120)),
                    }));
                }
            }
            _ => {}
        }
    }

    /// Bandingkan bit perangkat kiri/kanan dengan yang sudah dilaporkan: hanya perubahan
    /// nyata yang menjadi `Down`/`Up` (duplikat dibuang, event yang terlewat disinkronkan).
    /// Tuts yang menjadi sebab event dilaporkan lebih dulu. CapsLock/Fn tak dipetakan.
    fn flags_changed(&mut self, raw: &Raw, out: &mut dyn FnMut(Out)) {
        let mods = keymap::MODIFIERS;
        let (first, reported) = self.modifier_bits(raw);
        let order = first
            .into_iter()
            .chain((0..mods.len()).filter(|&i| Some(i) != first));
        for i in order {
            let (_, bit) = mods[i];
            let now_down = reported & bit != 0;
            if now_down == (self.held_mods & bit != 0) {
                continue;
            }
            self.held_mods ^= bit;
            let usage = 0xe0 + i as u16;
            out(Out::Input(if now_down {
                Input::Down(Ctl::Key(usage))
            } else {
                Input::Up(Ctl::Key(usage))
            }));
        }
    }

    fn modifier_bits(&self, raw: &Raw) -> (Option<usize>, u64) {
        let mods = keymap::MODIFIERS;
        let first = if matches!(raw.kind, 10..=12) {
            keymap::usage_for(raw.keycode)
                .filter(|&usage| keymap::is_modifier(usage))
                .map(|usage| usize::from(usage - 0xe0))
        } else {
            None
        };
        let mut reported = raw.flags;
        for left in 0..4 {
            let right = left + 4;
            let (group, left_bit) = mods[left];
            let (_, right_bit) = mods[right];
            let sides = left_bit | right_bit;
            if raw.flags & group != 0 && raw.flags & sides == 0 {
                let held = self.held_mods & sides;
                // Sistem bisa melaporkan bit umum saja. Pakai sisi dari tuts penyebab atau
                // keadaan sebelumnya agar pintasan tetap menerima modifier sebelum hurufnya.
                let inferred = match first.filter(|&i| i == left || i == right) {
                    Some(i) if held != mods[i].1 => held ^ mods[i].1,
                    _ if held != 0 => held,
                    _ => left_bit,
                };
                reported |= inferred;
            }
        }
        if let Some(i) = first {
            let (group, bit) = mods[i];
            if matches!(raw.kind, 10 | 11) {
                let sides = bit | mods[i ^ 4].1;
                if raw.flags & sides == 0 {
                    reported &= !sides;
                    if raw.flags & group != 0 {
                        reported |= self.held_mods & sides;
                    }
                }
                if raw.kind == 10 {
                    reported |= bit;
                } else {
                    reported &= !bit;
                }
            }
        }
        (first, reported)
    }
}

// ------------------------------------------------------------ tap

struct Shared {
    log: TapObserver,
    state: Mutex<CaptureSettings>,
    /// Cermin mode aktual (ditulis utas capture setelah tiap transisi).
    suppress_since: Mutex<Option<Instant>>,
    cancel: AtomicBool,
    /// Mode pointer bersama: `Suppress` berikutnya menyembunyikan kursor (`set_hide_cursor`).
    hide_cursor: AtomicBool,
    /// CFRunLoop milik utas capture agar `shutdown`/`set_mode` bisa membangunkannya seketika.
    runloop: Mutex<Option<usize>>,
}

impl Shared {
    fn new(log: TapObserver) -> Arc<Shared> {
        Arc::new(Shared {
            log,
            state: Mutex::new(CaptureSettings::default()),
            suppress_since: Mutex::new(None),
            cancel: AtomicBool::new(false),
            hide_cursor: AtomicBool::new(false),
            runloop: Mutex::new(None),
        })
    }

    fn wake(&self) {
        let runloop = lock(&self.runloop);
        if let Some(rl) = *runloop {
            unsafe { CFRunLoopStop(rl as Ref) };
        }
    }
}

/// Kode tuts dan nomor tombol Quartz memakai ruang penomoran berbeda.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Physical {
    Key(i64),
    Button(i64),
}

impl Physical {
    fn held(&self) -> bool {
        const HID_SYSTEM_STATE: i32 = 1;
        match *self {
            Self::Key(k) => u16::try_from(k)
                .is_ok_and(|k| unsafe { CGEventSourceKeyState(HID_SYSTEM_STATE, k) }),
            Self::Button(b) => u32::try_from(b)
                .is_ok_and(|b| unsafe { CGEventSourceButtonState(HID_SYSTEM_STATE, b) }),
        }
    }
}

fn edge(raw: &Raw, decoder: &Decoder) -> Option<(Physical, bool)> {
    match raw.kind {
        10 | 11 => Some((Physical::Key(raw.keycode), raw.kind == 10)),
        12 => {
            let (side, bits) = decoder.modifier_bits(raw);
            Some((
                Physical::Key(raw.keycode),
                bits & keymap::MODIFIERS[side?].1 != 0,
            ))
        }
        1..=4 | 25 | 26 => {
            let button = match raw.kind {
                1 | 2 => 0,
                3 | 4 => 1,
                _ => raw.button_number,
            };
            Some((Physical::Button(button), matches!(raw.kind, 1 | 3 | 25)))
        }
        _ => None,
    }
}

#[derive(Default)]
struct Owners {
    local: BTreeSet<Physical>,
    remote: BTreeSet<Physical>,
    /// Mode pointer bersama (`set_hide_cursor`): pengikut berada di `Suppress` selama pointer
    /// di perangkat lain, jadi tuts yang tak bisa diterjemahkan (tanpa HID usage, CapsLock, Fn)
    /// dibiarkan bekerja lokal alih-alih ditelan lalu hilang. Mati: perilaku klasik persis.
    pass_unmapped: bool,
}

impl Owners {
    // Saat Observe, snapshot HID mencakup tuts biasa dan input sebelum tap dipasang.
    fn remote_event(&mut self, raw: &Raw, decoder: &Decoder, suppress: bool) -> bool {
        let Some((control, down)) = edge(raw, decoder) else {
            // flagsChanged tanpa sisi modifier = CapsLock/Fn: tidak pernah diteruskan.
            return suppress && !(self.pass_unmapped && raw.kind == 12);
        };
        if !down {
            self.local.remove(&control);
            return self.remote.remove(&control);
        }
        // Down fisik baru (bukan repeat) juga memulihkan ekor yang kehilangan
        // Up ketika OS sempat mematikan tap.
        if !suppress && (raw.kind == 10 && raw.autorepeat == 0 || matches!(raw.kind, 1 | 3 | 25)) {
            self.remote.remove(&control);
        }
        if self.remote.contains(&control) {
            return true;
        }
        // Tidak dicatat sebagai milik remote, sehingga Up-nya ikut lolos (keputusan sama
        // dengan Down); Down yang telanjur ditelan tetap ditelan lewat cabang di atas.
        if self.pass_unmapped && raw.kind == 10 && keymap::usage_for(raw.keycode).is_none() {
            return false;
        }
        if self.local.contains(&control) || raw.autorepeat != 0 && raw.kind == 10 {
            return false;
        }
        if suppress {
            self.remote.insert(control);
        } else if OBSERVE_KINDS.contains(&raw.kind) {
            self.local.insert(control);
        }
        suppress
    }

    /// Keputusan yang sama dipakai untuk filter tap dan pengiriman ke pump.
    fn route(
        &mut self,
        raw: &Raw,
        decoder: &mut Decoder,
        chord: &Chord,
        suppress: bool,
        mut emit: impl FnMut(Out),
    ) -> bool {
        let remote = self.remote_event(raw, decoder, suppress);
        if suppress != remote {
            if remote
                && matches!(raw.kind, 10..=12)
                && keymap::usage_for(raw.keycode).is_some_and(keymap::is_modifier)
            {
                decoder.flags_changed(raw, &mut |_| {});
            }
            return remote;
        }
        let before = decoder.held_mods;
        decoder.decode(chord, suppress, raw, &mut emit);
        // Flags pada huruf dapat mengungkap modifier yang flagsChanged-nya terlewat.
        if suppress && before != decoder.held_mods {
            for (i, (_, bit)) in keymap::MODIFIERS.iter().enumerate() {
                if (before ^ decoder.held_mods) & bit == 0 {
                    continue;
                }
                let key = Physical::Key(i64::from(keymap::keycode(0xe0 + i as u16).unwrap()));
                if decoder.held_mods & bit != 0 {
                    self.remote.insert(key);
                } else {
                    self.remote.remove(&key);
                }
            }
        }
        remote
    }

    fn allow_suppress(&self, physical_held: bool) -> io::Result<()> {
        if physical_held || !self.local.is_empty() || !self.remote.is_empty() {
            Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Physical input is still held down",
            ))
        } else {
            Ok(())
        }
    }
}

/// Held input that must keep the pointer on this Mac. A key the OS still lists
/// as down without any recent key activity is a stale entry and does not count.
fn physical_held(log: &TapObserver) -> Decision {
    static FILTER: Mutex<HeldFilter> = Mutex::new(HeldFilter::new());
    // Read the OS tables before taking the lock.
    let now = held_snapshot();
    let decision = lock(&FILTER).probe(&now);
    decision.report_changes(|event| log(event));
    decision
}

fn held_snapshot() -> HeldSnapshot {
    const HID_SYSTEM_STATE: i32 = 1;
    const KEY_DOWN: u32 = 10;
    HeldSnapshot {
        keys: (0..128u32)
            .filter(|&k| Physical::Key(i64::from(k)).held())
            .fold(0, |mask, k| mask | 1 << k),
        button: (0..32).any(|b| Physical::Button(b).held()),
        // SAFETY: both calls read OS state and take no pointers.
        flags: unsafe { CGEventSourceFlagsState(HID_SYSTEM_STATE) },
        since_key_down: unsafe {
            CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, KEY_DOWN)
        },
    }
}

fn check_anchor(anchor: (f64, f64), actual: io::Result<(f64, f64)>) -> io::Result<()> {
    let actual = actual?;
    if anchor.0.is_finite() && anchor.1.is_finite() && actual == anchor {
        Ok(())
    } else {
        Err(io::Error::other("kursor meninggalkan jangkar"))
    }
}

fn warp_without_pause(x: f64, y: f64) -> io::Result<()> {
    unsafe { CGSetLocalEventsSuppressionInterval(0.0) };
    cursor::warp_cursor(x, y)
}

/// Batas percobaan warp + baca ulang. Untuk proses latar, gerak fisik bisa menyelip di
/// antara warp dan baca ulang; itu sementara dan diulang, bukan alasan turun.
const ANCHOR_TRIES: usize = 8;

/// Warp ke jangkar lalu WAJIB terbaca di jangkar. Galat warp langsung gagal.
fn park_at(
    anchor: (f64, f64),
    mut warp: impl FnMut(f64, f64) -> io::Result<()>,
    mut read: impl FnMut() -> io::Result<(f64, f64)>,
) -> io::Result<()> {
    let mut held = Ok(());
    for _ in 0..ANCHOR_TRIES {
        warp(anchor.0, anchor.1)?;
        held = check_anchor(anchor, read());
        if held.is_ok() {
            break;
        }
    }
    held
}

/// Kursor sudah di jangkar -> tanpa warp. Bergeser (pemisahan diabaikan untuk proses
/// latar) -> kembalikan lewat `park_at`. Galat hanya bila jangkar tak bisa dipulihkan.
fn hold_at(
    anchor: (f64, f64),
    warp: impl FnMut(f64, f64) -> io::Result<()>,
    mut read: impl FnMut() -> io::Result<(f64, f64)>,
) -> io::Result<()> {
    if check_anchor(anchor, read()).is_ok() {
        return Ok(());
    }
    park_at(anchor, warp, read)
}

fn hold_anchor(anchor: (f64, f64)) -> io::Result<()> {
    hold_at(anchor, warp_without_pause, cursor::position)
}

/// Keadaan callback; dimiliki pointer mentah oleh `Engine` dan hanya disentuh utas capture
/// (callback berjalan di dalam `CFRunLoopRunInMode` utas yang sama).
struct Cb {
    shared: Arc<Shared>,
    pump: Pump,
    decoder: Decoder,
    owners: Owners,
    anchor: Option<(f64, f64)>,
    /// Tap yang sedang berlaku (untuk mengaktifkan ulang dalam `Observe`).
    tap: Ref,
    /// Tap yang berlaku adalah tap aktif.
    suppress: bool,
    /// Penurunan yang diminta callback; dijalankan utas capture di luar callback.
    pending: Option<Demote>,
}

const OBSERVE_KINDS: [u32; 12] = [1, 2, 3, 4, 5, 6, 7, 12, 22, 25, 26, 27];
const SUPPRESS_KINDS: [u32; 14] = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27];

extern "C" fn callback(_: Ref, kind: u32, event: Ref, user: *mut c_void) -> Ref {
    let cb = unsafe { &mut *(user as *mut Cb) };
    let at = Instant::now();
    if kind >= 0xffff_fffe {
        // Tap dimatikan sistem (timeout/input pengguna). Dalam Suppress: jangan nyalakan
        // lagi, minta turun ke Observe. Dalam Observe: nyalakan lagi.
        (cb.shared.log)(TapEvent::Disabled);
        match tap_disabled_action(cb.suppress) {
            TapAction::Reenable => {
                cb.owners.local.retain(Physical::held);
                cb.owners.remote.retain(Physical::held);
                unsafe { CGEventTapEnable(cb.tap, true) };
                // Only a tap the system confirms is recorded as back.
                if unsafe { CGEventTapIsEnabled(cb.tap) } {
                    (cb.shared.log)(TapEvent::Enabled);
                }
            }
            TapAction::Demote => {
                *lock(&cb.shared.suppress_since) = None;
                cb.pending.get_or_insert(Demote::TapTimeout);
                unsafe { CFRunLoopStop(CFRunLoopGetCurrent()) };
            }
        }
        return event;
    }
    let loc = unsafe { CGEventGetLocation(event) };
    let Some(raw) = raw_from(
        kind,
        |n| unsafe { CGEventGetIntegerValueField(event, n) },
        unsafe {
            (
                CGEventGetDoubleValueField(event, F_DX),
                CGEventGetDoubleValueField(event, F_DY),
            )
        },
        unsafe { CGEventGetFlags(event) },
        loc.x,
        loc.y,
    ) else {
        return event;
    };
    if let Some(anchor) = cb.anchor {
        // Lokasi event = posisi kursor: bila sama dengan jangkar tidak perlu syscall.
        if cb.pending.is_none() && (loc.x, loc.y) != anchor && hold_anchor(anchor).is_err() {
            *lock(&cb.shared.suppress_since) = None;
            cb.pending = Some(Demote::Watchdog);
            unsafe { CFRunLoopStop(CFRunLoopGetCurrent()) };
        }
    }
    let pending_before = cb.pending.is_some();
    let suppress = cb.suppress && !pending_before;
    let chord = lock(&cb.shared.state);
    cb.owners.pass_unmapped = cb.shared.hide_cursor.load(Ordering::Acquire);
    let remote = cb
        .owners
        .route(&raw, &mut cb.decoder, chord.chord(), suppress, |o| {
            if pending_before {
                return;
            }
            match o {
                Out::Chord => {
                    *lock(&cb.shared.suppress_since) = None;
                    cb.pending.get_or_insert(Demote::Chord);
                    unsafe { CFRunLoopStop(CFRunLoopGetCurrent()) };
                }
                o => cb.pump.push(captured_of(o, at), at),
            }
        });
    if remote {
        std::ptr::null_mut() // event lokal dijatuhkan
    } else {
        event
    }
}

/// Satu tap terpasang di run loop utas capture; `Drop` melepasnya (aman dipanggil dari
/// jalur mana pun, termasuk unwinding).
struct Tap {
    port: Ref,
    source: Ref,
    runloop: Ref,
    location: u32,
}

impl Tap {
    /// `active`: tap aktif (menjatuhkan event) + keyboard penuh; selain itu listen-only
    /// tanpa keyboard. Tap ekor chord juga `active` tetapi dengan `Cb.suppress` salah,
    /// sehingga hanya ekor input milik remote yang ditelan. Belum mengubah `Cb` (lihat `Engine::swap`).
    fn install(cb: *mut Cb, active: bool) -> io::Result<Tap> {
        let kinds: &[u32] = if active {
            &SUPPRESS_KINDS
        } else {
            &OBSERVE_KINDS
        };
        let mask = kinds.iter().fold(0u64, |m, k| m | (1u64 << k));
        unsafe {
            const HID_TAP: u32 = 0;
            const SESSION_TAP: u32 = 1;
            // Tangkap pintasan sistem sedini mungkin. Beberapa konfigurasi izin hanya
            // menyediakan tap sesi untuk aplikasi yang berjalan tanpa hak administrator.
            let create = |location| {
                CGEventTapCreate(location, 0, u32::from(!active), mask, callback, cb.cast())
            };
            let mut location = HID_TAP;
            let mut port = if active {
                create(HID_TAP)
            } else {
                std::ptr::null_mut()
            };
            if port.is_null() {
                location = SESSION_TAP;
                port = create(location);
            }
            if port.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Could not create an event tap. Check Input Monitoring and Accessibility permissions.",
                ));
            }
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
            if source.is_null() {
                CFMachPortInvalidate(port);
                CFRelease(port);
                return Err(io::Error::other(
                    "Could not create a run loop source for the event tap",
                ));
            }
            let runloop = CFRunLoopGetCurrent();
            CFRunLoopAddSource(runloop, source, kCFRunLoopDefaultMode);
            CGEventTapEnable(port, true);
            Ok(Tap {
                port,
                source,
                runloop,
                location,
            })
        }
    }

    fn enabled(&self) -> bool {
        unsafe { CGEventTapIsEnabled(self.port) }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        unsafe {
            CGEventTapEnable(self.port, false);
            CFRunLoopRemoveSource(self.runloop, self.source, kCFRunLoopDefaultMode);
            CFMachPortInvalidate(self.port);
            CFRelease(self.source);
            CFRelease(self.port);
        }
    }
}

/// Perintah ke utas capture untuk mengganti mode atau posisi parkir.
enum Cmd {
    Mode(CaptureMode, mpsc::Sender<io::Result<()>>),
    Park(i32, i32, mpsc::Sender<io::Result<()>>),
    Release((f64, f64), mpsc::Sender<io::Result<()>>),
}

enum Outcome {
    /// `stop`/`Drop`/konsumen hilang.
    Done,
    /// `Stopped(..)` sudah diantrekan.
    Lost,
}

/// Seluruh keadaan utas capture. `Drop` memulihkan input lokal (kursor, lalu tap) sebelum
/// membebaskan `Cb`, apa pun jalur keluarnya.
struct Engine {
    suppress_log: SuppressLog,
    shared: Arc<Shared>,
    cb: *mut Cb,
    tap: Option<Tap>,
    cursor: Option<CursorGuard>,
    origin: Option<(f64, f64)>,
    machine: Machine,
    /// Tap aktif yang masih menunggu Up milik remote di Observe.
    tail: bool,
}

impl Engine {
    fn cb(&mut self) -> &mut Cb {
        // Aman: hanya utas ini yang menyentuh `Cb`, dan tidak ada referensi hidup melintasi
        // `CFRunLoopRunInMode` (satu-satunya tempat callback berjalan).
        unsafe { &mut *self.cb }
    }

    fn swap(&mut self, new: Tap, active: bool) {
        let cb = self.cb();
        cb.tap = new.port;
        cb.suppress = active;
        self.tap = Some(new); // tap lama dilepas di sini
    }

    fn sync_mode(&mut self) {
        self.cb().pump.mode_boundary();
        *lock(&self.shared.suppress_since) = self.machine.since;
    }

    fn restore_cursor(&mut self) -> io::Result<()> {
        self.restore_cursor_with(|at| {
            // Layar bisa berubah selama kendali (monitor dicabut, layar utama berganti)
            // sehingga titik asal tak lagi ada: kursor tetap di tempat OS.
            let _ = hold_anchor(at);
        });
        Ok(())
    }

    /// `warp` = lompat ke titik pulih (diganti tes). Kursor tersembunyi dilompatkan DULU,
    /// baru ditampilkan, agar tidak berkedip di titik lama; tanpa hide urutannya seperti dulu
    /// (asosiasi pulih, lalu lompat).
    fn restore_cursor_with(&mut self, mut warp: impl FnMut((f64, f64))) {
        *lock(&self.shared.suppress_since) = None;
        let at = self.origin.take();
        let hidden = self.cursor.as_ref().is_some_and(CursorGuard::is_hidden);
        if let Some(at) = at.filter(|_| hidden) {
            warp(at);
        }
        self.cursor.take();
        self.cb().anchor = None;
        if let Some(at) = at.filter(|_| !hidden) {
            warp(at);
        }
    }

    /// Simpan penjaga `Suppress`; mode pointer bersama menyembunyikan kursornya dulu. Hide
    /// yang gagal/tak berpengaruh = seperti dulu (kursor beku dan terlihat; `keep_hidden` di
    /// `serve` yang memeriksanya).
    fn keep_cursor(&mut self, mut cursor: CursorGuard) {
        if self.shared.hide_cursor.load(Ordering::Acquire) {
            let _ = cursor.hide();
        }
        self.cursor = Some(cursor);
    }

    /// Input lokal kembali: kursor diasosiasikan DULU (H6), lalu tap aktif dilepas.
    /// Tidak memasang tap pengganti.
    fn restore_local(&mut self) -> io::Result<()> {
        let restored = self.restore_cursor();
        self.tap.take();
        self.tail = false;
        let cb = self.cb();
        cb.suppress = false;
        cb.decoder.swallow = None;
        cb.decoder.scroll_rem = (0, 0);
        restored
    }

    fn restore_observe(&mut self) -> io::Result<()> {
        // Pertahankan tap aktif sampai semua Up remote tertelan, tanpa celah antar-tap.
        if !self.cb().owners.remote.is_empty() {
            let restored = self.restore_cursor();
            let cb = self.cb();
            cb.suppress = false;
            cb.decoder.swallow = None;
            cb.decoder.scroll_rem = (0, 0);
            if !self.tap.as_ref().is_some_and(Tap::enabled) {
                // Tap OS putus. Hanya tunggu tombol yang secara fisik masih tertahan.
                self.cb().owners.remote.retain(|key| key.held());
                if !self.cb().owners.remote.is_empty() {
                    let tap = Tap::install(self.cb, true)?;
                    self.swap(tap, false);
                }
            }
            self.tail = true;
            return restored;
        }
        let restored = self.restore_local();
        self.cb().owners.local.retain(Physical::held);
        let tap = Tap::install(self.cb, false)?;
        self.swap(tap, false);
        restored
    }

    fn verify_hold(&mut self) -> io::Result<()> {
        if !self.tap.as_ref().is_some_and(Tap::enabled) {
            return Err(io::Error::other("The event tap is unavailable"));
        }
        hold_anchor(
            self.cb()
                .anchor
                .ok_or_else(|| io::Error::other("The anchor is inactive"))?,
        )
    }

    fn park(&mut self, x: i32, y: i32) -> io::Result<()> {
        self.verify_hold()?;
        let anchor = (f64::from(x), f64::from(y));
        park_at(anchor, warp_without_pause, cursor::position)?;
        self.cb().anchor = Some(anchor);
        Ok(())
    }

    fn enter_suppress(&mut self) -> io::Result<()> {
        if self.machine.mode() == CaptureMode::Suppress {
            return self.verify_hold();
        }
        check_suppress(
            secure_input_enabled(),
            accessibility_trusted(),
            can_listen(),
        )?;
        let tap = Tap::install(self.cb, true)?;
        if !tap.enabled() {
            return Err(io::Error::other("The active event tap is disabled"));
        }
        // Jangkar titik bulat (seperti `park`): warp ke posisi pecahan belum tentu terbaca
        // persis sama. `floor` menjaga titik tetap di dalam layar.
        let (x, y) = cursor::position()?;
        let anchor = (x.floor(), y.floor());
        // Proses latar: pemisahan bisa ditolak atau diabaikan dan mouse sedang bergerak;
        // penahan lewat warp di bawah yang menjadi bukti.
        let cursor = CursorGuard::for_capture();
        hold_anchor(anchor)?;
        let decision = physical_held(&self.shared.log);
        if let Err(error) = self.cb().owners.allow_suppress(decision.blocked) {
            if self.suppress_log.due(Instant::now()) {
                let owners = &self.cb().owners;
                let event = TapEvent::SuppressBlocked {
                    local: owners.local.len(),
                    remote: owners.remote.len(),
                    summary: decision.summary,
                };
                (self.shared.log)(event);
            }
            return Err(error);
        }
        eprintln!(
            "macOS capture: tap={}, anchor held, anchor={anchor:?}",
            tap.location
        );
        self.swap(tap, true);
        self.tail = false;
        self.keep_cursor(cursor);
        self.origin = Some(anchor);
        self.cb().anchor = Some(anchor);
        self.cb().decoder = Decoder::default();
        self.machine.set_suppress(Instant::now());
        self.sync_mode();
        Ok(())
    }

    fn enter_observe(&mut self) -> io::Result<()> {
        if self.machine.mode() == CaptureMode::Observe {
            return Ok(());
        }
        self.machine.set_observe();
        let r = self.restore_observe();
        self.sync_mode();
        r
    }

    /// Turun otomatis. `false` bila tap `Observe` tak bisa dipasang ulang (sumber mati).
    fn demote(&mut self, why: Demote) -> bool {
        let Some(event) = self.machine.demote(why) else {
            return true;
        };
        let restored = self.restore_observe();
        self.sync_mode();
        self.cb().pump.push(event, Instant::now());
        if restored.is_err() {
            self.cb().pump.push(
                Captured::Stopped(StopReason::PermissionLost),
                Instant::now(),
            );
            return false;
        }
        true
    }

    /// Pemeriksaan berkala (izin, kesiapan tap `Observe`). `false` bila sumber berhenti.
    fn slow_check(&mut self) -> bool {
        let mode = self.machine.mode();
        let accessibility = mode == CaptureMode::Observe || accessibility_trusted();
        if permission_lost(mode, can_listen(), accessibility) {
            self.machine.set_observe();
            let _ = self.restore_local();
            self.sync_mode();
            self.cb().pump.push(
                Captured::Stopped(StopReason::PermissionLost),
                Instant::now(),
            );
            return false;
        }
        if mode == CaptureMode::Observe {
            // Pemulihan kesiapan (mis. setelah Secure Input): tap listen-only boleh
            // dinyalakan ulang kapan saja.
            if let Some(tap) = &self.tap {
                if !tap.enabled() {
                    (self.shared.log)(TapEvent::Disabled);
                    unsafe { CGEventTapEnable(tap.port, true) };
                    if tap.enabled() {
                        (self.shared.log)(TapEvent::Enabled);
                    }
                }
            }
        }
        true
    }

    fn serve(&mut self, cmds: &Receiver<Cmd>) -> Outcome {
        let mut last_slow = Instant::now();
        loop {
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, false) };
            let now = Instant::now();
            if self.shared.cancel.load(Ordering::Acquire) || self.cb().pump.is_disconnected() {
                return Outcome::Done;
            }
            if let Some(why) = self.cb().pending.take() {
                if !self.demote(why) {
                    return Outcome::Lost;
                }
            }
            if self.tail && self.cb().owners.remote.is_empty() {
                // Semua Up remote diterima: kembali ke listen-only.
                if self.restore_observe().is_err() {
                    self.cb().pump.push(
                        Captured::Stopped(StopReason::PermissionLost),
                        Instant::now(),
                    );
                    return Outcome::Lost;
                }
            }
            while let Ok(cmd) = cmds.try_recv() {
                let (mode, ack) = match cmd {
                    Cmd::Mode(mode, ack) => (mode, ack),
                    Cmd::Release(at, ack) => {
                        self.origin = Some(at);
                        let result = if self.machine.mode() == CaptureMode::Suppress {
                            self.enter_observe()
                        } else {
                            self.restore_cursor()
                        };
                        let fatal =
                            result.is_err() && self.tap.as_ref().is_none_or(|tap| !tap.enabled());
                        let _ = ack.send(result);
                        if fatal {
                            self.cb()
                                .pump
                                .push(Captured::Stopped(StopReason::Fatal), Instant::now());
                            return Outcome::Lost;
                        }
                        continue;
                    }
                    Cmd::Park(x, y, ack) => {
                        let result = self.park(x, y);
                        let restored = result.is_ok() || self.demote(Demote::Watchdog);
                        let lost_ack = ack.send(result).is_err();
                        if !restored || lost_ack && !self.demote(Demote::Watchdog) {
                            return Outcome::Lost;
                        }
                        continue;
                    }
                };
                let mut lost = false;
                let fatal = apply_cmd(mode, &ack, |m| match m {
                    CaptureMode::Suppress => {
                        let result = self.enter_suppress();
                        if result.is_err() && self.machine.mode() == CaptureMode::Suppress {
                            lost = !self.demote(Demote::Watchdog);
                        }
                        result
                    }
                    CaptureMode::Observe => self.enter_observe(),
                });
                if lost {
                    return Outcome::Lost;
                }
                if fatal {
                    self.cb().pump.push(
                        Captured::Stopped(StopReason::PermissionLost),
                        Instant::now(),
                    );
                    return Outcome::Lost;
                }
            }
            self.cb().pump.flush(Instant::now());
            let watchdog = lock(&self.shared.state).watchdog();
            let suppressing = self.machine.mode() == CaptureMode::Suppress;
            let secure = suppressing && secure_input_enabled();
            let stalled = self.cb().pump.stalled_for(now);
            if let Some(why) = self.machine.tick(now, secure, stalled, watchdog) {
                if !self.demote(why) {
                    return Outcome::Lost;
                }
            }
            if self.machine.mode() == CaptureMode::Suppress
                && self.verify_hold().is_err()
                && !self.demote(Demote::Watchdog)
            {
                return Outcome::Lost;
            }
            if let Some(guard) = self.cursor.as_mut() {
                guard.keep_hidden(); // hanya bekerja bila penjaga ini menyembunyikan
            }
            if now.saturating_duration_since(last_slow) >= Duration::from_millis(250) {
                last_slow = now;
                if !self.slow_check() {
                    return Outcome::Lost;
                }
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.restore_cursor();
        self.tap.take();
        // Tap sudah dilepas dan di-invalidate: callback tak akan dipanggil lagi.
        unsafe { drop(Box::from_raw(self.cb)) };
    }
}

/// Jawab `set_mode`; `true` bila `Suppress` berhasil tetapi jawaban tak sampai (penerima
/// sudah pergi), sehingga pemanggil tak tahu dan utas harus kembali ke `Observe`.
fn reply_lost_suppress(
    mode: CaptureMode,
    r: io::Result<()>,
    ack: &mpsc::Sender<io::Result<()>>,
) -> bool {
    let ok = r.is_ok();
    let sent = ack.send(r).is_ok();
    mode == CaptureMode::Suppress && ok && !sent
}

/// Satu perintah `set_mode` lewat `enter`; `true` = fatal (kembali ke `Observe` gagal).
fn apply_cmd(
    mode: CaptureMode,
    ack: &mpsc::Sender<io::Result<()>>,
    mut enter: impl FnMut(CaptureMode) -> io::Result<()>,
) -> bool {
    let r = enter(mode);
    let mut fatal = mode == CaptureMode::Observe && r.is_err();
    if reply_lost_suppress(mode, r, ack) {
        // Pemanggil sudah menyerah (timeout) padahal Suppress berhasil: engine
        // mengira masih lokal. Gagal-terbuka: langsung kembali ke Observe.
        fatal = enter(CaptureMode::Observe).is_err();
    }
    fatal
}

/// Tubuh utas capture. `ready` menerima hasil pemasangan tap `Observe` tepat satu kali.
fn run(
    shared: Arc<Shared>,
    tx: SyncSender<Captured>,
    cmds: Receiver<Cmd>,
    ready: mpsc::Sender<io::Result<()>>,
) {
    let cb: *mut Cb = Box::into_raw(Box::new(Cb {
        shared: Arc::clone(&shared),
        pump: Pump::new(tx, Instant::now()),
        decoder: Decoder::default(),
        owners: Owners::default(),
        anchor: None,
        tap: std::ptr::null_mut(),
        suppress: false,
        pending: None,
    }));
    let mut engine = Engine {
        suppress_log: SuppressLog::default(),
        shared,
        cb,
        tap: None,
        cursor: None,
        origin: None,

        machine: Machine::new(),
        tail: false,
    };
    match Tap::install(cb, false) {
        Ok(tap) => engine.swap(tap, false),
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    }
    let _ = ready.send(Ok(()));
    struct PublishedLoop(Arc<Shared>);
    impl Drop for PublishedLoop {
        fn drop(&mut self) {
            *lock(&self.0.runloop) = None;
        }
    }
    let published = PublishedLoop(engine.shared.clone());
    *lock(&engine.shared.runloop) = Some(unsafe { CFRunLoopGetCurrent() } as usize);
    let outcome = engine.serve(&cmds);
    drop(published);
    let _ = engine.restore_local();
    // `Stopped` tidak boleh hilang: beri antrean sedikit waktu mengosong (maks ~1 s).
    if matches!(outcome, Outcome::Lost) {
        for _ in 0..20 {
            engine.cb().pump.flush(Instant::now());
            if !engine.cb().pump.pending() || engine.cb().pump.is_disconnected() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

// ------------------------------------------------------------ Source / Control

pub struct Source {
    log: TapObserver,
}

impl Source {
    /// KONSTRUKTOR BEKU. Tidak memeriksa izin dan tidak memasang tap
    /// (itu terjadi di `start`).
    pub fn new() -> io::Result<Source> {
        Ok(Source {
            log: Arc::new(|_| {}),
        })
    }
}

impl InputSource for Source {
    fn set_tap_observer(&mut self, log: TapObserver) {
        self.log = log;
    }
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        }
    }

    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        if !can_listen() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Input Monitoring permission has not been granted",
            ));
        }
        let shared = Shared::new(self.log.clone());
        let (ready_tx, ready_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        // macOS turns off an event tap that answers too slowly.
        let handle = tetituts::priority::spawn("tetituts-capture", move || {
            run(thread_shared, events, cmd_rx, ready_tx)
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Box::new(Control {
                shared,
                cmds: Mutex::new(cmd_tx),
                thread: Mutex::new(Some(handle)),
            })),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err(io::Error::other(
                    "The capture thread stopped before it was ready",
                ))
            }
        }
    }
}

pub struct Control {
    shared: Arc<Shared>,
    cmds: Mutex<mpsc::Sender<Cmd>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// Batas tunggu jawaban utas capture untuk `set_mode`.
const ACK_TIMEOUT: Duration = Duration::from_millis(1800);

impl Control {
    /// Mode aktual (setelah penurunan otomatis juga), untuk uji-diri dan diagnosis.
    pub fn mode(&self) -> CaptureMode {
        if self.suppress_started_at().is_some() {
            CaptureMode::Suppress
        } else {
            CaptureMode::Observe
        }
    }

    fn shutdown(&self) {
        self.shared.cancel.store(true, Ordering::Release);
        self.shared.wake();
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
            // "Mati sejak tiap `start`" juga berlaku untuk modifier lokal sink.
            crate::inject::LOCAL_MODS.store(false, Ordering::Release);
        }
    }

    #[cfg(test)]
    fn detached() -> Control {
        let (tx, _rx) = mpsc::channel(); // penerima dilepas: utas dianggap sudah berhenti
        Control {
            shared: Shared::new(Arc::new(|_| {})),
            cmds: Mutex::new(tx),
            thread: Mutex::new(None),
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn wait_cursor_ack(rx: Receiver<io::Result<()>>) -> io::Result<()> {
    rx.recv_timeout(ACK_TIMEOUT).map_err(|e| match e {
        RecvTimeoutError::Timeout => {
            io::Error::new(io::ErrorKind::TimedOut, "The cursor command timed out")
        }
        RecvTimeoutError::Disconnected => {
            io::Error::new(io::ErrorKind::BrokenPipe, "Input capture has stopped")
        }
    })?
}

impl CaptureControl for Control {
    fn suppress_started_at(&self) -> Option<Instant> {
        *lock(&self.shared.suppress_since)
    }

    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        // Utas sudah berhenti: input lokal sudah dipulihkan, jadi `Observe` idempoten `Ok`;
        // `Suppress` tak mungkin.
        let gone = || match mode {
            CaptureMode::Observe => Ok(()),
            CaptureMode::Suppress => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Input capture has stopped",
            )),
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        if lock(&self.cmds).send(Cmd::Mode(mode, ack_tx)).is_err() {
            return gone();
        }
        self.shared.wake();
        match ack_rx.recv_timeout(ACK_TIMEOUT) {
            Ok(r) => r,
            Err(RecvTimeoutError::Disconnected) => gone(),
            Err(RecvTimeoutError::Timeout) => {
                if mode == CaptureMode::Suppress {
                    // Jawaban bisa tiba sesudah kita menyerah: Suppress lalu berlaku padahal
                    // engine mengira lokal. Antrekan Observe (diproses sesudahnya), tanpa
                    // menunggu jawaban.
                    let (t, _) = mpsc::channel();
                    let _ = lock(&self.cmds).send(Cmd::Mode(CaptureMode::Observe, t));
                    self.shared.wake();
                }
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The capture thread did not respond to set_mode",
                ))
            }
        }
    }

    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        Ok(()) // backend bukan barriers: tanpa efek
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        if activation.is_some() {
            return Ok(()); // tanpa aktivasi di backend ini: pelepasan lama diabaikan
        }
        if let Some((x, y)) = at {
            let (tx, rx) = mpsc::channel();
            let at = (f64::from(x), f64::from(y));
            if lock(&self.cmds).send(Cmd::Release(at, tx)).is_err() {
                return self.warp(x, y);
            }
            self.shared.wake();
            return wait_cursor_ack(rx);
        }
        self.set_mode(CaptureMode::Observe)
    }

    fn warp(&self, x: i32, y: i32) -> io::Result<()> {
        warp_without_pause(f64::from(x), f64::from(y))
    }

    fn park_cursor(&self, x: i32, y: i32) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        lock(&self.cmds)
            .send(Cmd::Park(x, y, tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Input capture has stopped"))?;
        self.shared.wake();
        wait_cursor_ack(rx)
    }

    fn set_hide_cursor(&self, on: bool) {
        self.shared.hide_cursor.store(on, Ordering::Release);
        // Satu-satunya sinyal "mode pointer bersama" yang sampai ke crate ini: sink ikut.
        crate::inject::LOCAL_MODS.store(on, Ordering::Release);
    }

    fn any_held(&self) -> io::Result<bool> {
        Ok(physical_held(&self.shared.log).blocked)
    }

    fn held_sample(&self) -> io::Result<(bool, Option<HeldSummary>)> {
        let decision = physical_held(&self.shared.log);
        Ok((decision.blocked, Some(decision.summary)))
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        lock(&self.shared.state).set_chord(chord).map_err(|e| {
            io::Error::new(
                e.kind(),
                "The shortcut requires a recognized key and a modifier",
            )
        })
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        lock(&self.shared.state).set_watchdog(max).map_err(|e| {
            io::Error::new(
                e.kind(),
                "The watchdog timeout must be greater than zero (use None to disable it)",
            )
        })
    }

    fn stop(self: Box<Self>) {
        self.shutdown();
    }
}

/// Event tiruan untuk uji (M-1 di `selftest::input`): bidang yang tak disebut bernilai 0.
#[cfg(test)]
pub(crate) struct FakeEvent {
    pub kind: u32,
    pub fields: Vec<(u32, i64)>,
    pub flags: u64,
    pub x: f64,
    pub y: f64,
}

/// Jalur callback tanpa OS: saring `kind` menurut mask tap mode, `raw_from` (tag `TAG`
/// dibuang), `Decoder::decode`, lalu `Pump` nyata (antrean 1024, jadi tanpa penggabungan
/// untuk masukan kecil). `Chord` lewat `essential` seperti jalur `pending`, tanpa turun
/// mode sesudahnya (tetap di `mode`). Tag untuk `field 42` adalah `keymap::TAG`.
#[cfg(test)]
pub(crate) fn simulate(mode: CaptureMode, chord: &Chord, events: &[FakeEvent]) -> Vec<Captured> {
    let suppress = mode == CaptureMode::Suppress;
    let kinds: &[u32] = if suppress {
        &SUPPRESS_KINDS
    } else {
        &OBSERVE_KINDS
    };
    let mut dec = Decoder::default();
    let mut owners = Owners::default();
    let (tx, rx) = mpsc::sync_channel(1024);
    let mut pump = Pump::new(tx, Instant::now());
    let at = Instant::now();
    for ev in events {
        if !kinds.contains(&ev.kind) {
            continue;
        }
        let field = |n| {
            ev.fields
                .iter()
                .rev()
                .find(|(k, _)| *k == n)
                .map_or(0, |&(_, v)| v)
        };
        let Some(raw) = raw_from(ev.kind, field, (0.0, 0.0), ev.flags, ev.x, ev.y) else {
            continue;
        };
        owners.route(&raw, &mut dec, chord, suppress, |o| {
            pump.push(captured_of(o, at), at);
        });
    }
    pump.flush(Instant::now());
    rx.try_iter().collect()
}

#[cfg(test)]
mod input_tests {
    use super::*;
    use std::io::ErrorKind;

    const CHORD_FLAGS: u64 = keymap::FLAG_CTRL | keymap::FLAG_ALT | keymap::FLAG_SHIFT;

    fn run_decode(raw: Raw, chord: &Chord, suppress: bool, dec: &mut Decoder) -> Vec<Out> {
        let mut v = Vec::new();
        dec.decode(chord, suppress, &raw, &mut |o| v.push(o));
        v
    }

    fn key(kind: u32, keycode: i64, flags: u64) -> Raw {
        Raw {
            kind,
            keycode,
            flags,
            ..Raw::default()
        }
    }

    fn flags_ev(keycode: i64, flags: u64) -> Raw {
        key(12, keycode, flags)
    }

    #[test]
    fn input_rejects_invalid_native_codes_and_extra_buttons() {
        assert_eq!(keymap::usage_for(0), Some(0x04));
        assert_eq!(keymap::usage_for(-1), None);
        assert_eq!(keymap::usage_for(65536), None);
        assert_eq!(keymap::usage_for(65535), None);
        let mut dec = Decoder::default();
        let c = Chord::default();
        let mut raw = Raw {
            kind: 25,
            button_number: 2,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(raw, &c, true, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Button(3)))]
        );
        for extra in [5, 31, -1] {
            raw.button_number = extra;
            assert!(run_decode(raw, &c, true, &mut dec).is_empty());
            raw.kind = 26;
            assert!(run_decode(raw, &c, false, &mut dec).is_empty());
            raw.kind = 25;
        }
        assert!(run_decode(key(10, 65535, 0), &c, true, &mut dec).is_empty());
    }

    #[test]
    fn input_observe_ignores_plain_keys_and_never_detects_chord() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        // Tap keyboard tidak ada dalam Observe; bila event nyasar, tidak ada keluaran.
        assert!(run_decode(key(10, 53, CHORD_FLAGS), &c, false, &mut dec).is_empty());
        assert!(run_decode(key(11, 53, CHORD_FLAGS), &c, false, &mut dec).is_empty());
        assert_eq!(dec.swallow, None);
        // Modifier tetap terlihat dalam Observe.
        assert_eq!(
            run_decode(flags_ev(56, 0x2 | keymap::FLAG_SHIFT), &c, false, &mut dec).len(),
            1
        );
    }

    #[test]
    fn input_pointer_only_in_observe_motion_in_both() {
        let c = Chord::default();
        let mv = Raw {
            kind: 5,
            dx: 3,
            dy: -2,
            x: 10.4,
            y: 20.6,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(mv, &c, false, &mut Decoder::default()),
            vec![
                Out::Input(Input::Motion { dx: 3, dy: -2 }),
                Out::Pointer(10, 20)
            ]
        );
        let edge = Raw {
            x: -0.25,
            y: 799.75,
            ..mv
        };
        assert_eq!(
            run_decode(edge, &c, false, &mut Decoder::default()).last(),
            Some(&Out::Pointer(-1, 799))
        );
        assert_eq!(
            run_decode(mv, &c, true, &mut Decoder::default()),
            vec![Out::Input(Input::Motion { dx: 3, dy: -2 })]
        );
        // Drag tombol tengah ikut; drag tombol lain di luar peta tidak (kind 27).
        let drag = Raw {
            kind: 27,
            button_number: 2,
            dx: 1,
            ..Raw::default()
        };
        assert_eq!(run_decode(drag, &c, true, &mut Decoder::default()).len(), 1);
        // Delta besar dijepit, tidak melimpah.
        let huge = Raw {
            kind: 6,
            dx: i64::MAX,
            dy: i64::MIN,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(huge, &c, true, &mut Decoder::default()),
            vec![Out::Input(Input::Motion {
                dx: i32::MAX,
                dy: i32::MIN
            })]
        );
    }

    #[test]
    fn input_pointer_stays_inside_the_monitor_at_fractional_edges() {
        let chord = Chord::default();
        let mut decoder = Decoder::default();
        for (x, y, cell) in [(1439.75, 899.75, (1439, 899)), (-0.25, -0.25, (-1, -1))] {
            let motion = Raw {
                kind: 5,
                dx: 1,
                dy: 1,
                x,
                y,
                ..Raw::default()
            };
            assert_eq!(
                run_decode(motion, &chord, false, &mut decoder).last(),
                Some(&Out::Pointer(cell.0, cell.1))
            );
        }
    }

    #[test]
    fn input_keys_scroll_and_autorepeat_decode_in_suppress() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        let down = key(10, 0, 0);
        assert_eq!(
            run_decode(down, &c, true, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Key(0x04)))]
        );
        let repeat = Raw {
            autorepeat: 1,
            ..down
        };
        assert!(run_decode(repeat, &c, true, &mut dec).is_empty());
        assert_eq!(
            run_decode(key(11, 0, 0), &c, true, &mut dec),
            vec![Out::Input(Input::Up(Ctl::Key(0x04)))]
        );
        let scroll = Raw {
            kind: 22,
            scroll_dy: 2,
            scroll_dx: -1,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(scroll, &c, true, &mut dec),
            vec![Out::Input(Input::Scroll { dx: -120, dy: 240 })]
        );
        let huge = Raw {
            scroll_dy: i64::MAX,
            ..scroll
        };
        assert_eq!(
            run_decode(huge, &c, true, &mut dec),
            vec![Out::Input(Input::Scroll {
                dx: -120,
                dy: i32::MAX
            })]
        );
    }

    #[test]
    fn input_modifier_state_follows_left_and_right_bits() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        let sh = keymap::FLAG_SHIFT;
        let mut step = |code, flags| run_decode(flags_ev(code, flags), &c, false, &mut dec);
        // Shift kiri turun, shift kanan turun, kiri naik (kanan masih tertahan), kanan naik.
        assert_eq!(
            step(56, 0x2 | sh),
            vec![Out::Input(Input::Down(Ctl::Key(0xe1)))]
        );
        assert_eq!(
            step(60, 0x2 | 0x4 | sh),
            vec![Out::Input(Input::Down(Ctl::Key(0xe5)))]
        );
        assert_eq!(
            step(56, 0x4 | sh),
            vec![Out::Input(Input::Up(Ctl::Key(0xe1)))]
        );
        assert_eq!(step(60, 0), vec![Out::Input(Input::Up(Ctl::Key(0xe5)))]);
        // Duplikat tanpa perubahan bit dibuang.
        assert!(step(60, 0).is_empty());
        // Kiri/kanan tiap modifier: Ctrl kanan (62), Cmd kanan (54), Option kanan (61).
        assert_eq!(
            step(62, 0x2000),
            vec![Out::Input(Input::Down(Ctl::Key(0xe4)))]
        );
        assert_eq!(
            step(54, 0x2000 | 0x10),
            vec![Out::Input(Input::Down(Ctl::Key(0xe7)))]
        );
        assert_eq!(
            step(61, 0x2000 | 0x10 | 0x40),
            vec![Out::Input(Input::Down(Ctl::Key(0xe6)))]
        );
        // Event yang terlewat disinkronkan: tuts penyebab dulu, sisanya menurut urutan HID.
        assert_eq!(
            step(54, 0),
            vec![
                Out::Input(Input::Up(Ctl::Key(0xe7))),
                Out::Input(Input::Up(Ctl::Key(0xe4))),
                Out::Input(Input::Up(Ctl::Key(0xe6))),
            ]
        );
    }

    #[test]
    fn input_modifier_ignores_capslock_fn_and_unknown_codes() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        // CapsLock (57) dan Fn (63) tidak punya bit perangkat: tanpa keluaran.
        assert!(run_decode(flags_ev(57, 1 << 16), &c, false, &mut dec).is_empty());
        assert!(run_decode(flags_ev(63, 1 << 23), &c, false, &mut dec).is_empty());
        assert!(run_decode(flags_ev(9999, 0), &c, false, &mut dec).is_empty());
        assert_eq!(dec.held_mods, 0);
    }

    #[test]
    fn input_screenshot_shortcut_recovers_modifier_flags_before_key() {
        let mut decoder = Decoder::default();
        let chord = Chord::default();
        assert_eq!(
            run_decode(flags_ev(60, keymap::FLAG_SHIFT), &chord, true, &mut decoder),
            vec![Out::Input(Input::Down(Ctl::Key(0xe5)))]
        );
        // A Command flagsChanged event was missed. The key event carries the aggregate flags.
        assert_eq!(
            run_decode(
                key(10, 21, keymap::FLAG_SHIFT | keymap::FLAG_META),
                &chord,
                true,
                &mut decoder,
            ),
            vec![
                Out::Input(Input::Down(Ctl::Key(0xe3))),
                Out::Input(Input::Down(Ctl::Key(0x21))),
            ]
        );
    }

    #[test]
    fn input_chord_is_detected_and_its_key_swallowed_in_suppress() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        let esc = key(10, 53, CHORD_FLAGS);
        assert_eq!(run_decode(esc, &c, true, &mut dec), vec![Out::Chord]);
        // Auto-repeat dan Up tuts chord ditelan.
        assert!(run_decode(
            Raw {
                autorepeat: 1,
                ..esc
            },
            &c,
            true,
            &mut dec
        )
        .is_empty());
        assert!(run_decode(Raw { kind: 11, ..esc }, &c, true, &mut dec).is_empty());
        // Setelah itu Escape biasa lewat; superset/subset modifier tidak cocok.
        assert_eq!(
            run_decode(key(10, 53, 0), &c, true, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Key(0x29)))]
        );
        for flags in [CHORD_FLAGS | keymap::FLAG_META, keymap::FLAG_CTRL] {
            let out = run_decode(key(10, 53, flags), &c, true, &mut dec);
            assert!(!out.contains(&Out::Chord));
            assert_eq!(out.last(), Some(&Out::Input(Input::Down(Ctl::Key(0x29)))));
        }
        // Chord kustom (Cmd+Q) menggantikan bawaan.
        let custom = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyQ".into(),
        };
        assert_eq!(
            run_decode(key(10, 12, keymap::FLAG_META), &custom, true, &mut dec),
            vec![Out::Chord]
        );
    }

    #[test]
    fn input_tap_disabled_demotes_only_in_suppress() {
        assert_eq!(tap_disabled_action(true), TapAction::Demote);
        assert_eq!(tap_disabled_action(false), TapAction::Reenable);
    }

    #[test]
    fn input_suppress_rejected_on_secure_input_or_missing_permission() {
        assert!(check_suppress(false, true, true).is_ok());
        assert_eq!(
            check_suppress(true, true, true).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert_eq!(
            check_suppress(false, false, true).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert_eq!(
            check_suppress(false, true, false).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        // Izin hilang didahulukan atas Secure Input.
        assert_eq!(
            check_suppress(true, false, true).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn input_permission_loss_depends_on_mode() {
        use CaptureMode::{Observe, Suppress};
        assert!(!permission_lost(Observe, true, false)); // Aksesibilitas tak perlu di Observe
        assert!(permission_lost(Suppress, true, false));
        assert!(permission_lost(Observe, false, true));
        assert!(permission_lost(Suppress, false, true));
        assert!(!permission_lost(Suppress, true, true));
    }

    #[test]
    fn input_machine_demote_reports_each_reason_once() {
        let t0 = Instant::now();
        let cases = [
            (
                Demote::TapTimeout,
                Captured::ForceLocal(ForceReason::TapTimeout),
            ),
            (
                Demote::SecureInput,
                Captured::ForceLocal(ForceReason::SecureInput),
            ),
            (
                Demote::Watchdog,
                Captured::ForceLocal(ForceReason::Watchdog),
            ),
            (
                Demote::Overflow,
                Captured::ForceLocal(ForceReason::Overflow),
            ),
            (Demote::Chord, Captured::Chord(ChordAction::ReturnLocal)),
        ];
        for (why, expect) in cases {
            let mut m = Machine::new();
            assert_eq!(m.demote(why), None, "Observe: tidak ada yang dilaporkan");
            m.set_suppress(t0);
            assert_eq!(m.demote(why), Some(expect));
            assert_eq!(m.mode(), CaptureMode::Observe);
            assert_eq!(m.demote(why), None, "kedua kali: sudah Observe");
        }
    }

    #[test]
    fn input_machine_tick_priorities_and_watchdog_boundary() {
        let t0 = Instant::now();
        let wd = Some(Duration::from_secs(5));
        let long = Some(Duration::from_secs(1));
        let mut m = Machine::new();
        // Observe: tidak pernah turun.
        assert_eq!(m.tick(t0 + Duration::from_secs(99), true, long, wd), None);
        m.set_suppress(t0);
        assert_eq!(m.tick(t0, false, None, wd), None);
        // Watchdog tepat di batas dan sesudahnya, bukan sebelumnya.
        assert_eq!(
            m.tick(t0 + Duration::from_millis(4999), false, None, wd),
            None
        );
        assert_eq!(
            m.tick(t0 + Duration::from_secs(5), false, None, wd),
            Some(Demote::Watchdog)
        );
        // Tanpa watchdog tidak ada batas.
        assert_eq!(
            m.tick(t0 + Duration::from_secs(9999), false, None, None),
            None
        );
        // Prioritas: Secure Input > watchdog > overflow.
        let late = t0 + Duration::from_secs(10);
        assert_eq!(m.tick(late, true, long, wd), Some(Demote::SecureInput));
        assert_eq!(m.tick(late, false, long, wd), Some(Demote::Watchdog));
        assert_eq!(m.tick(t0, false, long, None), Some(Demote::Overflow));
        // Antrean macet di bawah ambang belum menurunkan.
        assert_eq!(
            m.tick(t0, false, Some(Duration::from_millis(249)), None),
            None
        );
        assert_eq!(
            m.tick(t0, false, Some(Duration::from_millis(250)), None),
            Some(Demote::Overflow)
        );
    }

    #[test]
    fn input_machine_suppress_is_idempotent_and_watchdog_runs_from_period_start() {
        let t0 = Instant::now();
        let mut m = Machine::new();
        m.set_suppress(t0);
        m.set_suppress(t0 + Duration::from_secs(4)); // permintaan ulang tak mereset periode
        let wd = Some(Duration::from_secs(5));
        assert_eq!(
            m.tick(t0 + Duration::from_secs(5), false, None, wd),
            Some(Demote::Watchdog)
        );
        // Periode baru setelah kembali ke Observe lalu Suppress lagi.
        m.set_observe();
        let t1 = t0 + Duration::from_secs(20);
        m.set_suppress(t1);
        assert_eq!(m.tick(t1 + Duration::from_secs(4), false, None, wd), None);
    }

    #[test]
    fn input_full_queue_merges_motion_but_never_drops_essentials() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pump = Pump::new(tx, Instant::now());
        let t = Instant::now();
        pump.input(Input::Down(Ctl::Key(0x04)), t); // mengisi antrean (kapasitas 1)
        pump.input(Input::Motion { dx: 1, dy: 2 }, t);
        pump.input(Input::Motion { dx: 3, dy: 4 }, t);
        pump.push(Demote::Chord.captured(), t);
        pump.input(Input::Up(Ctl::Key(0x04)), t);
        assert!(pump.pending());
        let mut got = Vec::new();
        for _ in 0..10 {
            while let Ok(c) = rx.try_recv() {
                got.push(c);
            }
            pump.flush(Instant::now());
        }
        assert!(!pump.pending());
        let kinds: Vec<_> = got
            .iter()
            .map(|c| match c {
                Captured::Input {
                    input: Input::Down(_),
                    ..
                } => "down",
                Captured::Input {
                    input: Input::Up(_),
                    ..
                } => "up",
                Captured::Input {
                    input: Input::Motion { dx: 4, dy: 6 },
                    ..
                } => "motion4,6",
                Captured::Chord(ChordAction::ReturnLocal) => "chord",
                _ => "lain",
            })
            .collect();
        assert_eq!(kinds, ["down", "motion4,6", "chord", "up"]);
    }

    /// `spill` (antrean penuh lalu event esensial) membangun ulang Scroll/Pointer
    /// gabungan; komponen x/y dan dx/dy tidak boleh tertukar dan urutan terjaga.
    #[test]
    fn input_spill_rebuilds_scroll_and_pointer_in_order() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pump = Pump::new(tx, Instant::now());
        let t = Instant::now();
        pump.input(Input::Down(Ctl::Key(0x04)), t); // mengisi antrean
        pump.input(Input::Scroll { dx: 1, dy: 2 }, t); // tertahan
        pump.pointer(3, 4, t); // tertahan
        pump.input(Input::Up(Ctl::Key(0x04)), t); // spill -> backlog
        let mut got = Vec::new();
        for _ in 0..10 {
            got.extend(rx.try_iter());
            pump.flush(Instant::now());
        }
        got.extend(rx.try_iter());
        assert!(!pump.pending());
        let want = [
            Captured::Input {
                input: Input::Down(Ctl::Key(0x04)),
                at: t,
            },
            Captured::Input {
                input: Input::Scroll { dx: 1, dy: 2 },
                at: t,
            },
            Captured::Pointer { x: 3, y: 4, at: t },
            Captured::Input {
                input: Input::Up(Ctl::Key(0x04)),
                at: t,
            },
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn input_pump_tracks_stall_and_clears_when_drained() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pump = Pump::new(tx, Instant::now());
        let t = Instant::now();
        assert_eq!(pump.stalled_for(t), None);
        pump.input(Input::Down(Ctl::Key(0x04)), t); // terkirim
        assert_eq!(pump.stalled_for(Instant::now()), None);
        pump.input(Input::Up(Ctl::Key(0x04)), t); // penuh: tertahan
        assert!(pump
            .stalled_for(Instant::now() + Duration::from_secs(1))
            .is_some());
        while rx.try_recv().is_ok() {}
        pump.flush(Instant::now());
        while rx.try_recv().is_ok() {}
        pump.flush(Instant::now());
        assert!(!pump.pending());
        assert_eq!(pump.stalled_for(Instant::now()), None);
    }

    #[test]
    fn input_disconnected_consumer_marks_pump_gone_without_blocking() {
        let (tx, rx) = mpsc::sync_channel(1);
        drop(rx);
        let mut pump = Pump::new(tx, Instant::now());
        pump.push(Demote::Chord.captured(), Instant::now());
        assert!(pump.is_disconnected());
        assert_eq!(pump.stalled_for(Instant::now()), None);
    }

    #[test]
    fn input_set_chord_rejects_invalid_and_keeps_previous() {
        let ctl = Control::detached();
        let valid = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyQ".into(),
        };
        ctl.set_chord(&valid).unwrap();
        let no_mod = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: "KeyQ".into(),
        };
        let bad_key = Chord {
            key: "Nope".into(),
            ..valid.clone()
        };
        for bad in [&no_mod, &bad_key] {
            assert_eq!(
                ctl.set_chord(bad).unwrap_err().kind(),
                ErrorKind::InvalidInput
            );
            assert_eq!(lock(&ctl.shared.state).chord(), &valid);
        }
    }

    #[test]
    fn input_set_watchdog_rejects_zero_and_new_control_resets() {
        let ctl = Control::detached();
        assert_eq!(
            ctl.set_watchdog(Some(Duration::ZERO)).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(lock(&ctl.shared.state).watchdog(), None);
        ctl.set_watchdog(Some(Duration::from_secs(5))).unwrap();
        ctl.set_chord(&Chord {
            key: "KeyQ".into(),
            ..Chord::default()
        })
        .unwrap();
        assert_eq!(
            lock(&ctl.shared.state).watchdog(),
            Some(Duration::from_secs(5))
        );
        ctl.set_watchdog(None).unwrap();
        assert_eq!(lock(&ctl.shared.state).watchdog(), None);
        // Control baru (start ulang) kembali ke bawaan.
        let fresh = Control::detached();
        assert_eq!(lock(&fresh.shared.state).chord(), &Chord::default());
        assert_eq!(lock(&fresh.shared.state).watchdog(), None);
    }

    #[test]
    fn input_set_mode_after_thread_exit_is_fail_open() {
        // Utas sudah berhenti (penerima perintah lepas): Observe idempoten, Suppress ditolak.
        let ctl = Control::detached();
        assert_eq!(ctl.mode(), CaptureMode::Observe);
        ctl.set_mode(CaptureMode::Observe).unwrap();
        assert_eq!(
            ctl.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        ctl.set_barriers(1, &[]).unwrap();
        ctl.release(None, None).unwrap(); // tanpa warp: tidak menyentuh kursor nyata
        ctl.release(Some(7), Some((1, 1))).unwrap(); // aktivasi lama diabaikan
    }

    #[test]
    fn input_set_mode_acks_from_capture_thread() {
        // Tanpa OS: utas tiruan menjawab perintah.
        let ctl = Control::detached();
        let (tx, rx) = mpsc::channel::<Cmd>();
        *lock(&ctl.cmds) = tx;
        let worker = std::thread::spawn(move || {
            let Cmd::Mode(mode, ack) = rx.recv().unwrap() else {
                panic!("perintah set_mode diharapkan");
            };
            assert_eq!(mode, CaptureMode::Suppress);
            let _ = ack.send(Err(io::Error::new(ErrorKind::WouldBlock, "secure")));
        });
        assert_eq!(
            ctl.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        worker.join().unwrap();
    }

    /// `Engine` tanpa tap dan tanpa utas: hanya jalur kursor yang disentuh (OS tiruan).
    fn bare_engine(shared: &Arc<Shared>) -> Engine {
        let (tx, _rx) = mpsc::sync_channel(1);
        let cb = Box::into_raw(Box::new(Cb {
            shared: Arc::clone(shared),
            pump: Pump::new(tx, Instant::now()),
            decoder: Decoder::default(),
            owners: Owners::default(),
            anchor: None,
            tap: std::ptr::null_mut(),
            suppress: false,
            pending: None,
        }));
        Engine {
            suppress_log: SuppressLog::default(),
            shared: Arc::clone(shared),
            cb,
            tap: None,
            cursor: None,
            origin: None,
            machine: Machine::new(),
            tail: false,
        }
    }

    #[test]
    fn queued_motion_stays_in_its_capture_mode() {
        let mut e = bare_engine(&Control::detached().shared);
        let (tx, rx) = mpsc::sync_channel(1);
        e.cb().pump = Pump::new(tx, Instant::now());
        let t = Instant::now();
        let remote = t + Duration::from_millis(1);
        let local = remote + Duration::from_millis(1);
        e.cb().pump.input(Input::Motion { dx: 1, dy: 0 }, t); // memenuhi kanal
        e.cb().pump.input(Input::Motion { dx: 2, dy: 0 }, t);
        e.machine.set_suppress(remote);
        e.sync_mode();
        e.cb().pump.input(Input::Motion { dx: 3, dy: 0 }, remote);
        e.machine.set_observe();
        e.sync_mode();
        e.cb().pump.input(Input::Motion { dx: 4, dy: 0 }, local);
        for (dx, at) in [(1, t), (2, t), (3, remote), (4, local)] {
            assert_eq!(
                rx.try_recv().unwrap(),
                Captured::Input {
                    input: Input::Motion { dx, dy: 0 },
                    at
                }
            );
            e.cb().pump.flush(Instant::now());
        }
        assert!(!e.cb().pump.pending());
    }

    #[test]
    fn shared_hide_follows_the_flag_and_every_exit_path_shows_again() {
        use crate::cursor::input_tests::{fake_guard, log, take_log};
        let ctl = Control::detached(); // `Shared` baru seperti tiap `start`: flag mati
        let enter = |e: &mut Engine| {
            let guard = fake_guard();
            take_log(); // buang "assoc0"
            e.keep_cursor(guard);
        };
        let mut e = bare_engine(&ctl.shared);

        // Flag mati: tanpa hide, tanpa pembacaan visibilitas, urutan pulih seperti dulu.
        enter(&mut e);
        e.origin = Some((3.0, 4.0));
        e.restore_cursor_with(|_| log("warp"));
        assert_eq!(take_log(), ["assoc1", "warp"]);
        assert_eq!(crate::inject::os_local_mods(), 0); // sink: tanpa modifier lokal

        ctl.set_hide_cursor(true);
        assert!(crate::inject::LOCAL_MODS.load(Ordering::Acquire));
        // Titik pulih: lompat DULU, baru tampil.
        enter(&mut e);
        e.origin = Some((3.0, 4.0));
        e.restore_cursor_with(|_| log("warp"));
        assert_eq!(take_log(), ["hide", "warp", "show", "assoc1"]);
        // Jalur keluar lain (tanpa titik pulih agar kursor nyata tak disentuh).
        let shown = ["hide", "show", "assoc1"];
        enter(&mut e);
        e.restore_cursor().unwrap(); // Release / tail
        assert_eq!(take_log(), shown);
        enter(&mut e);
        e.restore_local().unwrap(); // turun, izin hilang, akhir utas
        assert_eq!(take_log(), shown);
        enter(&mut e);
        drop(e); // panic / Drop
        assert_eq!(take_log(), shown);

        ctl.set_hide_cursor(false);
        assert_eq!(crate::inject::os_local_mods(), 0); // sink kembali seperti dulu
        let mut e = bare_engine(&ctl.shared);
        enter(&mut e);
        drop(e);
        assert_eq!(take_log(), ["assoc1"]);
    }

    #[test]
    fn input_denied_permission_never_installs_a_tap() {
        let (tx, _rx) = mpsc::sync_channel(1);
        if !can_listen() {
            let err = Source::new().unwrap().start(tx).err().expect("harus gagal");
            assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        } else {
            // Izin ada: tap listen-only aman dipasang; Observe -> Observe idempoten, lalu stop.
            let control = Source::new().unwrap().start(tx).expect("start harus Ok");
            control.set_mode(CaptureMode::Observe).unwrap();
            let _ = control.any_held().unwrap();
            control.stop();
        }
    }

    // ---- WS-20 perbaikan 1 (m-3..m-6)

    /// Field tiruan: yang tak disebut bernilai 0.
    fn fields(list: &[(u32, i64)]) -> impl Fn(u32) -> i64 + '_ {
        move |n| {
            list.iter()
                .rev()
                .find(|(k, _)| *k == n)
                .map_or(0, |&(_, v)| v)
        }
    }

    #[test]
    fn input_raw_from_reads_each_field_from_its_own_number() {
        let list = [
            (3, 2),
            (4, 5),
            (5, 6),
            (8, 1),
            (9, 53),
            (11, 7),
            (12, 8),
            (88, 1),
            (96, 9),
            (97, 10),
        ];
        let raw = raw_from(22, fields(&list), (0.0, 0.0), 0x77, 1.5, 2.5).unwrap();
        assert_eq!(
            (raw.kind, raw.keycode, raw.autorepeat, raw.button_number),
            (22, 53, 1, 2)
        );
        assert_eq!((raw.dx, raw.dy), (5, 6));
        // 11 = vertikal (sumbu 1), 12 = horizontal (sumbu 2); 96/97 sama.
        assert_eq!((raw.scroll_dy, raw.scroll_dx), (7, 8));
        assert_eq!((raw.point_dy, raw.point_dx), (9, 10));
        assert!(raw.scroll_continuous);
        assert_eq!((raw.flags, raw.x, raw.y), (0x77, 1.5, 2.5));
        assert!(
            !raw_from(22, fields(&[]), (0.0, 0.0), 0, 0.0, 0.0)
                .unwrap()
                .scroll_continuous
        );
    }

    #[test]
    fn input_raw_from_drops_tagged_events() {
        assert!(raw_from(5, fields(&[(42, TAG)]), (0.0, 0.0), 0, 0.0, 0.0).is_none());
        assert!(raw_from(5, fields(&[(42, TAG ^ 1)]), (0.0, 0.0), 0, 0.0, 0.0).is_some());
    }

    fn scroll_ev(cont: bool, line: (i64, i64), point: (i64, i64)) -> Raw {
        // (dx, dy)
        Raw {
            kind: 22,
            scroll_continuous: cont,
            scroll_dx: line.0,
            scroll_dy: line.1,
            point_dx: point.0,
            point_dy: point.1,
            ..Raw::default()
        }
    }

    #[test]
    fn input_scroll_continuous_uses_points_and_ignores_line_deltas() {
        let c = Chord::default();
        let mut dec = Decoder::default();
        // Baris 0 (sering pada trackpad), titik 25 vertikal / -15 horizontal.
        let k = 120 / PX;
        assert_eq!(
            run_decode(scroll_ev(true, (0, 0), (-15, 25)), &c, true, &mut dec),
            vec![Out::Input(Input::Scroll {
                dx: (-15 * k) as i32,
                dy: (25 * k) as i32
            })]
        );
        // Baris diabaikan bila kontinu; nol piksel tidak menghasilkan apa-apa.
        assert!(run_decode(scroll_ev(true, (3, 3), (0, 0)), &c, true, &mut dec).is_empty());
        // Diskrit: baris x 120, titik diabaikan.
        assert_eq!(
            run_decode(scroll_ev(false, (-1, 2), (99, 99)), &c, true, &mut dec),
            vec![Out::Input(Input::Scroll { dx: -120, dy: 240 })]
        );
    }

    #[test]
    fn input_scroll_remainder_is_signed_and_carried() {
        // px_per_notch = 7 tidak membagi 120: sisa harus dibawa, bukan hilang.
        let mut rem = 0;
        let mut sum = 0i64;
        for _ in 0..7 {
            sum += i64::from(scroll_from_points(&mut rem, 1, 7)); // 120/7 = 17,14..
            assert!(rem.abs() < 7);
        }
        assert_eq!(sum * 7 + rem, 7 * 120, "tak ada yang hilang");
        // Bertanda: arah negatif simetris.
        let (mut rem, mut sum) = (0, 0i64);
        for _ in 0..7 {
            sum += i64::from(scroll_from_points(&mut rem, -1, 7));
        }
        assert_eq!(sum * 7 + rem, -7 * 120);
        assert!(rem <= 0);
        // Nilai ekstrem dijepit, tidak melimpah.
        let mut rem = 0;
        assert_eq!(scroll_from_points(&mut rem, i64::MAX, 7), i32::MAX);
        assert_eq!(scroll_from_points(&mut rem, i64::MIN, 7), i32::MIN);
    }

    #[test]
    fn input_scroll_remainder_is_dropped_when_mode_switches_to_discrete() {
        let c = Chord::default();
        let mut dec = Decoder {
            scroll_rem: (3, -4), // sisa lama dari kontinu
            ..Decoder::default()
        };
        let _ = run_decode(scroll_ev(false, (1, 0), (0, 0)), &c, true, &mut dec);
        assert_eq!(dec.scroll_rem, (0, 0));
    }

    #[test]
    fn input_other_mouse_drag_always_moves_whatever_the_button() {
        let c = Chord::default();
        for button in [0, 2, 3, 4, 31, -1] {
            let drag = Raw {
                kind: 27,
                button_number: button,
                dx: 4,
                dy: -5,
                x: 7.0,
                y: 8.0,
                ..Raw::default()
            };
            assert_eq!(
                run_decode(drag, &c, true, &mut Decoder::default()),
                vec![Out::Input(Input::Motion { dx: 4, dy: -5 })],
                "tombol {button}"
            );
            assert_eq!(
                run_decode(drag, &c, false, &mut Decoder::default()),
                vec![
                    Out::Input(Input::Motion { dx: 4, dy: -5 }),
                    Out::Pointer(7, 8)
                ],
                "tombol {button}"
            );
        }
        for (kind, input) in [
            (25, Input::Down(Ctl::Button(4))),
            (26, Input::Up(Ctl::Button(4))),
        ] {
            let ev = Raw {
                kind,
                button_number: 3,
                ..Raw::default()
            };
            assert_eq!(
                run_decode(ev, &c, true, &mut Decoder::default()),
                vec![Out::Input(input)]
            );
        }
    }

    #[test]
    fn k1_modifier_as_keyboard_event_is_reported_once() {
        let mut dec = Decoder::default();
        let mut actual = Vec::new();
        for raw in [
            key(10, 59, keymap::FLAG_CTRL),
            key(10, 8, keymap::FLAG_CTRL),
            key(11, 8, keymap::FLAG_CTRL),
            key(11, 59, 0),
            key(10, 9, 0),
        ] {
            actual.extend(run_decode(raw, &Chord::default(), true, &mut dec));
        }
        assert_eq!(
            actual,
            [
                Input::Down(Ctl::Key(0xe0)),
                Input::Down(Ctl::Key(6)),
                Input::Up(Ctl::Key(6)),
                Input::Up(Ctl::Key(0xe0)),
                Input::Down(Ctl::Key(0x19))
            ]
            .map(Out::Input)
        );
    }

    #[test]
    fn k1_park_requires_backend_ack() {
        let ctl = Control::detached();
        let (tx, rx) = mpsc::channel::<Cmd>();
        *lock(&ctl.cmds) = tx;
        let worker = std::thread::spawn(move || drop(rx.recv().unwrap()));
        assert!(ctl.park_cursor(9, 11).is_err());
        worker.join().unwrap();
    }

    #[test]
    fn input_set_mode_suppress_timeout_queues_observe() {
        // Kanal tak dijawab (ACK_TIMEOUT 2 s): perintah kedua harus Observe kompensasi.
        let ctl = Control::detached();
        let (tx, rx) = mpsc::channel::<Cmd>();
        *lock(&ctl.cmds) = tx;
        assert_eq!(
            ctl.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        assert!(matches!(
            rx.try_iter().collect::<Vec<_>>().as_slice(),
            [
                Cmd::Mode(CaptureMode::Suppress, _),
                Cmd::Mode(CaptureMode::Observe, _)
            ]
        ));
    }

    #[test]
    fn input_apply_cmd_returns_to_observe_when_suppress_ack_lost() {
        use CaptureMode::{Observe, Suppress};
        let run = |mode, observe_ok: bool, keep_rx: bool| {
            let (tx, rx) = mpsc::channel();
            let rx = keep_rx.then_some(rx);
            let mut calls = Vec::new();
            let fatal = apply_cmd(mode, &tx, |m| {
                calls.push(m);
                if m == Observe && !observe_ok {
                    Err(io::Error::other("tap"))
                } else {
                    Ok(())
                }
            });
            drop(rx);
            (calls, fatal)
        };
        // Jawaban Suppress hilang: kembali ke Observe; fatal bila itu gagal.
        assert_eq!(run(Suppress, true, false), (vec![Suppress, Observe], false));
        assert_eq!(run(Suppress, false, false), (vec![Suppress, Observe], true));
        // Jawaban sampai: tidak ada kompensasi.
        assert_eq!(run(Suppress, true, true), (vec![Suppress], false));
        assert_eq!(run(Observe, false, true), (vec![Observe], true));
    }

    #[test]
    fn input_suppress_ack_lost_requires_fallback_to_observe() {
        use CaptureMode::{Observe, Suppress};
        let (tx, rx) = mpsc::channel();
        drop(rx); // pemanggil sudah timeout dan pergi
        assert!(reply_lost_suppress(Suppress, Ok(()), &tx));
        // Galat Suppress, atau Observe: tidak ada yang perlu dikembalikan.
        let (tx2, rx2) = mpsc::channel();
        drop(rx2);
        assert!(!reply_lost_suppress(
            Suppress,
            Err(io::Error::other("x")),
            &tx2
        ));
        assert!(!reply_lost_suppress(Observe, Ok(()), &tx2));
        // Jawaban sampai: normal, dan nilainya diteruskan apa adanya.
        let (tx3, rx3) = mpsc::channel();
        assert!(!reply_lost_suppress(Suppress, Ok(()), &tx3));
        assert!(rx3.recv().unwrap().is_ok());
        let (tx4, rx4) = mpsc::channel();
        assert!(!reply_lost_suppress(
            Suppress,
            Err(io::Error::new(ErrorKind::WouldBlock, "s")),
            &tx4
        ));
        assert_eq!(
            rx4.recv().unwrap().unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }

    #[test]
    fn k1_local_down_between_probe_and_ack_owns_up_and_remote_tail_owns_its_up() {
        for (down, up, control) in [
            (
                key(12, 59, keymap::FLAG_CTRL),
                key(12, 59, 0),
                Ctl::Key(0xe0),
            ),
            (key(1, 0, 0), key(2, 0, 0), Ctl::Button(1)),
        ] {
            let mut owners = Owners::default();
            let mut dec = Decoder::default();
            let chord = Chord::default();
            let mut seen = Vec::new();
            assert!(owners.allow_suppress(false).is_ok());
            assert!(!owners.route(&down, &mut dec, &chord, false, |o| seen.push(o)));
            assert!(owners.allow_suppress(false).is_err());
            assert!(!owners.route(&up, &mut dec, &chord, false, |o| seen.push(o)));
            assert_eq!(
                seen,
                [
                    Out::Input(Input::Down(control)),
                    Out::Input(Input::Up(control))
                ]
            );
            seen.clear();
            assert!(owners.allow_suppress(true).is_err());
            assert!(owners.allow_suppress(false).is_ok());
            assert!(owners.route(&down, &mut dec, &chord, true, |o| seen.push(o)));
            assert!(owners.route(&up, &mut dec, &chord, false, |o| seen.push(o)));
            assert_eq!(seen, [Out::Input(Input::Down(control))]);
            assert!(owners.allow_suppress(false).is_ok());
        }
    }

    #[test]
    fn shared_unmapped_keys_and_capslock_act_locally_instead_of_being_lost() {
        const MISSION_CONTROL: i64 = 160;
        assert_eq!(keymap::usage_for(MISSION_CONTROL), None);
        let chord = Chord::default();
        let caps = flags_ev(57, 1 << 16);
        let fn_key = flags_ev(63, 1 << 23);
        let down = key(10, MISSION_CONTROL, 0);
        let up = key(11, MISSION_CONTROL, 0);
        let repeat = Raw {
            autorepeat: 1,
            ..down
        };

        // Klasik (sakelar mati): ditelan, tidak dilaporkan.
        let mut owners = Owners::default();
        let mut dec = Decoder::default();
        let mut seen = Vec::new();
        for raw in [down, repeat, up, caps, fn_key] {
            assert!(owners.route(&raw, &mut dec, &chord, true, |o| seen.push(o)));
        }
        // Down yang telanjur ditelan: Up-nya tetap ditelan walau sakelar baru dinyalakan.
        assert!(owners.route(&down, &mut dec, &chord, true, |o| seen.push(o)));
        owners.pass_unmapped = true;
        assert!(owners.route(&repeat, &mut dec, &chord, true, |o| seen.push(o)));
        assert!(owners.route(&up, &mut dec, &chord, true, |o| seen.push(o)));

        // Mode bersama: lolos ke OS lokal, tidak diteruskan, tidak dicatat milik remote.
        for raw in [down, repeat, caps, fn_key] {
            assert!(!owners.route(&raw, &mut dec, &chord, true, |o| seen.push(o)));
        }
        assert!(owners.allow_suppress(false).is_ok());
        // Up mengikuti Down, juga bila mode sudah turun ke Observe atau sakelar dimatikan.
        assert!(!owners.route(&up, &mut dec, &chord, true, |o| seen.push(o)));
        assert!(!owners.route(&down, &mut dec, &chord, true, |o| seen.push(o)));
        owners.pass_unmapped = false;
        assert!(!owners.route(&up, &mut dec, &chord, false, |o| seen.push(o)));
        assert!(seen.is_empty());

        // Pintasan biasa tetap ditelan dan diteruskan utuh: Cmd kanan + C, urutan Down/Up.
        owners.pass_unmapped = true;
        let cmd = keymap::FLAG_META | 0x10;
        for raw in [
            flags_ev(54, cmd),
            key(10, 8, cmd),
            key(11, 8, cmd),
            flags_ev(54, 0),
        ] {
            assert!(owners.route(&raw, &mut dec, &chord, true, |o| seen.push(o)));
        }
        assert_eq!(
            seen,
            [
                Out::Input(Input::Down(Ctl::Key(0xe7))),
                Out::Input(Input::Down(Ctl::Key(0x06))),
                Out::Input(Input::Up(Ctl::Key(0x06))),
                Out::Input(Input::Up(Ctl::Key(0xe7))),
            ]
        );
        assert!(owners.allow_suppress(false).is_ok());
    }

    #[test]
    fn k1_fresh_local_down_recovers_after_a_missed_remote_up() {
        let mut owners = Owners::default();
        let mut dec = Decoder::default();
        let chord = Chord::default();
        assert!(owners.route(&key(10, 8, 0), &mut dec, &chord, true, |_| {}));
        assert!(!owners.route(&key(10, 8, 0), &mut dec, &chord, false, |_| {}));
        assert!(!owners.route(&key(11, 8, 0), &mut dec, &chord, false, |_| {}));
        assert!(owners.allow_suppress(false).is_ok());
    }

    #[test]
    fn k1_chord_tail_keeps_only_remote_controls_until_their_physical_up() {
        let mut owners = Owners::default();
        let mut dec = Decoder::default();
        let mut output = Vec::new();
        let mut route = |raw, suppress| {
            owners.route(&raw, &mut dec, &Chord::default(), suppress, |o| {
                output.push(o)
            })
        };
        assert!(route(key(10, 53, CHORD_FLAGS), true));
        assert!(route(
            Raw {
                autorepeat: 1,
                ..key(10, 53, CHORD_FLAGS)
            },
            false
        ));
        assert!(!route(key(10, 8, 0), false));
        assert!(!route(key(11, 8, 0), false));
        assert!(route(key(11, 53, 0), false));
        assert!(!route(key(10, 53, 0), false));
        assert_eq!(output, [Out::Chord]);
        assert!(owners.allow_suppress(false).is_ok());
    }

    #[test]
    fn k1_park_checks_warp_and_new_position_before_acceptance() {
        let anchor = (-4., 23.);
        assert!(park_at(
            anchor,
            |_, _| Err(io::Error::other("warp")),
            || panic!("warp gagal")
        )
        .is_err());
        assert!(park_at(anchor, |_, _| Ok(()), || Ok((0., 23.))).is_err());
        assert!(park_at(anchor, |_, _| Ok(()), || Err(io::Error::other("read"))).is_err());
        park_at(
            anchor,
            |x, y| {
                assert_eq!((x, y), anchor);
                Ok(())
            },
            || Ok(anchor),
        )
        .unwrap();
    }

    #[test]
    fn k1_hold_warps_only_a_drifted_cursor_and_fails_when_it_cannot_be_restored() {
        use std::cell::Cell;
        let anchor = (-4., 23.);
        hold_at(anchor, |_, _| panic!("sudah di jangkar"), || Ok(anchor)).unwrap();

        // Bergeser, dan satu gerak fisik menyelip sesudah warp pertama: diulang, tetap ok.
        let (warps, reads) = (Cell::new(0), Cell::new(0));
        hold_at(
            anchor,
            |x, y| {
                assert_eq!((x, y), anchor);
                warps.set(warps.get() + 1);
                Ok(())
            },
            || {
                reads.set(reads.get() + 1);
                Ok(if reads.get() < 3 { (9., 23.) } else { anchor })
            },
        )
        .unwrap();
        assert_eq!(warps.get(), 2);

        // Warp tidak berpengaruh: gagal sesudah batas percobaan, tidak berputar selamanya.
        warps.set(0);
        assert!(hold_at(
            anchor,
            |_, _| {
                warps.set(warps.get() + 1);
                Ok(())
            },
            || Ok((9., 23.))
        )
        .is_err());
        assert_eq!(warps.get(), ANCHOR_TRIES);
        assert!(hold_at(
            anchor,
            |_, _| Err(io::Error::other("warp")),
            || Ok((9., 23.))
        )
        .is_err());
    }

    #[test]
    fn k1_anchor_requires_positive_readback() {
        let at = (-22.0, 65.0);
        assert!(check_anchor(at, Ok(at)).is_ok());
        assert!(check_anchor(at, Ok((-21.75, 65.0))).is_err());
        assert!(check_anchor(at, Ok((f64::NAN, 65.0))).is_err());
        assert!(check_anchor((f64::INFINITY, 65.0), Ok((f64::INFINITY, 65.0))).is_err());
        assert!(check_anchor(at, Err(io::Error::other("Quartz"))).is_err());
    }

    #[test]
    fn input_simulate_follows_the_callback_path() {
        let chord = Chord::default();
        let ev = |kind, fields: Vec<(u32, i64)>| FakeEvent {
            kind,
            fields,
            flags: 0,
            x: 3.0,
            y: 4.0,
        };
        // Observe: keyboard tidak lewat tap (kind 10 tersaring), scroll kontinu dan gerak lewat.
        let got = simulate(
            CaptureMode::Observe,
            &chord,
            &[
                ev(10, vec![(9, 0)]),
                ev(22, vec![(88, 1), (96, 10), (97, -10), (11, 5)]),
                ev(5, vec![(4, 1), (5, 2)]),
                ev(5, vec![(4, 9), (42, TAG)]), // tag: dibuang
            ],
        );
        let k = (120 / PX) as i32;
        assert!(matches!(
            got.as_slice(),
            [
                Captured::Input { input: Input::Scroll { dx, dy }, .. },
                Captured::Input { input: Input::Motion { dx: 1, dy: 2 }, .. },
                Captured::Pointer { x: 3, y: 4, .. },
            ] if *dx == -10 * k && *dy == 10 * k
        ));
        // Suppress: tuts lewat dekoder, chord menjadi Captured::Chord.
        let got = simulate(
            CaptureMode::Suppress,
            &chord,
            &[
                ev(10, vec![(9, 0)]),
                FakeEvent {
                    flags: CHORD_FLAGS,
                    ..ev(10, vec![(9, 53)])
                },
            ],
        );
        assert!(matches!(
            got.as_slice(),
            [
                Captured::Input {
                    input: Input::Down(Ctl::Key(0x04)),
                    ..
                },
                Captured::Chord(ChordAction::ReturnLocal)
            ]
        ));
    }

    #[test]
    fn input_source_caps_are_observe_only() {
        let caps = Source::new().unwrap().caps();
        assert!(caps.pointer_observe && !caps.barriers);
    }
}
