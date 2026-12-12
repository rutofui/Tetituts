//! Uji-diri input dan capture (WS-20 butir 8; K-9, K-LAPORAN). Dipanggil `selftest::run` di
//! thread utama TANPA mengubah `selftest/mod.rs` maupun biner `tetituts-selftest`.
//!
//! Kedua mode membuka jendela uji sendiri (NSWindow + NSTextView), mengaktifkannya, lalu
//! memompa antrean event NSApplication sendiri (`nextEventMatchingMask`) untuk mencatat apa yang
//! diterima jendela. Hanya event tuts yang diteruskan ke jendela (supaya teks sampai ke
//! NSTextView); event mouse hanya dicatat, TIDAK diteruskan (NSTextView memulai loop pelacakan
//! mouse yang memblokir sampai mouse-up).
//!
//! Pengaman K-9: sebelum TIAP aksi, aplikasi ini aktif (depan), jendela uji key, dan titik
//! kursor berada di dalam jendela serta jendela teratas di titik itu (kecuali aksi yang memang
//! hanya `MoveTo`, yaitu pembacaan sudut layar tanpa klik). Bila gagal: aksi dilaporkan `fail`
//! dan seluruh uji berhenti (tidak ada aksi berikutnya yang mengirim input).
//! Semua penantian dibatasi waktu (batas total `TOTAL_BUDGET`). Pembersihan (lepas tuts/tombol
//! sink, pulihkan posisi kursor, mode capture `Observe`, tutup jendela) terjadi di `Drop`,
//! termasuk saat panik. Izin hilang: `Report::missing_permission`; tidak ada dialog izin.

use super::Report;
use crate::{capture, cursor, display, inject, keymap};
use objc2::rc::Retained;
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
    NSTextView, NSWindow, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};
use std::ffi::c_void;
use std::sync::mpsc::{sync_channel, Receiver};
use std::time::{Duration, Instant};
use tetituts::layout::{denormalize, normalize};
use tetituts::lease::{Control, Input};
use tetituts::ports::{
    CaptureControl, CaptureMode, Captured, Chord, ChordAction, ForceReason, InputSink, InputSource,
};
use tetituts::proto::MonitorInfo;

/// Batas total satu mode (detik): aksi sesudahnya berhenti dengan galat.
const TOTAL_BUDGET: Duration = Duration::from_secs(150);
/// Batas aman Suppress: capture turun sendiri ke Observe bila terlampaui (jaring pengaman).
const SAFETY_WATCHDOG: Duration = Duration::from_secs(10);

// NSEventType (nilai mentah).
const EV_LDOWN: u64 = 1;
const EV_LUP: u64 = 2;
const EV_KDOWN: u64 = 10;
const EV_KUP: u64 = 11;
const EV_FLAGS: u64 = 12;
const EV_SCROLL: u64 = 22;

// ------------------------------------------------------------------ logika murni

/// Persegi panjang dalam koordinat global Quartz (asal kiri-atas layar utama, y ke bawah).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn shrink(&self, m: f64) -> Rect {
        Rect {
            x: self.x + m,
            y: self.y + m,
            w: (self.w - 2.0 * m).max(0.0),
            h: (self.h - 2.0 * m).max(0.0),
        }
    }

    /// Setengah terbuka: `x <= px < x + w`.
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Bingkai Cocoa (asal kiri-bawah layar utama) -> Quartz (kiri-atas layar utama).
fn cocoa_to_quartz(frame: Rect, primary_h: f64) -> Rect {
    Rect {
        y: primary_h - (frame.y + frame.h),
        ..frame
    }
}

/// Titik Quartz -> titik Cocoa (kebalikan `cocoa_to_quartz` untuk satu titik).
fn quartz_to_cocoa_point(x: f64, y: f64, primary_h: f64) -> (f64, f64) {
    (x, primary_h - y)
}

fn near(a: (f64, f64), b: (f64, f64), tol: f64) -> bool {
    (a.0 - b.0).abs() <= tol && (a.1 - b.1).abs() <= tol
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Indeks monitor yang memuat titik Quartz (`x`, `y`).
fn monitor_for(mons: &[MonitorInfo], x: f64, y: f64) -> Option<usize> {
    mons.iter().position(|m| {
        Rect {
            x: f64::from(m.x),
            y: f64::from(m.y),
            w: f64::from(m.w),
            h: f64::from(m.h),
        }
        .contains(x, y)
    })
}

/// `MoveTo` yang menuju titik Quartz (`x`, `y`) pada monitor `idx` (normalisasi K-1).
fn moveto_for(idx: usize, m: &MonitorInfo, x: f64, y: f64) -> Input {
    Input::MoveTo {
        monitor: idx as u16,
        x: normalize(x.round() as i32 - m.x, m.w),
        y: normalize(y.round() as i32 - m.y, m.h),
    }
}

/// Titik Quartz yang diharapkan dari `MoveTo` (inverse `moveto_for`, memakai `denormalize`).
fn moveto_expected(m: &MonitorInfo, nx: u16, ny: u16) -> (f64, f64) {
    (
        f64::from(m.x + denormalize(nx, m.w)),
        f64::from(m.y + denormalize(ny, m.h)),
    )
}

/// HID usage huruf kecil a..z; `None` untuk karakter lain.
fn letter_usage(c: char) -> Option<u16> {
    c.is_ascii_lowercase()
        .then(|| 0x04 + (c as u16 - 'a' as u16))
}

/// Arah scroll sesuai K-1: `dy > 0` (atas) -> `scrollingDeltaY > 0`; `dx > 0` (kiri) ->
/// `scrollingDeltaX > 0`; tanda negatif sebaliknya; sumbu yang tidak dikirim tidak boleh bergerak.
fn scroll_dir_ok(sent_dx: i32, sent_dy: i32, got_dx: f64, got_dy: f64) -> bool {
    fn axis(sent: i32, got: f64) -> bool {
        match sent.signum() {
            0 => got.abs() < 0.5,
            s => got.abs() >= 0.5 && (got > 0.0) == (s > 0),
        }
    }
    axis(sent_dx, got_dx) && axis(sent_dy, got_dy)
}

/// Satu catatan event yang diterima jendela uji (diisi dari NSEvent; bidang yang tidak berlaku
/// untuk jenisnya bernilai nol/kosong karena membacanya akan melempar pengecualian ObjC).
#[derive(Clone, Debug, Default)]
struct Ev {
    kind: u64,
    in_window: bool,
    click: i64,
    chars: String,
    repeat: bool,
    sdx: f64,
    sdy: f64,
    precise: bool,
    inverted: bool,
}

fn count_kind(evs: &[Ev], kind: u64) -> usize {
    evs.iter().filter(|e| e.kind == kind && e.in_window).count()
}

fn typed_text(evs: &[Ev]) -> String {
    evs.iter()
        .filter(|e| e.kind == EV_KDOWN && e.in_window)
        .map(|e| e.chars.as_str())
        .collect()
}

fn scroll_sum(evs: &[Ev]) -> (f64, f64) {
    evs.iter()
        .filter(|e| e.kind == EV_SCROLL && e.in_window)
        .fold((0.0, 0.0), |(x, y), e| (x + e.sdx, y + e.sdy))
}

fn has_key_down(caps: &[Captured], usage: u16) -> bool {
    caps.iter().any(
        |c| matches!(c, Captured::Input { input: Input::Down(Control::Key(k)), .. } if *k == usage),
    )
}

fn has_chord(caps: &[Captured]) -> bool {
    caps.iter()
        .any(|c| matches!(c, Captured::Chord(ChordAction::ReturnLocal)))
}

fn has_force(caps: &[Captured], reason: ForceReason) -> bool {
    caps.iter()
        .any(|c| matches!(c, Captured::ForceLocal(r) if *r == reason))
}

/// Titik semua `Pointer` yang dilihat capture (hanya muncul dalam Observe).
fn pointers(caps: &[Captured]) -> Vec<(i32, i32)> {
    caps.iter()
        .filter_map(|c| match c {
            Captured::Pointer { x, y, .. } => Some((*x, *y)),
            _ => None,
        })
        .collect()
}

/// Jumlah delta `Scroll` (dx, dy) yang dilaporkan capture.
fn scroll_caps(caps: &[Captured]) -> (i64, i64) {
    caps.iter().fold((0, 0), |(x, y), c| match c {
        Captured::Input {
            input: Input::Scroll { dx, dy },
            ..
        } => (x + i64::from(*dx), y + i64::from(*dy)),
        _ => (x, y),
    })
}

// Penilaian aksi `capture` (dipakai aksi nyata DAN tes murni terhadap `capture::simulate`).
// Dalam Observe capture SENGAJA tidak melihat tuts: bukti hidup = `Pointer`.

/// Capture Observe masih hidup: gerak mouse tanpa tag menjadi `Pointer`.
fn judge_alive(caps: &[Captured]) -> Result<(), Fail> {
    check(!pointers(caps).is_empty(), || {
        "Capture reported no Pointer event for untagged mouse movement".into()
    })
}

/// Observe: `Pointer` hanya untuk gerak tanpa tag; yang bertanda TAG tidak menghasilkan apa pun.
fn judge_observe_tag(
    caps: &[Captured],
    tagged: (i32, i32),
    untagged: (i32, i32),
) -> Result<(), Fail> {
    let p = pointers(caps);
    check(p.contains(&untagged), || {
        format!("Observe did not capture untagged movement {untagged:?} (Pointer: {p:?})")
    })?;
    check(!p.contains(&tagged), || {
        format!("Capture unexpectedly reported movement {tagged:?} tagged with keymap::TAG (Pointer: {p:?})")
    })
}

/// Suppress: tuts `usage` dilaporkan (`want`) atau tidak (event bertanda).
fn judge_key_seen(caps: &[Captured], usage: u16, want: bool) -> Result<(), Fail> {
    check(has_key_down(caps, usage) == want, || {
        if want {
            format!("Capture did not report Down {usage:#x} in Suppress mode")
        } else {
            format!("Capture unexpectedly reported Down {usage:#x}")
        }
    })
}

/// Suppress: scroll tanpa tag dilaporkan dengan tanda K-1 (positif = vertikal atas /
/// horizontal kiri). `sx`/`sy` = tanda yang dikirim (0 = sumbu tak dikirim, jumlah harus 0).
fn judge_scroll(caps: &[Captured], sx: i32, sy: i32) -> Result<(), Fail> {
    let (dx, dy) = scroll_caps(caps);
    check(scroll_dir_ok(sx, sy, dx as f64, dy as f64), || {
        format!("Captured scroll ({dx},{dy}) did not match the sent K-1 polarity ({sx},{sy})")
    })
}

/// Delta gerak pertama yang dilihat capture (untuk probe KT-1 (b)).
fn first_motion(caps: &[Captured]) -> Option<(i32, i32)> {
    caps.iter().find_map(|c| match c {
        Captured::Input {
            input: Input::Motion { dx, dy },
            ..
        } => Some((*dx, *dy)),
        _ => None,
    })
}

/// Pemetaan hasil probe KT-1 ke label H1..H6 (ketidakpastian.md): (a) kursor beku oleh disosiasi
/// TIDAK teramati dari event sintetis, jadi H3 hanya dipilih bila event sintetis menggerakkan
/// kursor padahal terputus (c).
fn kt1_label(delta_seen: bool, delta_nonzero: bool, post_moved: bool, warp_ok: bool) -> String {
    let mut l = Vec::new();
    if !delta_seen || !delta_nonzero {
        l.push("H2 (delta missing or zero while disassociated)");
    }
    if post_moved {
        l.push("H5 (posted events move the cursor while disassociated)");
    }
    if !warp_ok {
        l.push("H6 (warp is ignored while disassociated)");
    }
    if l.is_empty() {
        "H1 (baseline: delta is present, posted events leave the cursor still, and warp works)"
            .to_string()
    } else {
        l.join("; ")
    }
}

// ------------------------------------------------------------------ FFI Quartz

type CGEventRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGPoint,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> CGEventRef;
    fn CGEventCreateMouseEvent(
        source: *const c_void,
        kind: u32,
        point: CGPoint,
        button: u32,
    ) -> CGEventRef;
    // `wheel1` bernama; varargs baru mulai di `wheel2` (lihat inject.rs).
    fn CGEventCreateScrollWheelEvent(
        source: *const c_void,
        units: u32,
        count: u32,
        wheel1: i32,
        ...
    ) -> CGEventRef;
    fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGCursorIsVisible() -> u32;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: *const c_void);
}

/// Memposting event tuts mentah (bukan lewat `inject::Sink`): untuk sumber sintetis capture dan
/// probe KT-7. `tagged` = diberi `keymap::TAG` (dianggap buatan Tetituts).
fn post_key(usage: u16, down: bool, flags: u64, tagged: bool) -> Result<(), String> {
    let code = keymap::keycode(usage).ok_or_else(|| format!("Unmapped HID usage {usage:#x}"))?;
    // SAFETY: event dibuat, dikonfigurasi, diposting, lalu dilepas (aturan Create).
    unsafe {
        let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
        if e.is_null() {
            return Err("CGEventCreateKeyboardEvent failed".into());
        }
        if tagged {
            CGEventSetIntegerValueField(e, 42, keymap::TAG);
        }
        CGEventSetFlags(e, flags);
        CGEventPost(0, e);
        CFRelease(e);
    }
    Ok(())
}

/// Event mouse-bergerak mentah ke titik Quartz dengan bidang delta tertentu.
fn post_mouse_moved(x: f64, y: f64, dx: i64, dy: i64, tagged: bool) -> Result<(), String> {
    // SAFETY: lihat `post_key`.
    unsafe {
        let e = CGEventCreateMouseEvent(std::ptr::null(), 5, CGPoint { x, y }, 0);
        if e.is_null() {
            return Err("CGEventCreateMouseEvent failed".into());
        }
        CGEventSetIntegerValueField(e, 4, dx);
        CGEventSetIntegerValueField(e, 5, dy);
        if tagged {
            CGEventSetIntegerValueField(e, 42, keymap::TAG);
        }
        CGEventPost(0, e);
        CFRelease(e);
    }
    Ok(())
}

/// Event scroll mentah tanpa tag. `pixel` = satuan piksel (kontinu, field 88 = 1), selain itu
/// satuan baris (diskrit). `wheel1` = vertikal (positif = atas), `wheel2` = horizontal (positif = kiri).
fn post_scroll(pixel: bool, wheel1: i32, wheel2: i32) -> Result<(), String> {
    // SAFETY: lihat `post_key`.
    unsafe {
        let e =
            CGEventCreateScrollWheelEvent(std::ptr::null(), u32::from(!pixel), 2, wheel1, wheel2);
        if e.is_null() {
            return Err("CGEventCreateScrollWheelEvent failed".into());
        }
        CGEventPost(0, e);
        CFRelease(e);
    }
    Ok(())
}

/// Daftar layar aktif untuk `set_monitors` (layar utama dulu). Tidak memakai `monitors.rs`.
fn build_monitors() -> Result<Vec<MonitorInfo>, String> {
    let mut ids = [0u32; 32];
    let mut n = 0u32;
    // SAFETY: `ids` punya 32 elemen; `n` diisi sistem.
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) };
    if err != 0 {
        return Err(format!("CGGetActiveDisplayList failed (code {err})"));
    }
    let main = display::main_display();
    let mut ids: Vec<u32> = ids[..n as usize].to_vec();
    ids.sort_by_key(|&id| (id != main, id));
    ids.into_iter()
        .map(|id| {
            // SAFETY: panggilan tanpa penunjuk.
            let b = unsafe { CGDisplayBounds(id) };
            Ok(MonitorInfo {
                id: display::uuid_for(id).ok_or_else(|| format!("Display {id} has no UUID"))?,
                x: b.origin.x.round() as i32,
                y: b.origin.y.round() as i32,
                w: b.size.x.round() as u32,
                h: b.size.y.round() as u32,
                scale_milli: 1000,
                primary: id == main,
            })
        })
        .collect()
}

// ------------------------------------------------------------------ jendela uji

/// Hasil aksi: `Check` = aksi gagal (uji berlanjut); `Abort` = pengaman K-9 / batas waktu
/// (uji berhenti, tidak ada input lagi).
enum Fail {
    Check(String),
    Abort(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail::Check(s)
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail::Check(e.to_string())
    }
}

type Res = Result<String, Fail>;

fn check(cond: bool, msg: impl FnOnce() -> String) -> Result<(), Fail> {
    if cond {
        Ok(())
    } else {
        Err(Fail::Check(msg()))
    }
}

struct Ui {
    mtm: MainThreadMarker,
    app: Retained<NSApplication>,
    window: Retained<NSWindow>,
    tv: Retained<NSTextView>,
    evs: Vec<Ev>,
    caps: Vec<Captured>,
    rx: Option<Receiver<Captured>>,
    sink: Option<inject::Sink>,
    control: Option<Box<dyn CaptureControl>>,
    monitors: Vec<MonitorInfo>,
    primary_h: f64,
    start_pos: Option<(f64, f64)>,
    deadline: Instant,
}

impl Ui {
    fn new(mtm: MainThreadMarker) -> Result<Ui, String> {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        let frame = NSRect::new(NSPoint::new(120.0, 160.0), NSSize::new(440.0, 280.0));
        // SAFETY: argumen sah; jendela dipegang `Retained` (tanpa rilis-saat-tutup ganda).
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str("Tetituts Self-Test (Do Not Interact)"));
        let tv = NSTextView::initWithFrame(NSTextView::alloc(mtm), frame);
        window.setContentView(Some(&tv));
        window.makeKeyAndOrderFront(None);
        window.makeFirstResponder(Some(&tv));
        app.activate();
        let primary_h = {
            let screens = objc2_app_kit::NSScreen::screens(mtm);
            if screens.is_empty() {
                return Err("No displays found".into());
            }
            screens.objectAtIndex(0).frame().size.height
        };
        let monitors = build_monitors()?;
        if monitors.is_empty() {
            return Err("No active displays found".into());
        }
        let mut ui = Ui {
            mtm,
            app,
            window,
            tv,
            evs: Vec::new(),
            caps: Vec::new(),
            rx: None,
            sink: None,
            control: None,
            monitors,
            primary_h,
            start_pos: cursor::position().ok(),
            deadline: Instant::now() + TOTAL_BUDGET,
        };
        // Tunggu aktif + key (dibatasi 5 detik).
        let end = Instant::now() + Duration::from_secs(5);
        while !(ui.app.isActive() && ui.window.isKeyWindow()) {
            if Instant::now() >= end {
                return Err(
                    "The test window did not become the active key window within 5 seconds".into(),
                );
            }
            ui.pump(Duration::from_millis(50));
        }
        Ok(ui)
    }

    fn mark(&self) -> (usize, usize) {
        (self.evs.len(), self.caps.len())
    }

    fn record(&mut self, ev: &NSEvent) {
        let kind = ev.r#type().0 as u64;
        let mut r = Ev {
            kind,
            in_window: ev.windowNumber() == self.window.windowNumber(),
            ..Ev::default()
        };
        // Bidang hanya dibaca untuk jenis yang sah (jenis lain melempar pengecualian ObjC).
        match kind {
            1..=4 | 25 | 26 => r.click = ev.clickCount() as i64,
            EV_KDOWN | EV_KUP => {
                r.repeat = ev.isARepeat();
                if kind == EV_KDOWN {
                    r.chars = ev.characters().map(|s| s.to_string()).unwrap_or_default();
                }
            }
            EV_SCROLL => {
                // Fitur `objc2-core-foundation` (CGFloat) tidak aktif di manifest: msg_send langsung.
                // SAFETY: `scrollingDeltaX/Y` mengembalikan CGFloat (f64) dan sah untuk event scroll.
                r.sdx = unsafe { msg_send![ev, scrollingDeltaX] };
                r.sdy = unsafe { msg_send![ev, scrollingDeltaY] };
                r.precise = ev.hasPreciseScrollingDeltas();
                r.inverted = ev.isDirectionInvertedFromDevice();
            }
            _ => {}
        }
        // Hanya event tuts yang diteruskan (lihat dokumentasi modul).
        if matches!(kind, EV_KDOWN | EV_KUP | EV_FLAGS) {
            self.app.sendEvent(ev);
        }
        self.evs.push(r);
    }

    fn drain_caps(&mut self) {
        if let Some(rx) = &self.rx {
            while let Ok(c) = rx.try_recv() {
                self.caps.push(c);
            }
        }
    }

    /// Memompa antrean event aplikasi dan antrean capture sampai `done(evs_sejak, caps_sejak)`
    /// benar atau `max` habis. Mengembalikan apakah `done` terpenuhi.
    fn wait(
        &mut self,
        ev_since: usize,
        cap_since: usize,
        max: Duration,
        done: impl Fn(&[Ev], &[Captured]) -> bool,
    ) -> bool {
        let end = Instant::now() + max;
        loop {
            self.drain_caps();
            let e = &self.evs[ev_since.min(self.evs.len())..];
            let c = &self.caps[cap_since.min(self.caps.len())..];
            if done(e, c) {
                return true;
            }
            let now = Instant::now();
            if now >= end {
                return false;
            }
            let step = (end - now).min(Duration::from_millis(20));
            let date = NSDate::dateWithTimeIntervalSinceNow(step.as_secs_f64());
            // SAFETY: statis konstan Foundation.
            let mode = unsafe { NSDefaultRunLoopMode };
            if let Some(ev) = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&date),
                mode,
                true,
            ) {
                self.record(&ev);
            }
        }
    }

    fn pump(&mut self, d: Duration) {
        self.wait(self.evs.len(), self.caps.len(), d, |_, _| false);
    }

    fn frame_q(&self) -> Rect {
        let f = self.window.frame();
        cocoa_to_quartz(
            Rect {
                x: f.origin.x,
                y: f.origin.y,
                w: f.size.width,
                h: f.size.height,
            },
            self.primary_h,
        )
    }

    fn center(&self) -> (f64, f64) {
        self.frame_q().center()
    }

    /// Pengaman K-9 sebelum tiap aksi (`need_point` = juga titik kursor di dalam jendela).
    fn guard(&mut self, need_point: bool) -> Result<(), Fail> {
        let abort = |m: String| Err(Fail::Abort(format!("K-9 safety check: {m}")));
        if Instant::now() > self.deadline {
            return abort("The test exceeded its total time limit".into());
        }
        self.pump(Duration::from_millis(1));
        if !self.app.isActive() {
            return abort("The test application is inactive".into());
        }
        if !self.window.isKeyWindow() {
            return abort("The test window is not the key window".into());
        }
        let front: Option<i32> = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            // Fitur `libc` objc2-app-kit tidak aktif: panggil `processIdentifier` langsung.
            // SAFETY: mengembalikan pid_t (i32).
            .map(|a| unsafe { msg_send![&*a, processIdentifier] });
        if front != Some(std::process::id() as i32) {
            return abort(format!(
                "The frontmost application has PID {front:?}, which does not match the test process"
            ));
        }
        if need_point {
            let (x, y) = cursor::position().map_err(|e| Fail::Abort(e.to_string()))?;
            if !self.frame_q().shrink(8.0).contains(x, y) {
                return abort(format!(
                    "The cursor at ({x:.0},{y:.0}) is outside the test window"
                ));
            }
            let (cx, cy) = quartz_to_cocoa_point(x, y, self.primary_h);
            let top = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
                NSPoint::new(cx, cy),
                0,
                self.mtm,
            );
            if top != self.window.windowNumber() {
                return abort(format!(
                    "The click position is over window #{top}, which does not match the test window"
                ));
            }
        }
        Ok(())
    }

    fn sink(&mut self) -> Result<&mut inject::Sink, Fail> {
        self.sink
            .as_mut()
            .ok_or_else(|| Fail::Check("The input sink is not ready".into()))
    }

    fn dispatch(&mut self, input: Input) -> Result<(), Fail> {
        self.sink()?.dispatch(input).map_err(Fail::from)
    }

    /// Mengirim `MoveTo` ke titik Quartz dan menunggu kursor tiba (<= 1 px dari harapan).
    fn move_to(&mut self, x: f64, y: f64) -> Result<(f64, f64), Fail> {
        let idx = monitor_for(&self.monitors, x, y)
            .ok_or_else(|| Fail::Check(format!("Point ({x:.0},{y:.0}) is outside all displays")))?;
        let mon = self.monitors[idx].clone();
        let input = moveto_for(idx, &mon, x, y);
        let Input::MoveTo { x: nx, y: ny, .. } = input else {
            unreachable!()
        };
        let want = moveto_expected(&mon, nx, ny);
        self.dispatch(input)?;
        let end = Instant::now() + Duration::from_secs(1);
        let mut got = cursor::position().map_err(Fail::from)?;
        while !near(got, want, 1.0) && Instant::now() < end {
            self.pump(Duration::from_millis(20));
            got = cursor::position().map_err(Fail::from)?;
        }
        if near(got, want, 1.0) {
            Ok(got)
        } else {
            Err(Fail::Check(format!(
                "MoveTo requested ({:.0},{:.0}) and reached ({:.1},{:.1}), more than 1 px away",
                want.0, want.1, got.0, got.1
            )))
        }
    }

    /// Mengembalikan kursor ke tengah jendela lewat warp (pemulihan, bukan bagian uji).
    fn recenter(&mut self) {
        let (cx, cy) = self.center();
        let _ = cursor::warp_cursor(cx, cy);
        self.pump(Duration::from_millis(60));
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        if let Some(c) = &self.control {
            let _ = c.set_mode(CaptureMode::Observe);
        }
        self.control = None; // Drop `Control` menghentikan tap.
        if let Some(s) = &mut self.sink {
            let _ = s.finish_cleanup();
        }
        if let Some((x, y)) = self.start_pos {
            let _ = cursor::warp_cursor(x, y);
        }
        self.window.orderOut(None);
        self.window.close();
    }
}

/// Menjalankan satu aksi: pass/fail ke laporan. Mengembalikan `false` bila uji harus berhenti.
fn act(report: &mut Report, name: &str, f: impl FnOnce() -> Res) -> bool {
    match f() {
        Ok(detail) => {
            eprintln!("selftest {name}: pass ({detail})");
            report.pass(name, detail);
            true
        }
        Err(Fail::Check(m)) => {
            eprintln!("selftest {name}: FAIL ({m})");
            report.fail(name, m);
            true
        }
        Err(Fail::Abort(m)) => {
            eprintln!("Self-test {name}: FAIL, test stopped ({m})");
            report.fail(name, m);
            false
        }
    }
}

/// Menyiapkan jendela (dipakai kedua mode). Gagal -> satu aksi `fail` dan `None`.
fn open_ui(report: &mut Report) -> Option<Ui> {
    let Some(mtm) = MainThreadMarker::new() else {
        report.fail("window", "The self-test must run on the main thread");
        return None;
    };
    match Ui::new(mtm) {
        Ok(ui) => {
            let f = ui.frame_q();
            report.pass(
                "window",
                format!(
                    "Active key window at Quartz ({:.0},{:.0}), size {:.0}x{:.0}, across {} displays",
                    f.x,
                    f.y,
                    f.w,
                    f.h,
                    ui.monitors.len()
                ),
            );
            Some(ui)
        }
        Err(e) => {
            report.fail("window", e);
            None
        }
    }
}

// ------------------------------------------------------------------ mode input

/// Mode `input`: klik, ketik, gulir lewat `inject::Sink`, dengan pengaman K-9.
pub fn run_input(report: &mut Report) {
    if !inject::can_post() {
        report.missing_permission(
            "input",
            "Permission to post input events (Accessibility/Post Event) has not been granted",
        );
        return;
    }
    let Some(mut ui) = open_ui(report) else {
        return;
    };
    match inject::Sink::arm() {
        Ok(mut s) => {
            s.set_monitors(&ui.monitors);
            ui.sink = Some(s);
        }
        Err(e) => {
            report.fail("arm", format!("Sink::arm failed: {e}"));
            return;
        }
    }
    let _ = input_actions(report, &mut ui);
}

/// Urutan aksi `input`; mengembalikan `false` bila berhenti di tengah (pengaman).
fn input_actions(report: &mut Report, ui: &mut Ui) -> bool {
    // 1. MoveTo ke tengah jendela, terbaca kembali <= 1 px.
    if !act(report, "move-to", || {
        ui.guard(false)?;
        let (cx, cy) = ui.center();
        let got = ui.move_to(cx, cy)?;
        Ok(format!(
            "MoveTo requested the window center ({cx:.0},{cy:.0}) and reached ({:.1},{:.1}) within 1 px",
            got.0, got.1
        ))
    }) {
        return false;
    }
    // 2. Klik kiri.
    if !act(report, "click", || {
        ui.guard(true)?;
        let m = ui.mark();
        ui.dispatch(Input::Down(Control::Button(1)))?;
        ui.dispatch(Input::Up(Control::Button(1)))?;
        let ok = ui.wait(m.0, m.1, Duration::from_secs(2), |e, _| {
            count_kind(e, EV_LDOWN) >= 1 && count_kind(e, EV_LUP) >= 1
        });
        let e = &ui.evs[m.0..];
        check(ok, || {
            format!(
                "The window did not receive a click (down={}, up={})",
                count_kind(e, EV_LDOWN),
                count_kind(e, EV_LUP)
            )
        })?;
        let first = e
            .iter()
            .find(|x| x.kind == EV_LDOWN && x.in_window)
            .unwrap();
        check(first.click == 1, || {
            format!("First clickCount was {} (expected 1)", first.click)
        })?;
        Ok("The window received leftMouseDown and leftMouseUp with clickCount=1".into())
    }) {
        return false;
    }
    // 3. Klik ganda: clickCount 2 diterima. Jeda dulu agar tidak terhitung sambungan klik tadi.
    if !act(report, "double-click", || {
        ui.pump(Duration::from_millis(800));
        ui.guard(true)?;
        let m = ui.mark();
        for _ in 0..2 {
            ui.dispatch(Input::Down(Control::Button(1)))?;
            ui.dispatch(Input::Up(Control::Button(1)))?;
        }
        let ok = ui.wait(m.0, m.1, Duration::from_secs(2), |e, _| {
            e.iter()
                .any(|x| x.kind == EV_LDOWN && x.in_window && x.click == 2)
        });
        let seen: Vec<i64> = ui.evs[m.0..]
            .iter()
            .filter(|x| x.kind == EV_LDOWN && x.in_window)
            .map(|x| x.click)
            .collect();
        check(ok, || {
            format!("Mouse-down clickCount values were {seen:?}, with no double-click value")
        })?;
        Ok(format!("Received mouse-down clickCount values: {seen:?}"))
    }) {
        return false;
    }
    // 4. Ketik "hello" ke NSTextView.
    if !act(report, "type", || {
        ui.guard(true)?;
        ui.tv.setString(&NSString::from_str(""));
        ui.window.makeFirstResponder(Some(&ui.tv));
        let m = ui.mark();
        for c in "hello".chars() {
            let u = letter_usage(c).unwrap();
            ui.dispatch(Input::Down(Control::Key(u)))?;
            ui.dispatch(Input::Up(Control::Key(u)))?;
            ui.pump(Duration::from_millis(15));
        }
        ui.wait(m.0, m.1, Duration::from_secs(2), |e, _| {
            typed_text(e).len() >= 5
        });
        let text = ui.tv.string().to_string();
        check(text == "hello", || {
            format!(
                "NSTextView contained {text:?} (expected \"hello\"). keyDown events: {:?}",
                typed_text(&ui.evs[m.0..])
            )
        })?;
        Ok("NSTextView received \"hello\"".into())
    }) {
        return false;
    }
    // 5. Tahan-ulang (repeat sink) dan KT-7 (OS tidak mengulang event posting).
    if !act(report, "kt7-os-no-repeat", || {
        ui.guard(true)?;
        let timing = crate::repeat::system_timing().unwrap_or_default();
        let hold = timing.delay + timing.interval * 6 + Duration::from_millis(400);
        let m = ui.mark();
        post_key(0x1b, true, 0, true)?; // 'x' tertanda, tanpa ulangan dari kita
        ui.pump(hold);
        post_key(0x1b, false, 0, true)?;
        ui.pump(Duration::from_millis(150));
        let downs = count_kind(&ui.evs[m.0..], EV_KDOWN);
        let reps = ui.evs[m.0..]
            .iter()
            .filter(|e| e.kind == EV_KDOWN && e.repeat)
            .count();
        check(downs == 1 && reps == 0, || {
            format!("macOS repeated the posted event (R2). keyDown={downs}, isARepeat={reps}")
        })?;
        Ok(format!(
            "KT-7 R1 confirmed. A {} ms hold resulted in one keyDown with no repeat",
            hold.as_millis()
        ))
    }) {
        return false;
    }
    if !act(report, "key-repeat", || {
        ui.guard(true)?;
        let timing = crate::repeat::system_timing().unwrap_or_default();
        let hold = timing.delay + timing.interval * 6 + Duration::from_millis(400);
        let m = ui.mark();
        ui.dispatch(Input::Down(Control::Key(0x1b)))?;
        ui.pump(hold);
        let during = count_kind(&ui.evs[m.0..], EV_KDOWN);
        ui.dispatch(Input::Up(Control::Key(0x1b)))?;
        ui.pump(timing.delay + Duration::from_millis(300));
        let total = count_kind(&ui.evs[m.0..], EV_KDOWN);
        let reps = ui.evs[m.0..]
            .iter()
            .filter(|e| e.kind == EV_KDOWN && e.repeat)
            .count();
        check(during >= 2, || {
            format!(
                "A {} ms hold resulted in only {during} keyDown events (the sink did not repeat the key)",
                hold.as_millis()
            )
        })?;
        check(total == during, || {
            format!(
                "Repeats continued after Up, increasing from {during} to {total} keyDown events"
            )
        })?;
        Ok(format!(
            "A {} ms hold resulted in {during} keyDown events ({reps} marked isARepeat). Repeats stopped on Up",
            hold.as_millis()
        ))
    }) {
        return false;
    }
    // 6. Scroll: arah K-1 dan ukuran piksel yang diterima (validasi faktor scroll).
    if !act(report, "scroll", || {
        let mut out = Vec::new();
        for (dx, dy, label) in [(0, 120, "up"), (120, 0, "left"), (0, -120, "down")] {
            ui.guard(true)?;
            let m = ui.mark();
            ui.dispatch(Input::Scroll { dx, dy })?;
            ui.wait(m.0, m.1, Duration::from_secs(2), |e, _| {
                count_kind(e, EV_SCROLL) >= 1
            });
            let e = &ui.evs[m.0..];
            check(count_kind(e, EV_SCROLL) >= 1, || {
                format!("The window did not receive the {label} scroll")
            })?;
            ui.pump(Duration::from_millis(200)); // tampung ekor/momentum
            let e = &ui.evs[m.0..];
            let (sx, sy) = scroll_sum(e);
            let (precise, inverted) = e
                .iter()
                .find(|x| x.kind == EV_SCROLL)
                .map(|x| (x.precise, x.inverted))
                .unwrap_or_default();
            check(scroll_dir_ok(dx, dy, sx, sy), || {
                format!("Incorrect scroll direction for {label}. Sent ({dx},{dy}), received scrollingDelta ({sx:.1},{sy:.1})")
            })?;
            out.push(format!(
                "{label}: scrollingDelta=({sx:.1},{sy:.1}) px per notch, precise={precise}, invertedFromDevice={inverted}"
            ));
        }
        Ok(out.join("; "))
    }) {
        return false;
    }
    // 7. Sudut layar: hanya MoveTo, tanpa klik; kembali ke jendela sesudahnya.
    let corners = |ui: &Ui| {
        let (cx, cy) = ui.center();
        let m = &ui.monitors[monitor_for(&ui.monitors, cx, cy).unwrap_or(0)];
        (
            (f64::from(m.x), f64::from(m.y)),
            (
                f64::from(m.x) + f64::from(m.w) - 1.0,
                f64::from(m.y) + f64::from(m.h) - 1.0,
            ),
        )
    };
    let (tl, br) = corners(ui);
    let go = act(report, "corner-readback", || {
        let mut out = Vec::new();
        for (name, (x, y)) in [("top left", tl), ("bottom right", br)] {
            ui.guard(false)?; // tanpa klik: titik berada di luar jendela
            let m = ui.mark();
            let r = ui.move_to(x, y);
            // Segera kembali agar hot corner tidak sempat aktif.
            ui.recenter();
            let got = r?;
            check(count_kind(&ui.evs[m.0..], EV_LDOWN) == 0, || {
                "A click occurred at the corner".into()
            })?;
            out.push(format!(
                "{name} ({x:.0},{y:.0}) read back as ({:.1},{:.1})",
                got.0, got.1
            ));
        }
        Ok(format!(
            "MoveTo completed without clicks: {}",
            out.join("; ")
        ))
    });
    go
}

// ------------------------------------------------------------------ mode capture

/// Mode `capture`: tap capture dengan sumber sintetis, mode Observe/Suppress, chord, watchdog,
/// plus probe KT-1.
pub fn run_capture(report: &mut Report) {
    if !capture::can_listen() {
        report.missing_permission(
            "capture-tap",
            "Input Monitoring permission has not been granted",
        );
        return;
    }
    if !inject::can_post() {
        report.missing_permission(
            "capture-synthetic",
            "Post Event permission is required to generate synthetic input events",
        );
        return;
    }
    let Some(mut ui) = open_ui(report) else {
        return;
    };
    let (tx, rx) = sync_channel(4096);
    ui.rx = Some(rx);
    let started = capture::Source::new().and_then(|mut s| s.start(tx));
    match started {
        Ok(c) => {
            let _ = c.set_watchdog(Some(SAFETY_WATCHDOG));
            ui.control = Some(c);
            report.pass(
                "capture-start",
                "The capture event tap is active in Observe mode",
            );
        }
        Err(e) => {
            report.fail("capture-start", format!("Source::start failed: {e}"));
            return;
        }
    }
    let _ = capture_actions(report, &mut ui);
}

fn ctl(ui: &Ui) -> Result<&dyn CaptureControl, Fail> {
    ui.control
        .as_deref()
        .ok_or_else(|| Fail::Check("Input capture is not running".into()))
}

/// Masuk `Suppress` dengan jaring pengaman watchdog yang di-arm ulang.
fn enter_suppress(ui: &Ui) -> Result<(), Fail> {
    let c = ctl(ui)?;
    c.set_watchdog(Some(SAFETY_WATCHDOG))?;
    c.set_mode(CaptureMode::Suppress)?;
    Ok(())
}

/// Input lokal harus hidup: tuts sintetis tanpa tag ('b') sampai ke jendela dan, bila `cap`,
/// capture (Observe) masih hidup, dibuktikan `Pointer` dari gerak mouse tanpa tag. Observe
/// sengaja tidak melihat tuts, jadi tuts tidak dinilai di capture. Gerak kecil (+2 px)
/// dari posisi kursor sekarang, lalu kursor dikembalikan ke tengah jendela.
fn local_input_ok(ui: &mut Ui, cap: bool) -> Result<(), Fail> {
    ui.guard(true)?;
    let m = ui.mark();
    post_key(0x05, true, 0, false)?;
    post_key(0x05, false, 0, false)?;
    if cap {
        let (px, py) = cursor::position()?;
        post_mouse_moved(px + 2.0, py, 2, 0, false)?;
    }
    let ok = ui.wait(m.0, m.1, Duration::from_secs(2), |e, c| {
        count_kind(e, EV_KDOWN) >= 1 && (!cap || judge_alive(c).is_ok())
    });
    let keys = count_kind(&ui.evs[m.0..], EV_KDOWN);
    let alive = judge_alive(&ui.caps[m.1..]);
    if cap {
        ui.recenter();
    }
    check(ok, || {
        format!(
            "Local input did not recover. The window received {keys} keyDown events. Capture active={}",
            alive.is_ok()
        )
    })
}

fn capture_actions(report: &mut Report, ui: &mut Ui) -> bool {
    ui.recenter();
    // Observe: gerak bertanda diabaikan; gerak tanpa tag terlihat sebagai Pointer. (Tuts tidak
    // dipakai: Observe sengaja tidak melihat tuts, D-20.)
    if !act(report, "observe-tag-ignored", || {
        ui.guard(true)?;
        let (cx, cy) = ui.center();
        let tagged = ((cx + 3.0).round() as i32, cy.round() as i32);
        let untagged = ((cx + 6.0).round() as i32, cy.round() as i32);
        let m = ui.mark();
        post_mouse_moved(f64::from(tagged.0), f64::from(tagged.1), 3, 0, true)?;
        post_mouse_moved(f64::from(untagged.0), f64::from(untagged.1), 3, 0, false)?;
        let ok = ui.wait(m.0, m.1, Duration::from_secs(2), |_, c| {
            pointers(c).contains(&untagged)
        });
        ui.pump(Duration::from_millis(150));
        let r = judge_observe_tag(&ui.caps[m.1..], tagged, untagged);
        ui.recenter();
        check(ok, || "Observe did not capture untagged movement".into())?;
        r?;
        Ok(
            "Observe reported untagged movement as Pointer and ignored events marked with TAG"
                .into(),
        )
    }) {
        return false;
    }
    if !act(report, "observe-pointer", || {
        ui.guard(true)?;
        let (cx, cy) = ui.center();
        let m = ui.mark();
        post_mouse_moved(cx + 3.0, cy, 3, 0, false)?;
        let ok = ui.wait(m.0, m.1, Duration::from_secs(2), |_, c| {
            c.iter().any(|x| matches!(x, Captured::Pointer { .. }))
        });
        check(ok, || {
            "Untagged mouse movement did not produce a Pointer event".into()
        })?;
        let (px, py) = ui.caps[m.1..]
            .iter()
            .find_map(|x| match x {
                Captured::Pointer { x, y, .. } => Some((*x, *y)),
                _ => None,
            })
            .unwrap();
        ui.recenter();
        Ok(format!(
            "Observed Pointer ({px},{py}) with first delta {:?}",
            first_motion(&ui.caps[m.1..])
        ))
    }) {
        return false;
    }
    // Suppress menelan event sintetis tanpa tag; yang bertanda tetap lewat.
    if !act(report, "suppress-swallows-untagged", || {
        ui.guard(true)?;
        enter_suppress(ui)?;
        let m = ui.mark();
        post_key(0x06, true, 0, false)?; // 'c' tanpa tag
        post_key(0x06, false, 0, false)?;
        let seen = ui.wait(m.0, m.1, Duration::from_secs(2), |_, c| {
            judge_key_seen(c, 0x06, true).is_ok()
        });
        ui.pump(Duration::from_millis(250));
        let reached = count_kind(&ui.evs[m.0..], EV_KDOWN);
        // Keluar dari Suppress apa pun hasilnya.
        let back = ctl(ui)?.set_mode(CaptureMode::Observe);
        back?;
        check(reached == 0, || {
            format!("Suppress let {reached} keyDown events reach the window")
        })?;
        check(seen, || {
            "Suppress blocked the key, but capture did not report Down".into()
        })?;
        Ok("The window received no keyDown events and capture reported Down for 'c'".into())
    }) {
        return false;
    }
    // Suppress: scroll sintetis tanpa tag (baris/diskrit lalu piksel/kontinu) dilaporkan
    // dengan tanda K-1 dan tidak sampai ke jendela.
    if !act(report, "suppress-scroll", || {
        ui.guard(true)?;
        enter_suppress(ui)?;
        let mut out = Vec::new();
        let mut res: Result<(), Fail> = Ok(());
        // (label, piksel?, wheel1 vertikal, wheel2 horizontal)
        for (label, pixel, w1, w2) in [("line", false, 2, -1), ("pixel", true, 20, -10)] {
            let m = ui.mark();
            if let Err(e) = post_scroll(pixel, w1, w2) {
                res = Err(e.into());
                break;
            }
            ui.wait(m.0, m.1, Duration::from_secs(2), |_, c| {
                judge_scroll(c, w2.signum(), w1.signum()).is_ok()
            });
            ui.pump(Duration::from_millis(150));
            let reached = count_kind(&ui.evs[m.0..], EV_SCROLL);
            let r = judge_scroll(&ui.caps[m.1..], w2.signum(), w1.signum()).and_then(|()| {
                check(reached == 0, || {
                    format!("Suppress let {reached} {label} scroll events reach the window")
                })
            });
            out.push(format!(
                "{label}: capture {:?}",
                scroll_caps(&ui.caps[m.1..])
            ));
            if r.is_err() {
                res = r;
                break;
            }
        }
        // Keluar dari Suppress apa pun hasilnya.
        let back = ctl(ui)?.set_mode(CaptureMode::Observe);
        back?;
        res?;
        Ok(format!(
            "{}. The window received no scroll events",
            out.join("; ")
        ))
    }) {
        return false;
    }
    if !act(report, "suppress-passes-tagged", || {
        ui.guard(true)?;
        enter_suppress(ui)?;
        let m = ui.mark();
        post_key(0x19, true, 0, true)?; // 'v' bertanda
        post_key(0x19, false, 0, true)?;
        let ok = ui.wait(m.0, m.1, Duration::from_secs(2), |e, _| {
            count_kind(e, EV_KDOWN) >= 1
        });
        ui.pump(Duration::from_millis(150));
        let back = ctl(ui)?.set_mode(CaptureMode::Observe);
        back?;
        check(ok, || "Suppress blocked an event marked with TAG".into())?;
        judge_key_seen(&ui.caps[m.1..], 0x19, false)?;
        Ok("The tagged event reached the window without a capture report".into())
    }) {
        return false;
    }
    // Perpindahan mode bolak-balik dan pemulihan input lokal.
    if !act(report, "mode-roundtrip", || {
        enter_suppress(ui)?;
        ctl(ui)?.set_mode(CaptureMode::Observe)?;
        enter_suppress(ui)?;
        ctl(ui)?.set_mode(CaptureMode::Observe)?;
        local_input_ok(ui, true)?;
        Ok(
            "After Observe-Suppress-Observe-Suppress-Observe, local input recovered for the window and capture"
                .into(),
        )
    }) {
        return false;
    }
    // Chord darurat dalam Suppress.
    if !act(report, "chord", || {
        ui.guard(true)?;
        let chord = Chord::default();
        ctl(ui)?.set_chord(&chord)?;
        enter_suppress(ui)?;
        let m = ui.mark();
        let mods = keymap::FLAG_CTRL | keymap::FLAG_ALT | keymap::FLAG_SHIFT;
        post_key(0x29, true, mods, false)?; // Ctrl+Option+Shift+Escape tanpa tag (Up menyusul)
        let ok = ui.wait(m.0, m.1, Duration::from_secs(3), |_, c| has_chord(c));
        let fallback = ctl(ui)?.set_mode(CaptureMode::Observe); // jangan tertinggal di Suppress
        if !ok {
            let _ = post_key(0x29, false, mods, false); // jangan tinggalkan Escape tertahan
        }
        fallback?;
        check(ok, || {
            "Suppress did not detect the Ctrl+Option+Shift+Escape shortcut".into()
        })?;
        // Up tuts chord segera (selagi tap ekor <= CHORD_TAIL 3 s aktif): ditelan,
        // tidak sampai ke jendela lokal. Tuts lain lewat tap ekor dikunci tes `Decoder`.
        let m2 = ui.mark();
        post_key(0x29, false, mods, false)?;
        ui.pump(Duration::from_millis(300));
        let ups = count_kind(&ui.evs[m2.0..], EV_KUP);
        check(ups == 0, || {
            format!("{ups} shortcut keyUp events reached the local window. K-3 requires them to be suppressed")
        })?;
        local_input_ok(ui, true)?;
        Ok("Chord(ReturnLocal) arrived, the shortcut Up event was suppressed, and local input recovered".into())
    }) {
        return false;
    }
    // Watchdog menurunkan ke Observe + ForceLocal(Watchdog).
    if !act(report, "watchdog", || {
        ui.guard(true)?;
        let c = ctl(ui)?;
        c.set_watchdog(Some(Duration::from_millis(1500)))?;
        let m = ui.mark();
        let r = ctl(ui)?.set_mode(CaptureMode::Suppress);
        if let Err(e) = r {
            let _ = ctl(ui)?.set_watchdog(Some(SAFETY_WATCHDOG));
            return Err(e.into());
        }
        let ok = ui.wait(m.0, m.1, Duration::from_secs(8), |_, c| {
            has_force(c, ForceReason::Watchdog)
        });
        let _ = ctl(ui)?.set_mode(CaptureMode::Observe);
        let _ = ctl(ui)?.set_watchdog(Some(SAFETY_WATCHDOG));
        check(ok, || {
            "The 1.5-second watchdog did not emit ForceLocal(Watchdog) within 8 seconds".into()
        })?;
        local_input_ok(ui, true)?;
        Ok("ForceLocal(Watchdog) arrived and local input recovered in Observe mode".into())
    }) {
        return false;
    }
    if !probe_kt1(report, ui) {
        return false;
    }
    // Jalur keluar: release(None, at) = Observe + warp; lalu stop; input lokal tetap pulih.
    if !act(report, "release-warp", || {
        ui.guard(true)?;
        enter_suppress(ui)?;
        let (cx, cy) = ui.center();
        let at = ((cx + 20.0).round() as i32, (cy + 20.0).round() as i32);
        ctl(ui)?.release(None, Some(at))?;
        let end = Instant::now() + Duration::from_secs(1);
        let want = (f64::from(at.0), f64::from(at.1));
        let mut got = cursor::position()?;
        while !near(got, want, 1.0) && Instant::now() < end {
            ui.pump(Duration::from_millis(20));
            got = cursor::position()?;
        }
        ui.recenter();
        check(near(got, want, 1.0), || {
            format!(
                "release(None, {at:?}) left the cursor at ({:.1},{:.1})",
                got.0, got.1
            )
        })?;
        local_input_ok(ui, true)?;
        Ok(format!(
            "release(None, {at:?}) restored Observe, moved the cursor within 1 px, and restored local input"
        ))
    }) {
        return false;
    }
    act(report, "recovery", || {
        ui.guard(true)?;
        let held = ctl(ui)?.any_held()?;
        let c = ui.control.take().unwrap();
        c.stop();
        ui.rx = None;
        // any_held hanya dicatat: tuts uji bisa sedang turun saat dibaca.
        local_input_ok(ui, false)?;
        Ok(format!(
            "stop() removed the event tap and restored local input. any_held before stop={held}"
        ))
    })
}

/// Probe KT-1: dicatat sebagai pengamatan (pass dengan hasil apa pun); `probe-kt1-restore`
/// adalah pemeriksaan sungguhan bahwa `Drop` memulihkan asosiasi dan visibilitas.
fn probe_kt1(report: &mut Report, ui: &mut Ui) -> bool {
    const SHIFT: f64 = 40.0;
    let mut notes: Vec<(&str, Res)> = Vec::new();
    let start = {
        ui.recenter();
        match cursor::position() {
            Ok(p) => p,
            Err(e) => return act(report, "probe-kt1", || Err(Fail::from(e))),
        }
    };
    let moved = |ui: &mut Ui, dx: f64| -> Result<bool, Fail> {
        // Posting event gerak ke start+dx lalu baca kursor (<= 500 ms).
        let p0 = cursor::position()?;
        post_mouse_moved(start.0 + dx, start.1, dx as i64, 0, false)?;
        let end = Instant::now() + Duration::from_millis(500);
        let mut p = cursor::position()?;
        while dist(p, p0) < 1.0 && Instant::now() < end {
            ui.pump(Duration::from_millis(20));
            p = cursor::position()?;
        }
        Ok(dist(p, p0) >= 1.0)
    };
    if let Err(e) = ui.guard(true) {
        return act(report, "probe-kt1", || Err(e));
    }
    // Kendali: tanpa disosiasi, event posting menggerakkan kursor.
    let control = moved(ui, SHIFT);
    ui.recenter();
    let control = match control {
        Ok(v) => v,
        Err(Fail::Abort(m)) => return act(report, "probe-kt1", || Err(Fail::Abort(m))),
        Err(Fail::Check(m)) => {
            return act(report, "probe-kt1", || Err(Fail::Check(m)));
        }
    };
    let freeze = cursor::CursorGuard::freeze();
    let mut guard = match freeze {
        Ok(g) => g,
        Err(e) => {
            let m = format!("Cursor freeze failed: {e}");
            return act(report, "probe-kt1-a-freeze", || Err(Fail::Check(m)));
        }
    };
    ui.pump(Duration::from_millis(100));
    let pos_after_freeze = cursor::position().unwrap_or(start);
    notes.push((
        "probe-kt1-a-freeze",
        Ok(format!(
            "KT-1 (a): CGAssociate(false) succeeded. The cursor moved {:.1} px after freezing. Run manual tests L-05/L-06 to check freezing with a physical mouse. Before freezing, posted events moved the cursor={control}",
            dist(pos_after_freeze, start)
        )),
    ));
    // (b)+(c): event sintetis ber-delta saat terputus.
    let m = ui.mark();
    let post_moved = moved(ui, SHIFT);
    ui.wait(m.0, m.1, Duration::from_millis(400), |_, c| {
        first_motion(c).is_some()
    });
    let delta = first_motion(&ui.caps[m.1..]);
    let post_moved_b = matches!(post_moved, Ok(true));
    notes.push((
        "probe-kt1-b-delta",
        Ok(format!(
            "KT-1 (b): While disassociated, the tap reported delta {delta:?} for a synthetic event with delta (7?) = ({SHIFT},0). Measuring the physical mouse delta requires a device"
        )),
    ));
    notes.push((
        "probe-kt1-c-post",
        post_moved
            .map(|v| format!("KT-1 (c): Posted events moved the cursor while disassociated={v}"))
            .map_err(|e| match e {
                Fail::Check(s) | Fail::Abort(s) => Fail::Check(s),
            }),
    ));
    // (d): warp saat terputus.
    let target = (start.0 - 30.0, start.1 + 20.0);
    let warp = guard.warp(target.0, target.1);
    ui.pump(Duration::from_millis(100));
    let after = cursor::position().unwrap_or(start);
    let warp_ok = warp.is_ok() && near(after, target, 1.0);
    notes.push((
        "probe-kt1-d-warp",
        Ok(format!(
            "KT-1 (d): warp({:.0},{:.0}) while disassociated returned {:?}. The cursor is at ({:.1},{:.1}). Reached target={warp_ok}",
            target.0,
            target.1,
            warp.as_ref().map(|_| "Ok").map_err(|e| e.to_string()),
            after.0,
            after.1
        )),
    ));
    // (e): sembunyikan kursor (dari proses depan; batas latar tercatat di cursor.rs).
    let hide = guard.hide();
    // Pembacaan langsung bisa mencerminkan keadaan sebelum WindowServer memproses hide.
    ui.pump(Duration::from_millis(50));
    let visible_hidden = unsafe { CGCursorIsVisible() } != 0;
    notes.push((
        "probe-kt1-e-hide",
        Ok(format!(
            "KT-1 (e): hide() returned {:?}. CGCursorIsVisible 50 ms after hide={visible_hidden}. This covers the foreground process. KT-1 H4 covers background hiding",
            hide.as_ref().map(|_| "Ok").map_err(|e| e.to_string())
        )),
    ));
    let label = kt1_label(
        delta.is_some(),
        delta.is_some_and(|d| d != (0, 0)),
        post_moved_b,
        warp_ok,
    );
    // Pemulihan lewat Drop penjaga.
    drop(guard);
    ui.pump(Duration::from_millis(100));
    let visible_after = unsafe { CGCursorIsVisible() } != 0;
    let restore = moved(ui, SHIFT);
    ui.recenter();
    let mut go = true;
    for (name, r) in notes {
        go &= act(report, name, || r);
    }
    go &= act(report, "probe-kt1-summary", || {
        Ok(format!("KT-1 result: {label}"))
    });
    go &= act(report, "probe-kt1-restore", || {
        let moves = restore?;
        check(moves, || {
            "Posted events still could not move the cursor after dropping CursorGuard. Association was not restored".into()
        })?;
        check(visible_after, || {
            "The cursor was still hidden after dropping CursorGuard".into()
        })?;
        Ok(format!(
            "Dropping CursorGuard restored cursor association and visibility (visible={visible_after}). One show call reversed the hide"
        ))
    });
    go
}

#[cfg(test)]
mod input_tests {
    use super::*;

    fn mon(x: i32, y: i32, w: u32, h: u32) -> MonitorInfo {
        MonitorInfo {
            id: "M".into(),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary: x == 0,
        }
    }

    #[test]
    fn input_cocoa_quartz_conversion() {
        // Layar utama 1000 tinggi; jendela Cocoa kiri-bawah (100,200) 300x400 -> atas di y=400.
        let q = cocoa_to_quartz(
            Rect {
                x: 100.0,
                y: 200.0,
                w: 300.0,
                h: 400.0,
            },
            1000.0,
        );
        assert_eq!(
            q,
            Rect {
                x: 100.0,
                y: 400.0,
                w: 300.0,
                h: 400.0
            }
        );
        assert_eq!(q.center(), (250.0, 600.0));
        assert_eq!(quartz_to_cocoa_point(250.0, 600.0, 1000.0), (250.0, 400.0));
    }

    #[test]
    fn input_rect_contains_is_half_open_and_shrinks() {
        let r = Rect {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 20.0,
        };
        assert!(r.contains(10.0, 10.0) && r.contains(29.9, 29.9));
        assert!(!r.contains(30.0, 20.0) && !r.contains(9.9, 20.0));
        let s = r.shrink(8.0);
        assert!(s.contains(20.0, 20.0) && !s.contains(12.0, 20.0));
        assert_eq!(r.shrink(100.0).w, 0.0);
    }

    #[test]
    fn input_moveto_roundtrips_within_one_pixel() {
        let m = mon(-1920, 0, 1920, 1080);
        for (x, y) in [(-1920.0, 0.0), (-1.0, 1079.0), (-960.4, 540.6), (-5.0, 3.0)] {
            let Input::MoveTo { x: nx, y: ny, .. } = moveto_for(0, &m, x, y) else {
                panic!()
            };
            let got = moveto_expected(&m, nx, ny);
            assert!(near(got, (x.round(), y.round()), 1.0), "{x},{y} -> {got:?}");
        }
    }

    #[test]
    fn input_monitor_for_picks_containing_monitor() {
        let ms = [mon(0, 0, 1440, 900), mon(1440, -200, 1920, 1080)];
        assert_eq!(monitor_for(&ms, 10.0, 10.0), Some(0));
        assert_eq!(monitor_for(&ms, 1440.0, -100.0), Some(1));
        assert_eq!(monitor_for(&ms, 5000.0, 0.0), None);
        assert_eq!(monitor_for(&ms, 10.0, -50.0), None);
    }

    #[test]
    fn input_scroll_direction_follows_k1() {
        assert!(scroll_dir_ok(0, 120, 0.0, 10.0));
        assert!(!scroll_dir_ok(0, 120, 0.0, -10.0));
        assert!(scroll_dir_ok(0, -120, 0.0, -10.0));
        assert!(scroll_dir_ok(120, 0, 10.0, 0.0));
        assert!(!scroll_dir_ok(120, 0, -10.0, 0.0));
        // Sumbu yang tidak dikirim tidak boleh bergerak; delta nol pada sumbu terkirim gagal.
        assert!(!scroll_dir_ok(0, 120, 5.0, 10.0));
        assert!(!scroll_dir_ok(0, 120, 0.0, 0.0));
    }

    #[test]
    fn input_event_log_helpers() {
        let k = |c: &str, rep: bool, win: bool| Ev {
            kind: EV_KDOWN,
            chars: c.into(),
            repeat: rep,
            in_window: win,
            ..Ev::default()
        };
        let evs = vec![
            k("h", false, true),
            k("x", false, false), // bukan jendela uji
            k("i", true, true),
            Ev {
                kind: EV_SCROLL,
                in_window: true,
                sdx: 1.0,
                sdy: 2.0,
                ..Ev::default()
            },
            Ev {
                kind: EV_SCROLL,
                in_window: true,
                sdx: 0.5,
                sdy: 3.0,
                ..Ev::default()
            },
        ];
        assert_eq!(typed_text(&evs), "hi");
        assert_eq!(count_kind(&evs, EV_KDOWN), 2);
        assert_eq!(scroll_sum(&evs), (1.5, 5.0));
        assert_eq!(letter_usage('a'), Some(0x04));
        assert_eq!(letter_usage('z'), Some(0x1d));
        assert_eq!(letter_usage('A'), None);
        assert_eq!(letter_usage('1'), None);
    }

    #[test]
    fn input_captured_helpers_match_variants() {
        let now = Instant::now();
        let caps = vec![
            Captured::Input {
                input: Input::Down(Control::Key(0x1b)),
                at: now,
            },
            Captured::Input {
                input: Input::Motion { dx: 7, dy: -2 },
                at: now,
            },
            Captured::ForceLocal(ForceReason::Watchdog),
            Captured::Chord(ChordAction::ReturnLocal),
        ];
        assert!(has_key_down(&caps, 0x1b) && !has_key_down(&caps, 0x1d));
        assert_eq!(first_motion(&caps), Some((7, -2)));
        assert!(
            has_force(&caps, ForceReason::Watchdog) && !has_force(&caps, ForceReason::TapTimeout)
        );
        assert!(has_chord(&caps) && !has_chord(&caps[..3]));
    }

    // ---- penilaian aksi `capture` terhadap `capture::simulate`: event tiruan memakai
    // bidang yang sama dengan yang diset `post_key`/`post_mouse_moved`/`post_scroll`.

    use crate::capture::{simulate, FakeEvent};

    fn key_ev(usage: u16, down: bool, tagged: bool) -> FakeEvent {
        let mut fields = vec![(9, i64::from(keymap::keycode(usage).unwrap()))];
        if tagged {
            fields.push((42, keymap::TAG));
        }
        FakeEvent {
            kind: if down { 10 } else { 11 },
            fields,
            flags: 0,
            x: 0.0,
            y: 0.0,
        }
    }

    fn move_ev(x: f64, y: f64, tagged: bool) -> FakeEvent {
        FakeEvent {
            kind: 5,
            fields: if tagged {
                vec![(4, 3), (42, keymap::TAG)]
            } else {
                vec![(4, 3)]
            },
            flags: 0,
            x,
            y,
        }
    }

    fn scroll_ev(fields: Vec<(u32, i64)>) -> FakeEvent {
        FakeEvent {
            kind: 22,
            fields,
            flags: 0,
            x: 0.0,
            y: 0.0,
        }
    }

    fn sim(mode: CaptureMode, evs: &[FakeEvent]) -> Vec<Captured> {
        simulate(mode, &Chord::default(), evs)
    }

    #[test]
    fn input_judge_local_input_alive_uses_pointer_not_keys_in_observe() {
        // local_input_ok: keyDown 'b' + gerak tanpa tag. Observe ignores key events.
        let both = [
            key_ev(0x05, true, false),
            key_ev(0x05, false, false),
            move_ev(102.0, 50.0, false),
        ];
        let caps = sim(CaptureMode::Observe, &both);
        assert!(!has_key_down(&caps, 0x05), "Observe ignores key events");
        assert!(judge_alive(&caps).is_ok());
        // Hanya tuts (versi lama yang menunggu keyDown) tidak membuktikan capture hidup.
        let keys = sim(CaptureMode::Observe, &both[..2]);
        assert!(judge_alive(&keys).is_err());
        // Gerak bertanda tidak menghasilkan Pointer, jadi bukan bukti hidup.
        let tagged = sim(CaptureMode::Observe, &[move_ev(102.0, 50.0, true)]);
        assert!(judge_alive(&tagged).is_err());
    }

    #[test]
    fn input_judge_observe_tag_pair() {
        let evs = [move_ev(103.0, 50.0, true), move_ev(106.0, 50.0, false)];
        let caps = sim(CaptureMode::Observe, &evs);
        assert_eq!(pointers(&caps), [(106, 50)], "Only untagged events");
        assert!(judge_observe_tag(&caps, (103, 50), (106, 50)).is_ok());
        // Hanya yang bertanda: yang tanpa tag hilang.
        let only_tagged = sim(CaptureMode::Observe, &evs[..1]);
        assert!(judge_observe_tag(&only_tagged, (103, 50), (106, 50)).is_err());
        // Tanda bocor: Pointer bertanda ikut muncul.
        let leak = [
            Captured::Pointer {
                x: 103,
                y: 50,
                at: Instant::now(),
            },
            Captured::Pointer {
                x: 106,
                y: 50,
                at: Instant::now(),
            },
        ];
        assert!(judge_observe_tag(&leak, (103, 50), (106, 50)).is_err());
        // Tuts di Observe tidak dilihat sama sekali (kontradiksi M-1 versi lama).
        let key = sim(CaptureMode::Observe, &[key_ev(0x1b, true, false)]);
        assert!(key.is_empty());
    }

    #[test]
    fn input_judge_suppress_keys_and_no_pointer() {
        let untagged = sim(CaptureMode::Suppress, &[key_ev(0x06, true, false)]);
        assert!(judge_key_seen(&untagged, 0x06, true).is_ok());
        let tagged = sim(CaptureMode::Suppress, &[key_ev(0x19, true, true)]);
        assert!(judge_key_seen(&tagged, 0x19, false).is_ok());
        assert!(judge_key_seen(&tagged, 0x19, true).is_err());
        // Suppress tidak menghasilkan Pointer (kursor beku): aksi tidak boleh mengharapkannya.
        let mv = sim(CaptureMode::Suppress, &[move_ev(1.0, 1.0, false)]);
        assert!(pointers(&mv).is_empty());
        assert!(judge_alive(&mv).is_err());
    }

    #[test]
    fn input_judge_suppress_scroll_follows_k1_signs() {
        // Baris: vertikal +2 (atas), horizontal -1 (kanan) -> field 11/12.
        let line = sim(CaptureMode::Suppress, &[scroll_ev(vec![(11, 2), (12, -1)])]);
        assert_eq!(scroll_caps(&line), (-120, 240));
        assert!(judge_scroll(&line, -1, 1).is_ok());
        assert!(
            judge_scroll(&line, 1, 1).is_err(),
            "Unexpected horizontal polarity"
        );
        assert!(
            judge_scroll(&line, -1, -1).is_err(),
            "Unexpected vertical polarity"
        );
        // Piksel (kontinu): field 88 = 1, titik 96/97; baris diabaikan.
        let px = sim(
            CaptureMode::Suppress,
            &[scroll_ev(vec![
                (88, 1),
                (96, 20),
                (97, -10),
                (11, 0),
                (12, 0),
            ])],
        );
        let k = 120 / inject::PX_PER_NOTCH;
        assert_eq!(scroll_caps(&px), (-10 * k, 20 * k));
        assert!(judge_scroll(&px, -1, 1).is_ok());
        // Tanpa event: tanda yang dikirim tidak terpenuhi.
        assert!(judge_scroll(&[], -1, 1).is_err());
    }

    #[test]
    fn input_judge_chord_detected_in_suppress() {
        let mut down = key_ev(0x29, true, false);
        down.flags = keymap::FLAG_CTRL | keymap::FLAG_ALT | keymap::FLAG_SHIFT;
        let caps = sim(CaptureMode::Suppress, &[down]);
        assert!(has_chord(&caps));
        assert!(
            !has_key_down(&caps, 0x29),
            "The shortcut should not be forwarded as a Down event"
        );
    }

    #[test]
    fn input_kt1_label_covers_outcomes() {
        assert!(kt1_label(true, true, false, true).starts_with("H1"));
        assert!(kt1_label(true, false, false, true).contains("H2"));
        assert!(kt1_label(false, false, false, true).contains("H2"));
        assert!(kt1_label(true, true, true, true).contains("H5"));
        assert!(kt1_label(true, true, false, false).contains("H6"));
    }
}
