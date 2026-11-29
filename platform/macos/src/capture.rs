//! Capture input macOS (sisi pengendali): tap Quartz listen-only pada utas sendiri dengan
//! CFRunLoop. Disalin dari `desktop/src/macos_capture.rs` lalu dibungkus sebagai
//! `InputSource` + `CaptureControl` (K-3, U-3).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `capture::Source::new() -> io::Result<Source>`
//! (impl `tetituts::ports::InputSource`; `start` mengembalikan `Box<capture::Control>`
//! sebagai `Box<dyn CaptureControl>`). Pengisi: WS-20 (tanda tangan tidak boleh berubah).
//!
//! Keadaan sekarang (sebelum WS-20): hanya mode `Observe` (tap listen-only; event lokal
//! tetap sampai ke aplikasi). `set_mode(Suppress)` -> `Err(Unsupported)`.
//! - `start` tidak pernah memunculkan dialog izin: tanpa izin pemantauan input ->
//!   `Err(PermissionDenied)` dan tap tidak dipasang. Izin hilang saat berjalan ->
//!   `Captured::Stopped(PermissionLost)` lalu utas berhenti.
//! - Event bertanda `keymap::TAG` (buatan `inject`) diabaikan.
//! - Antrean (U-3(n)): callback hanya `try_send`, tidak pernah memblokir. Saat penuh,
//!   `Motion`/`Scroll`/`Pointer` digabung (dijumlahkan/diganti terbaru) dan `Down`/`Up`/
//!   `Chord`/`ForceLocal`/`Stopped` ditahan di backlog berurutan, tidak dibuang.
//! - `Captured::Pointer` memuat posisi global Quartz (titik, sudut kiri-atas layar utama).
//!   Penyelarasan ke ruang logis `MonitorInfo` dilakukan lapisan di atasnya (WS-20).
//! - Chord (U-3(k), opsional dalam `Observe`): dideteksi dari tap keyboard lewat
//!   `Chord::matches`; `Down`/auto-repeat/`Up` tuts chord ditelan dan hanya
//!   `Chord(ReturnLocal)` yang dikirim.

use crate::keymap::{self, TAG};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tetituts::lease::{Control as Ctl, Input};
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, ChordAction, ChordMods, ForceReason,
    InputSource, SourceCaps, StopReason,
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
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventGetLocation(event: Ref) -> Point;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGWarpMouseCursorPosition(point: Point) -> i32;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFMachPortCreateRunLoopSource(allocator: *const c_void, port: Ref, order: isize) -> Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(runloop: Ref, source: Ref, mode: *const c_void);
    fn CFRunLoopRemoveSource(runloop: Ref, source: Ref, mode: *const c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: bool) -> i32;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRelease(value: *const c_void);
}

/// Izin pemantauan input saat ini, tanpa meminta atau memunculkan dialog.
pub fn can_listen() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

// ------------------------------------------------------------ keadaan chord/watchdog (murni)

/// Chord darurat dan watchdog yang dibaca callback; reset tiap `start` (Control baru).
#[derive(Debug)]
struct ChordState {
    chord: Chord,
    watchdog: Option<Duration>,
}

impl ChordState {
    fn new() -> Self {
        ChordState {
            chord: Chord::default(),
            watchdog: None,
        }
    }

    fn set_chord(&mut self, chord: &Chord) -> io::Result<()> {
        if !chord.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "chord tidak sah: tuts tidak dikenal atau tanpa modifier",
            ));
        }
        self.chord = chord.clone();
        Ok(())
    }

    fn set_watchdog(&mut self, max: Option<Duration>) -> io::Result<()> {
        if max == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "watchdog nol tidak sah (gunakan None untuk mematikan)",
            ));
        }
        self.watchdog = max;
        Ok(())
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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
    scroll_dx: i64,
    scroll_dy: i64,
    flags: u64,
    x: f64,
    y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Out {
    Input(Input),
    Pointer(i32, i32),
    Chord,
}

/// Bit modifier bergantung perangkat (`NX_DEVICE*KEYMASK`) per kode tuts modifier.
fn device_bit(keycode: i64) -> Option<u64> {
    Some(match keycode {
        59 => 0x1,    // Ctrl kiri
        56 => 0x2,    // Shift kiri
        60 => 0x4,    // Shift kanan
        55 => 0x8,    // Cmd kiri
        54 => 0x10,   // Cmd kanan
        58 => 0x20,   // Option kiri
        61 => 0x40,   // Option kanan
        62 => 0x2000, // Ctrl kanan
        _ => return None,
    })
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
}

impl Decoder {
    fn decode(&mut self, chord: &Chord, raw: &Raw, out: &mut dyn FnMut(Out)) {
        match raw.kind {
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
            12 => {
                // Tuts modifier: arah dari bit perangkat; CapsLock/Fn tidak dipetakan.
                let (Some(usage), Some(bit)) =
                    (keymap::usage_for(raw.keycode), device_bit(raw.keycode))
                else {
                    return;
                };
                let down = raw.flags & bit != 0;
                out(Out::Input(if down {
                    Input::Down(Ctl::Key(usage))
                } else {
                    Input::Up(Ctl::Key(usage))
                }));
            }
            1..=4 | 25 | 26 => {
                let button = match raw.kind {
                    1 | 2 => 1,
                    3 | 4 => 2,
                    _ if raw.button_number == 2 => 3,
                    _ => return, // tombol tambahan tidak dipetakan
                };
                out(Out::Input(if matches!(raw.kind, 1 | 3 | 25) {
                    Input::Down(Ctl::Button(button))
                } else {
                    Input::Up(Ctl::Button(button))
                }));
            }
            5..=7 | 27 => {
                if raw.kind == 27 && raw.button_number != 2 {
                    return;
                }
                out(Out::Input(Input::Motion {
                    dx: clamp_i32(raw.dx),
                    dy: clamp_i32(raw.dy),
                }));
                out(Out::Pointer(raw.x.round() as i32, raw.y.round() as i32));
            }
            22 => {
                // Garis Quartz -> 1/120 takik (K-1); positif: horizontal kiri, vertikal atas.
                out(Out::Input(Input::Scroll {
                    dx: clamp_i32(raw.scroll_dx.saturating_mul(120)),
                    dy: clamp_i32(raw.scroll_dy.saturating_mul(120)),
                }));
            }
            _ => {}
        }
    }
}

// ------------------------------------------------------------ pompa antrean (murni)

/// Menyerahkan `Captured` ke antrean engine tanpa pernah memblokir.
struct Pump {
    tx: SyncSender<Captured>,
    backlog: VecDeque<Captured>,
    motion: (i32, i32),
    scroll: (i32, i32),
    pointer: Option<(i32, i32)>,
    at: Instant,
    gone: bool,
}

impl Pump {
    fn new(tx: SyncSender<Captured>) -> Self {
        Pump {
            tx,
            backlog: VecDeque::new(),
            motion: (0, 0),
            scroll: (0, 0),
            pointer: None,
            at: Instant::now(),
            gone: false,
        }
    }

    fn pending(&self) -> bool {
        !self.backlog.is_empty()
            || self.motion != (0, 0)
            || self.scroll != (0, 0)
            || self.pointer.is_some()
    }

    fn motion(&mut self, dx: i32, dy: i32, at: Instant) {
        self.motion = (
            self.motion.0.saturating_add(dx),
            self.motion.1.saturating_add(dy),
        );
        self.at = at;
        self.flush();
    }

    fn scroll(&mut self, dx: i32, dy: i32, at: Instant) {
        self.scroll = (
            self.scroll.0.saturating_add(dx),
            self.scroll.1.saturating_add(dy),
        );
        self.at = at;
        self.flush();
    }

    fn pointer(&mut self, x: i32, y: i32, at: Instant) {
        self.pointer = Some((x, y));
        self.at = at;
        self.flush();
    }

    /// `Down`/`Up`/`Chord`/`ForceLocal`/`Stopped`: tidak boleh dibuang. Gabungan yang
    /// tertunda dipindah dulu ke backlog agar urutan terjaga.
    fn essential(&mut self, c: Captured) {
        self.spill();
        self.backlog.push_back(c);
        self.flush();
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

    /// Satu `try_send`; `true` bila terkirim. `Full` -> `false` (coba lagi nanti).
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

    fn flush(&mut self) {
        while let Some(front) = self.backlog.front().copied() {
            if !self.send(front) {
                return;
            }
            self.backlog.pop_front();
        }
        let at = self.at;
        if self.motion != (0, 0) {
            let (dx, dy) = self.motion;
            if !self.send(Captured::Input {
                input: Input::Motion { dx, dy },
                at,
            }) {
                return;
            }
            self.motion = (0, 0);
        }
        if self.scroll != (0, 0) {
            let (dx, dy) = self.scroll;
            if !self.send(Captured::Input {
                input: Input::Scroll { dx, dy },
                at,
            }) {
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

    fn out(&mut self, o: Out, at: Instant) {
        match o {
            Out::Input(Input::Motion { dx, dy }) => self.motion(dx, dy, at),
            Out::Input(Input::Scroll { dx, dy }) => self.scroll(dx, dy, at),
            Out::Input(input) => self.essential(Captured::Input { input, at }),
            Out::Pointer(x, y) => self.pointer(x, y, at),
            Out::Chord => self.essential(Captured::Chord(ChordAction::ReturnLocal)),
        }
    }
}

// ------------------------------------------------------------ tap

struct Shared {
    state: Mutex<ChordState>,
    mode: Mutex<CaptureMode>,
    cancel: AtomicBool,
}

impl Shared {
    fn new() -> Arc<Shared> {
        Arc::new(Shared {
            state: Mutex::new(ChordState::new()),
            mode: Mutex::new(CaptureMode::Observe),
            cancel: AtomicBool::new(false),
        })
    }
}

struct Cb {
    shared: Arc<Shared>,
    pump: Pump,
    decoder: Decoder,
    tap: Ref,
}

extern "C" fn callback(_: Ref, kind: u32, event: Ref, user: *mut c_void) -> Ref {
    let cb = unsafe { &mut *(user as *mut Cb) };
    let at = Instant::now();
    if kind >= 0xffff_fffe {
        // Tap dimatikan sistem (timeout/input pengguna): nyalakan lagi dan laporkan.
        unsafe { CGEventTapEnable(cb.tap, true) };
        cb.pump
            .essential(Captured::ForceLocal(ForceReason::TapTimeout));
        return event;
    }
    let field = |n| unsafe { CGEventGetIntegerValueField(event, n) };
    if field(42) == TAG {
        return event;
    }
    let loc = unsafe { CGEventGetLocation(event) };
    let raw = Raw {
        kind,
        keycode: field(9),
        autorepeat: field(8),
        button_number: field(3),
        dx: field(4),
        dy: field(5),
        scroll_dy: field(11),
        scroll_dx: field(12),
        flags: unsafe { CGEventGetFlags(event) },
        x: loc.x,
        y: loc.y,
    };
    let Cb {
        shared,
        pump,
        decoder,
        ..
    } = cb;
    let state = lock(&shared.state);
    decoder.decode(&state.chord, &raw, &mut |o| pump.out(o, at));
    event
}

/// Tubuh utas capture. `ready` menerima hasil pemasangan tap tepat satu kali.
fn run(shared: Arc<Shared>, tx: SyncSender<Captured>, ready: mpsc::Sender<io::Result<()>>) {
    // Keadaan callback dimiliki pointer mentah: tidak ada `&mut`/Box induk yang hidup
    // melintasi pemanggilan run loop (menghindari aliasing). Dibebaskan tepat sekali di
    // setiap jalur keluar, setelah tap tak lagi bisa memanggil callback.
    let cb: *mut Cb = Box::into_raw(Box::new(Cb {
        shared: Arc::clone(&shared),
        pump: Pump::new(tx),
        decoder: Decoder::default(),
        tap: std::ptr::null_mut(),
    }));
    let mask = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27]
        .into_iter()
        .fold(0u64, |mask, kind| mask | (1u64 << kind));
    unsafe {
        let tap = CGEventTapCreate(1, 0, 1, mask, callback, cb.cast::<c_void>());
        if tap.is_null() {
            drop(Box::from_raw(cb));
            let _ = ready.send(Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "tap event tidak bisa dibuat (izin Input Monitoring?)",
            )));
            return;
        }
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        if source.is_null() {
            CFMachPortInvalidate(tap);
            CFRelease(tap);
            drop(Box::from_raw(cb));
            let _ = ready.send(Err(io::Error::other(
                "sumber run loop untuk tap gagal dibuat",
            )));
            return;
        }
        (*cb).tap = tap;
        let runloop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(runloop, source, kCFRunLoopDefaultMode);
        CGEventTapEnable(tap, true);
        let _ = ready.send(Ok(()));

        let mut round = 0u32;
        let mut lost = false;
        while !shared.cancel.load(Ordering::Acquire) && !(*cb).pump.gone {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
            (*cb).pump.flush();
            round = round.wrapping_add(1);
            if round.is_multiple_of(10) && !can_listen() {
                (*cb)
                    .pump
                    .essential(Captured::Stopped(StopReason::PermissionLost));
                lost = true;
                break;
            }
        }
        CGEventTapEnable(tap, false);
        CFRunLoopRemoveSource(runloop, source, kCFRunLoopDefaultMode);
        CFMachPortInvalidate(tap);
        CFRelease(source);
        CFRelease(tap);
        // `Stopped` tidak boleh hilang: beri antrean sedikit waktu mengosong (maks ~1 s).
        if lost {
            for _ in 0..20 {
                (*cb).pump.flush();
                if !(*cb).pump.pending() || (*cb).pump.gone {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // Tap sudah dilepas dan di-invalidate: callback tak akan dipanggil lagi.
        drop(Box::from_raw(cb));
    }
}

// ------------------------------------------------------------ Source / Control

pub struct Source {
    _private: (),
}

impl Source {
    /// KONSTRUKTOR BEKU (K-8, WS-01). Tidak memeriksa izin dan tidak memasang tap
    /// (itu terjadi di `start`).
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
        if !can_listen() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "izin pemantauan input (Input Monitoring) belum diberikan",
            ));
        }
        let shared = Shared::new();
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("tetituts-capture".into())
            .spawn(move || run(thread_shared, events, ready_tx))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Box::new(Control {
                shared,
                thread: Mutex::new(Some(handle)),
            })),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err(io::Error::other("utas capture berhenti sebelum siap"))
            }
        }
    }
}

pub struct Control {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Control {
    fn shutdown(&self) {
        self.shared.cancel.store(true, Ordering::Release);
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
        }
    }

    #[cfg(test)]
    fn detached() -> Control {
        Control {
            shared: Shared::new(),
            thread: Mutex::new(None),
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl CaptureControl for Control {
    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        match mode {
            CaptureMode::Observe => {
                *lock(&self.shared.mode) = CaptureMode::Observe;
                Ok(())
            }
            CaptureMode::Suppress => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Suppress belum didukung (capture aktif = WS-20)",
            )),
        }
    }

    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        Ok(()) // backend bukan barriers: tanpa efek
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        if activation.is_some() {
            return Ok(()); // tanpa aktivasi di backend ini: pelepasan lama diabaikan
        }
        self.set_mode(CaptureMode::Observe)?;
        match at {
            Some((x, y)) => self.warp(x, y),
            None => Ok(()),
        }
    }

    fn warp(&self, x: i32, y: i32) -> io::Result<()> {
        let err = unsafe {
            CGWarpMouseCursorPosition(Point {
                x: f64::from(x),
                y: f64::from(y),
            })
        };
        if err == 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "CGWarpMouseCursorPosition gagal ({err})"
            )))
        }
    }

    fn any_held(&self) -> io::Result<bool> {
        const HID_SYSTEM_STATE: i32 = 1;
        let key = (0u16..=127)
            .filter(|&k| k != 57) // CapsLock: status kunci, bukan tahanan
            .any(|k| unsafe { CGEventSourceKeyState(HID_SYSTEM_STATE, k) });
        Ok(key || (0u32..=4).any(|b| unsafe { CGEventSourceButtonState(HID_SYSTEM_STATE, b) }))
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        lock(&self.shared.state).set_chord(chord)
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        lock(&self.shared.state).set_watchdog(max)
    }

    fn stop(self: Box<Self>) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn run_decode(raw: Raw, chord: &Chord, dec: &mut Decoder) -> Vec<Out> {
        let mut v = Vec::new();
        dec.decode(chord, &raw, &mut |o| v.push(o));
        v
    }

    #[test]
    fn rejects_invalid_native_codes_and_extra_buttons() {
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
            run_decode(raw, &c, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Button(3)))]
        );
        raw.button_number = 3;
        assert!(run_decode(raw, &c, &mut dec).is_empty());
        raw.button_number = -1;
        assert!(run_decode(raw, &c, &mut dec).is_empty());
        let key = Raw {
            kind: 10,
            keycode: 65535,
            ..Raw::default()
        };
        assert!(run_decode(key, &c, &mut dec).is_empty());
    }

    #[test]
    fn denied_permission_never_installs_a_tap() {
        let (tx, _rx) = mpsc::sync_channel(1);
        if !can_listen() {
            let err = Source::new().unwrap().start(tx).err().expect("harus gagal");
            assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        } else {
            // Izin ada: tap listen-only aman dipasang lalu dihentikan.
            let control = Source::new().unwrap().start(tx).expect("start harus Ok");
            control.stop();
        }
    }

    #[test]
    fn source_caps_are_observe_only() {
        let caps = Source::new().unwrap().caps();
        assert!(caps.pointer_observe && !caps.barriers);
    }

    #[test]
    fn keys_modifiers_scroll_and_motion_decode() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        let down = Raw {
            kind: 10,
            keycode: 0,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(down, &c, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Key(0x04)))]
        );
        let repeat = Raw {
            autorepeat: 1,
            ..down
        };
        assert!(run_decode(repeat, &c, &mut dec).is_empty());
        // Shift kiri (kode 56) turun lalu naik, arah dari bit perangkat.
        let shift_down = Raw {
            kind: 12,
            keycode: 56,
            flags: 0x2 | keymap::FLAG_SHIFT,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(shift_down, &c, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Key(0xe1)))]
        );
        let shift_up = Raw {
            flags: 0,
            ..shift_down
        };
        assert_eq!(
            run_decode(shift_up, &c, &mut dec),
            vec![Out::Input(Input::Up(Ctl::Key(0xe1)))]
        );
        let scroll = Raw {
            kind: 22,
            scroll_dy: 2,
            scroll_dx: -1,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(scroll, &c, &mut dec),
            vec![Out::Input(Input::Scroll { dx: -120, dy: 240 })]
        );
        let mv = Raw {
            kind: 5,
            dx: 3,
            dy: -2,
            x: 10.4,
            y: 20.6,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(mv, &c, &mut dec),
            vec![
                Out::Input(Input::Motion { dx: 3, dy: -2 }),
                Out::Pointer(10, 21)
            ]
        );
    }

    #[test]
    fn chord_is_detected_and_its_key_swallowed() {
        let mut dec = Decoder::default();
        let c = Chord::default();
        let flags = keymap::FLAG_CTRL | keymap::FLAG_ALT | keymap::FLAG_SHIFT;
        let esc = Raw {
            kind: 10,
            keycode: 53,
            flags,
            ..Raw::default()
        };
        assert_eq!(run_decode(esc, &c, &mut dec), vec![Out::Chord]);
        // Auto-repeat dan Up tuts chord ditelan.
        assert!(run_decode(
            Raw {
                autorepeat: 1,
                ..esc
            },
            &c,
            &mut dec
        )
        .is_empty());
        assert!(run_decode(Raw { kind: 11, ..esc }, &c, &mut dec).is_empty());
        // Setelah itu Escape biasa lewat; superset modifier tidak cocok.
        let plain = Raw {
            kind: 10,
            keycode: 53,
            flags: 0,
            ..Raw::default()
        };
        assert_eq!(
            run_decode(plain, &c, &mut dec),
            vec![Out::Input(Input::Down(Ctl::Key(0x29)))]
        );
        let superset = Raw {
            flags: flags | keymap::FLAG_META,
            ..plain
        };
        assert_eq!(run_decode(superset, &c, &mut dec).len(), 1);
        assert_ne!(run_decode(superset, &c, &mut dec), vec![Out::Chord]);
    }

    #[test]
    fn full_queue_merges_motion_but_never_drops_essentials() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pump = Pump::new(tx);
        let t = Instant::now();
        pump.out(Out::Input(Input::Down(Ctl::Key(0x04))), t); // mengisi antrean (kapasitas 1)
        pump.out(Out::Input(Input::Motion { dx: 1, dy: 2 }), t);
        pump.out(Out::Input(Input::Motion { dx: 3, dy: 4 }), t);
        pump.out(Out::Chord, t);
        pump.out(Out::Input(Input::Up(Ctl::Key(0x04))), t);
        assert!(pump.pending());
        let mut got = Vec::new();
        for _ in 0..10 {
            while let Ok(c) = rx.try_recv() {
                got.push(c);
            }
            pump.flush();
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

    #[test]
    fn disconnected_consumer_marks_pump_gone_without_blocking() {
        let (tx, rx) = mpsc::sync_channel(1);
        drop(rx);
        let mut pump = Pump::new(tx);
        pump.out(Out::Chord, Instant::now());
        assert!(pump.gone);
    }

    #[test]
    fn set_chord_rejects_invalid_and_keeps_previous() {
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
            assert_eq!(lock(&ctl.shared.state).chord, valid);
        }
    }

    #[test]
    fn set_watchdog_rejects_zero_and_new_control_resets() {
        let ctl = Control::detached();
        assert_eq!(
            ctl.set_watchdog(Some(Duration::ZERO)).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(lock(&ctl.shared.state).watchdog, None);
        ctl.set_watchdog(Some(Duration::from_secs(5))).unwrap();
        ctl.set_chord(&Chord {
            key: "KeyQ".into(),
            ..Chord::default()
        })
        .unwrap();
        assert_eq!(
            lock(&ctl.shared.state).watchdog,
            Some(Duration::from_secs(5))
        );
        ctl.set_watchdog(None).unwrap();
        assert_eq!(lock(&ctl.shared.state).watchdog, None);
        // Control baru (start ulang) kembali ke bawaan.
        let fresh = Control::detached();
        assert_eq!(lock(&fresh.shared.state).chord, Chord::default());
        assert_eq!(lock(&fresh.shared.state).watchdog, None);
    }

    #[test]
    fn modes_and_noop_controls_follow_u3() {
        let ctl = Control::detached();
        ctl.set_mode(CaptureMode::Observe).unwrap();
        assert_eq!(
            ctl.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        ctl.set_barriers(1, &[]).unwrap();
        ctl.release(None, None).unwrap(); // tanpa warp: tidak menyentuh kursor nyata
        ctl.release(Some(7), Some((1, 1))).unwrap(); // aktivasi lama diabaikan
    }
}
