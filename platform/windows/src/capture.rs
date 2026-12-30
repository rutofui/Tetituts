//! Capture hook tingkat rendah (WH_KEYBOARD_LL/WH_MOUSE_LL) sebagai `InputSource`.
//!
//! KONSTRUKTOR BEKU: `capture::Source::new() -> io::Result<Source>` (impl `InputSource`; `start` → `Box<capture::Control>`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Berkas ini hanya lapisan FFI tipis. Semua keputusan (terjemahan event, mode `Observe`/`Suppress`,
//! delta, chord, watchdog, antrean, deteksi hook dicopot) ada di `chord_state.rs` (murni, dites di host).
//!
//! Perilaku (belum dijalankan di Windows nyata; butir GF-WIN.2/.4/.8):
//! - Satu utas `tetituts-capture` memasang KEDUA hook secara permanen dan memompa pesan dengan
//!   `GetMessageW`; `stop()` menandai permintaan berhenti, membangunkan utas lalu join. Callback hanya menerjemahkan,
//!   memutuskan lewat `Core`, `try_send`, dan kembali (batas `LowLevelHooksTimeout`); kerja lain
//!   (kursor, perintah mode, pemeriksaan berkala) berjalan di pompa pesan lewat `WM_APP`/`WM_TIMER`.
//! - `Observe`: semua event diteruskan (`CallNextHookEx`); posisi/tombol/roda dilaporkan, tuts tidak.
//! - `Suppress`: event non-`TAG` ditelan (nilai kembali 1). Kursor dijangkarkan di pusat monitor di
//!   bawah kursor (`SetCursorPos`) dan disembunyikan; delta = `pt` hook - jangkar, karena event gerak
//!   ditelan. Raw Input memberi delta fisik bila tersedia, dengan delta hook sebagai cadangan.
//!   Tiap tick (25 ms) memeriksa posisi. Galat baca atau drift mengakhiri Suppress.
//! - Event hasil injeksi sendiri (`dwExtraInfo == inject::TAG`) lolos dan tak dilaporkan.
//! - Mode pointer bersama (`set_hide_cursor(true)`; kursor memang selalu disembunyikan saat
//!   `Suppress`, jadi panggilan itu di sini hanya saklar mode; mati sejak tiap `start`): gerak
//!   suntikan sendiri ditelan saat `Suppress` (lihat `Core::mouse`), dan `Suppress` ditolak
//!   (`WouldBlock`) selama jendela depan berintegritas lebih tinggi (hook buta di sana, jadi
//!   jangkar pasti bergeser). Di luar mode itu keduanya seperti dulu.
//!   Event injeksi proses lain (`LLKHF_INJECTED`/`LLMHF_INJECTED`) diperlakukan sebagai input biasa
//!   (kecocokan-port.md hanya menetapkan pengecualian `TAG`).
//! - Hook dicopot sistem tanpa kabar: tiap 250 ms utas membandingkan `GetLastInputInfo` dengan
//!   waktu callback terakhir; input yang tak terlihat hook > 1,5 s berarti hook mati -> turun ke
//!   `Observe` + `ForceLocal(TapTimeout)` (hanya bila `Suppress`), hook dipasang ulang; pasang ulang
//!   gagal -> `Stopped(Fatal)`.
//! - `start` tidak memunculkan dialog dan tidak membutuhkan izin khusus; kegagalan `SetWindowsHookExW`
//!   dikembalikan apa adanya (`ERROR_ACCESS_DENIED` -> `PermissionDenied`).

use crate::chord_state::{
    self, center_of, hook_stalled, translate_key, translate_mouse, ChordState, Core, Demote,
};
use crate::monitor_layout::PhysicalMonitor;
use crate::{cursor, inject, monitors, permissions};
use cursor::CursorGuard;
use std::cell::RefCell;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, SourceCaps, StopReason,
};
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PeekMessageW, PostThreadMessageW,
    RegisterClassW, SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK,
    HWND_MESSAGE, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_APP, WM_INPUT, WM_TIMER, WM_USER, WNDCLASSW,
};

// Konstanta murni di chord_state.rs dikunci ke nilai windows-sys (gagal kompilasi bila berbeda).
const _: () = {
    use windows_sys::Win32::UI::WindowsAndMessaging as w;
    assert!(chord_state::LLKHF_EXTENDED == w::LLKHF_EXTENDED);
    assert!(chord_state::LLKHF_UP == w::LLKHF_UP);
    assert!(
        chord_state::VK_PACKET == windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_PACKET as u32
    );
    assert!(chord_state::WM_MOUSEMOVE == w::WM_MOUSEMOVE);
    assert!(chord_state::WM_LBUTTONDOWN == w::WM_LBUTTONDOWN);
    assert!(chord_state::WM_LBUTTONUP == w::WM_LBUTTONUP);
    assert!(chord_state::WM_RBUTTONDOWN == w::WM_RBUTTONDOWN);
    assert!(chord_state::WM_RBUTTONUP == w::WM_RBUTTONUP);
    assert!(chord_state::WM_MBUTTONDOWN == w::WM_MBUTTONDOWN);
    assert!(chord_state::WM_MBUTTONUP == w::WM_MBUTTONUP);
    assert!(chord_state::WM_XBUTTONDOWN == w::WM_XBUTTONDOWN);
    assert!(chord_state::WM_XBUTTONUP == w::WM_XBUTTONUP);
    assert!(chord_state::WM_MOUSEWHEEL == w::WM_MOUSEWHEEL);
    assert!(chord_state::WM_MOUSEHWHEEL == w::WM_MOUSEHWHEEL);
};

const HC_ACTION: i32 = 0;
/// Periode tick utas capture (pengosongan antrean, watchdog, jangkar kursor).
const TICK_MS: u32 = 25;
const SLOW_CHECK: Duration = Duration::from_millis(250);
const MONITOR_REFRESH: Duration = Duration::from_secs(1);
/// Batas tunggu jawaban utas capture untuk `set_mode`.
const ACK_TIMEOUT: Duration = Duration::from_millis(1800);
/// VK modifier menurut urutan HID `0xe0..=0xe7`: LCtrl, LShift, LAlt, LWin, RCtrl, RShift, RAlt, RWin.
const MOD_VKS: [i32; 8] = [0xa2, 0xa0, 0xa4, 0x5b, 0xa3, 0xa1, 0xa5, 0x5c];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------ keadaan utas hook

/// Keadaan yang dibaca callback; milik utas capture (callback berjalan di dalam `GetMessageW`-nya).
struct Ctx {
    core: Core,
    tid: u32,
    /// `time` event hook terakhir (tick ms), pembanding `GetLastInputInfo`.
    last_hook: u32,
    cursor: Option<CursorGuard>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

/// `None` bila keadaan sedang dipinjam (callback reentran): pemanggil harus gagal-terbuka.
fn with_ctx<R>(f: impl FnOnce(&mut Ctx) -> R) -> Option<R> {
    CTX.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn ctx<R>(f: impl FnOnce(&mut Ctx) -> R) -> io::Result<R> {
    with_ctx(f).ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "capture sedang sibuk"))
}

/// Jalankan keputusan `Core` untuk satu event; bangunkan pompa bila mode berubah (pemulihan kursor).
fn decide(time: u32, f: impl FnOnce(&mut Core) -> bool) -> bool {
    with_ctx(|c| {
        if time != 0 {
            c.last_hook = time;
        }
        let before = c.core.mode();
        let swallow = f(&mut c.core);
        if c.core.mode() != before {
            // SAFETY: tanpa penunjuk; `tid` = utas pompa pesan ini.
            unsafe { PostThreadMessageW(c.tid, WM_APP, 0, 0) };
        }
        swallow
    })
    .unwrap_or(false)
}

const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
static RAW_CLASS_INIT: Once = Once::new();

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION && lparam != 0 {
        // SAFETY: untuk `HC_ACTION` lparam menunjuk `KBDLLHOOKSTRUCT` valid selama callback.
        let h = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let ev = translate_key(h.vkCode, h.scanCode, h.flags, h.dwExtraInfo, inject::TAG);
        if !ev.tagged && !ev.down && chord_state::hardware_scan(h.vkCode, h.scanCode) == Some(0x21d)
        {
            with_ctx(|c| c.core.clear_local_lctrl());
        }
        // Mode bersama: tuts media/volume/browser/launch tak terpetakan bekerja lokal (lihat
        // `local_only_key`); tetap lewat `decide` agar `last_hook` tercatat.
        let local = chord_state::local_only_key(h.vkCode, ev);
        if decide(h.time, |core| {
            !(local && core.shared()) && core.key(ev, Instant::now())
        }) {
            return 1;
        }
    }
    // SAFETY: meneruskan argumen hook apa adanya.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn raw_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_INPUT && lp != 0 {
        let mut raw: RAWINPUT = unsafe { zeroed() };
        let mut size = size_of::<RAWINPUT>() as u32;
        let got = unsafe {
            GetRawInputData(
                lp as HRAWINPUT,
                RID_INPUT,
                (&mut raw as *mut RAWINPUT).cast(),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if got != u32::MAX
            && got >= size_of::<RAWINPUTHEADER>() as u32
            && raw.header.dwType == RIM_TYPEMOUSE
        {
            let m = unsafe { raw.data.mouse };
            if m.ulExtraInformation != inject::TAG as u32
                && (m.usFlags & MOUSE_MOVE_ABSOLUTE) == 0
                && (m.lLastX, m.lLastY) != (0, 0)
            {
                let now = Instant::now();
                crate::edge_drop::raw_delta(m.lLastX, m.lLastY);
                with_ctx(|c| c.core.raw_motion(m.lLastX, m.lLastY, now));
            }
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

// Windows permits one registration per process for the mouse. Capture
// always has priority, the file-only listener only fills an empty slot.
static RAW_OWNER: Mutex<usize> = Mutex::new(0);
pub(crate) struct RawInputSink {
    hwnd: HWND,
}

impl RawInputSink {
    pub(crate) fn install(fallback: bool) -> Option<Self> {
        let mut owner = RAW_OWNER.lock().unwrap_or_else(|e| e.into_inner());
        if fallback && *owner != 0 {
            return None;
        }
        let class: Vec<u16> = "TetitutsCaptureRaw\0".encode_utf16().collect();
        unsafe {
            let hinst = GetModuleHandleW(null());
            let mut reg_ok = true;
            RAW_CLASS_INIT.call_once(|| {
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(raw_wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class.as_ptr(),
                };
                if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    reg_ok = false;
                }
            });
            if !reg_ok {
                return None;
            }
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let dev = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            };
            if RegisterRawInputDevices(&dev, 1, size_of::<RAWINPUTDEVICE>() as u32) == 0 {
                DestroyWindow(hwnd);
                return None;
            }
            *owner = hwnd as usize;
            Some(Self { hwnd })
        }
    }
}

impl Drop for RawInputSink {
    fn drop(&mut self) {
        unsafe {
            let dev = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: null_mut(),
            };
            let mut owner = RAW_OWNER.lock().unwrap_or_else(|e| e.into_inner());
            if *owner == self.hwnd as usize {
                let _ = RegisterRawInputDevices(&dev, 1, size_of::<RAWINPUTDEVICE>() as u32);
                *owner = 0;
            }
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION && lparam != 0 {
        // SAFETY: untuk `HC_ACTION` lparam menunjuk `MSLLHOOKSTRUCT` valid selama callback.
        let h = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let ev = translate_mouse(
            wparam as u32,
            h.pt.x,
            h.pt.y,
            h.mouseData,
            h.dwExtraInfo,
            inject::TAG,
        );
        if decide(h.time, |core| core.mouse(ev, Instant::now())) {
            return 1;
        }
    }
    // SAFETY: meneruskan argumen hook apa adanya.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Kedua hook terpasang; `Drop` melepasnya (jalur mana pun, termasuk unwinding).
struct Hooks {
    keyboard: HHOOK,
    mouse: HHOOK,
}

impl Hooks {
    fn install() -> io::Result<Hooks> {
        // SAFETY: hook global (`dwThreadId` 0) dengan modul proses ini; callback `extern "system"`.
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
            if keyboard.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
            if mouse.is_null() {
                let e = io::Error::last_os_error();
                UnhookWindowsHookEx(keyboard);
                return Err(e);
            }
            Ok(Hooks { keyboard, mouse })
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        // SAFETY: handle dari `install`, dilepas tepat sekali.
        unsafe {
            UnhookWindowsHookEx(self.keyboard);
            UnhookWindowsHookEx(self.mouse);
        }
    }
}

fn last_input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` valid dengan `cbSize` terisi.
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

/// Modifier fisik tertahan menurut OS, bit i = HID `0xe0 + i`.
fn held_mods_mask() -> u8 {
    MOD_VKS.iter().enumerate().fold(0, |m, (i, &vk)| {
        // SAFETY: tanpa penunjuk; bit tertinggi = tuts sedang turun.
        if unsafe { GetAsyncKeyState(vk) } < 0 {
            m | (1 << i)
        } else {
            m
        }
    })
}

// ------------------------------------------------------------ utas capture

enum Cmd {
    SetMode {
        mode: CaptureMode,
        at: Option<(i32, i32)>,
        ack: mpsc::Sender<io::Result<()>>,
    },
    Warp {
        x: i32,
        y: i32,
        ack: mpsc::Sender<io::Result<()>>,
    },
}

struct MonWatcher {
    stop: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl MonWatcher {
    fn start() -> (Self, Receiver<Vec<PhysicalMonitor>>) {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let s2 = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("tetituts-cap-mon".into())
            .spawn(move || {
                let mut last: Option<Vec<PhysicalMonitor>> = None;
                let (m, cv) = &*s2;
                let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let res = cv
                        .wait_timeout(g, MONITOR_REFRESH)
                        .unwrap_or_else(|e| e.into_inner());
                    g = res.0;
                    if *g {
                        return;
                    }
                    drop(g);
                    if let Ok(now) = monitors::physical() {
                        if last.as_ref() != Some(&now) {
                            last = Some(now.clone());
                            if tx.send(now).is_err() {
                                return;
                            }
                        }
                    }
                    g = m.lock().unwrap_or_else(|e| e.into_inner());
                    if *g {
                        return;
                    }
                }
            })
            .ok();
        (Self { stop, handle }, rx)
    }
}

impl Drop for MonWatcher {
    fn drop(&mut self) {
        {
            let (m, cv) = &*self.stop;
            *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct Engine {
    hooks: Option<Hooks>,
    cursor_watch: cursor::ExitWatch,
    cmds: Receiver<Cmd>,
    mon_rx: Receiver<Vec<PhysicalMonitor>>,
    last_slow: Instant,
}

/// `GetAsyncKeyState` untuk tombol mouse & tuts keyboard standar yang valid (hindari VK IME/OEM/VK_PACKET palsu).
fn physical_held() -> bool {
    let held = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
    let mouse_held = [0x01, 0x02, 0x04, 0x05, 0x06].into_iter().any(held);
    let key_held = (0x08..=0xDF_i32)
        .filter(|&vk| {
            matches!(
                vk,
                0x08 | 0x09
                    | 0x0D
                    | 0x10..=0x13
                    | 0x1B
                    | 0x20..=0x2F
                    | 0x30..=0x39
                    | 0x41..=0x5D
                    | 0x60..=0x87
                    | 0xA0..=0xA5
                    | 0xBA..=0xC0
                    | 0xDB..=0xDF
            )
        })
        .any(held);
    mouse_held || key_held || held(0xE2)
}

impl Engine {
    fn enter_suppress(&mut self) -> io::Result<()> {
        if let Some(anchor) = ctx(|c| c.core.suppress_anchor())? {
            if cursor::position_physical().ok() == Some(anchor) {
                return Ok(());
            }
            ctx(|c| c.core.demote(Demote::Watchdog, Instant::now()))?;
            self.enter_observe(None)?;
            return Err(io::Error::other("jangkar fisik hilang"));
        }
        // Hook LL buta di atas jendela ber-elevasi: gerak pertama menggeser jangkar (`Watchdog`).
        // Tolak di muka agar pengikut pointer bersama tidak berkedip tiap percobaan ulang.
        if ctx(|c| c.core.shared())? && Self::foreground_is_elevated() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "An elevated window is in the foreground",
            ));
        }
        let held = physical_held();
        if !ctx(|c| c.core.can_suppress(held))? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Input is still held down",
            ));
        }
        let monitors = ctx(|c| c.core.monitors().to_vec())?;
        let pos = cursor::position_physical()?;
        let desired = center_of(&monitors, pos).unwrap_or(pos);
        let mut guard = CursorGuard::freeze()?;
        // Keep the local cursor visible if crash recovery is unavailable.
        if self.cursor_watch.can_hide() {
            let _ = guard.hide();
        }
        let anchor = match cursor::warp_physical_verified(desired.0, desired.1) {
            Ok(anchor) => anchor,
            Err(e) => {
                let _ = cursor::warp_physical(pos.0, pos.1);
                return Err(e);
            }
        };
        let mask = held_mods_mask();
        let held = physical_held();
        let entered = ctx(|c| {
            c.core.seed_mods(mask);
            if !c.core.can_suppress(held) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Input is still held down",
                ));
            }
            c.core.enter_suppress(Instant::now(), anchor);
            c.core.set_entry_origin(pos);
            c.cursor = Some(guard);
            Ok(())
        })
        .and_then(|result| result);
        if entered.is_err() {
            let _ = cursor::warp_physical(pos.0, pos.1);
        }
        entered
    }

    fn enter_observe(&mut self, at: Option<(i32, i32)>) -> io::Result<()> {
        let (cursor, origin) = ctx(|c| {
            c.core.enter_observe(Instant::now());
            c.core.take_restore();
            let cguard = c.cursor.take();
            let orig = cguard.as_ref().map(CursorGuard::origin);
            (cguard, orig)
        })?;
        // Kursor tetap tersembunyi sampai warp selesai, lalu selalu dipulihkan.
        let result = match at {
            Some((x, y)) => cursor::warp_logical(x, y),
            None => origin.map_or(Ok(()), |(ox, oy)| cursor::warp_physical(ox, oy)),
        };
        drop(cursor);
        result
    }

    fn apply_warp(&mut self, x: i32, y: i32) -> io::Result<()> {
        let _ = ctx(|c| c.core.reset_pointer());
        cursor::warp_logical(x, y)
    }

    fn apply(&mut self, mode: CaptureMode, at: Option<(i32, i32)>) -> io::Result<()> {
        match mode {
            CaptureMode::Suppress => self.enter_suppress(),
            CaptureMode::Observe => self.enter_observe(at),
        }
    }

    /// `WM_APP`: perintah `set_mode`/`warp` dan pemulihan kursor sesudah penurunan otomatis.
    fn on_wake(&mut self) {
        while let Ok(cmd) = self.cmds.try_recv() {
            match cmd {
                Cmd::SetMode { mode, at, ack } => {
                    let r = self.apply(mode, at);
                    let ok = r.is_ok();
                    let sent = ack.send(r).is_ok();
                    if mode == CaptureMode::Suppress && ok && !sent {
                        // Pemanggil sudah menyerah (timeout) padahal Suppress berhasil: gagal-terbuka.
                        let _ = self.enter_observe(None);
                    }
                }
                Cmd::Warp { x, y, ack } => {
                    let _ = ack.send(self.apply_warp(x, y));
                }
            }
        }
        if ctx(|c| c.core.take_restore()).unwrap_or(false) {
            let _ = self.enter_observe(None);
        }
    }

    /// `WM_TIMER`. `false` = sumber berhenti (konsumen hilang atau hook tak bisa dipasang ulang).
    fn on_tick(&mut self) -> bool {
        self.on_wake();
        while let Ok(m) = self.mon_rx.try_recv() {
            let _ = ctx(|c| c.core.set_monitors(m));
        }
        let now = Instant::now();
        let Ok((gone, anchor)) = ctx(|c| {
            c.core.tick(now);
            (c.core.consumer_gone(), c.core.suppress_anchor())
        }) else {
            return true;
        };
        if gone {
            return false;
        }
        if let Some(at) = anchor {
            if cursor::position_physical().ok() != Some(at) {
                let _ = ctx(|c| c.core.demote(Demote::Watchdog, now));
            }
        }
        if ctx(|c| c.core.take_restore()).unwrap_or(false) {
            let _ = self.enter_observe(None);
        }
        if now.saturating_duration_since(self.last_slow) >= SLOW_CHECK {
            self.last_slow = now;
            if cursor::is_hidden()
                && !self.cursor_watch.can_hide()
                && ctx(|c| c.core.demote(Demote::Watchdog, now)).unwrap_or(false)
            {
                let _ = self.enter_observe(None);
            }
            cursor::retry_restore();
            return self.check_hooks(now);
        }
        true
    }

    /// Periksa apakah jendela depan berjalan dengan integritas lebih tinggi (UIPI memblokir hook LL).
    fn foreground_is_elevated() -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return false;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, &mut pid) };
        permissions::is_pid_higher_integrity(pid)
    }

    /// Hook dicopot sistem tanpa kabar: input terjadi tetapi callback tak terpanggil.
    fn check_hooks(&mut self, now: Instant) -> bool {
        let Some(input) = last_input_tick() else {
            return true;
        };
        let stalled = ctx(|c| hook_stalled(input, c.last_hook)).unwrap_or(false);
        if !stalled {
            return true;
        }
        if ctx(|c| c.core.demote(Demote::TapTimeout, now)).unwrap_or(false) {
            let _ = self.enter_observe(None);
        }
        if Self::foreground_is_elevated() {
            let _ = ctx(|c| c.last_hook = input);
            return true;
        }
        self.hooks = None; // lepas yang lama (jika masih ada) sebelum memasang ulang
        match Hooks::install() {
            Ok(h) => {
                self.hooks = Some(h);
                let mask = held_mods_mask();
                let _ = ctx(|c| {
                    c.last_hook = input;
                    c.core.seed_mods(mask);
                    c.core.reset_pointer();
                });
                true
            }
            Err(_) => {
                let _ = ctx(|c| c.core.stopped(StopReason::Fatal, now));
                false
            }
        }
    }
}

/// Hold the registration until PostThreadMessageW returns. A thread ID
/// can be reused as soon as the thread exits, including on a hook failure.
#[derive(Default)]
struct PumpSignal {
    id: Mutex<Option<u32>>,
    stopped: AtomicBool,
}

impl PumpSignal {
    fn wake(&self) {
        let registered = lock(&self.id);
        if let Some(tid) = *registered {
            // SAFETY: the pump clears this registration before exiting.
            // There is no pointer payload. A full queue is already awake.
            unsafe { PostThreadMessageW(tid, WM_APP, 0, 0) };
        }
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.wake();
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

struct Done<'a>(&'a PumpSignal);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Release);
        *lock(&self.0.id) = None;
    }
}

fn run(
    state: Arc<Mutex<ChordState>>,
    tx: SyncSender<Captured>,
    cmds: Receiver<Cmd>,
    ready: mpsc::Sender<io::Result<()>>,
    signal: Arc<PumpSignal>,
) {
    let _done = Done(&signal);
    let cursor_watch = cursor::ExitWatch::start();
    // SAFETY: panggilan Win32 tanpa penunjuk (kecuali `msg` lokal valid).
    let tid = unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut msg: MSG = zeroed();
        PeekMessageW(&mut msg, null_mut(), WM_USER, WM_USER, PM_NOREMOVE); // buat antrean pesan
        GetCurrentThreadId()
    };
    let now = Instant::now();
    let mut core = Core::new(tx, state, now);
    core.set_monitors(monitors::physical().unwrap_or_default());
    core.seed_mods(held_mods_mask());
    let _raw = RawInputSink::install(false);
    if _raw.is_some() {
        core.set_raw_input(true);
    }
    CTX.with(|c| {
        *c.borrow_mut() = Some(Ctx {
            core,
            tid,
            last_hook: last_input_tick().unwrap_or(0),
            cursor: None,
        });
    });
    let hooks = match Hooks::install() {
        Ok(h) => h,
        Err(e) => {
            CTX.with(|c| c.borrow_mut().take());
            let _ = ready.send(Err(e));
            return;
        }
    };
    let (mon_watcher, mon_rx) = MonWatcher::start();
    let mut engine = Engine {
        hooks: Some(hooks),
        cursor_watch,
        cmds,
        mon_rx,
        last_slow: now,
    };
    // SAFETY: timer utas (tanpa jendela) menghasilkan `WM_TIMER` di antrean utas ini.
    let timer = unsafe { SetTimer(null_mut(), 0, TICK_MS, None) };
    if timer == 0 {
        let error = io::Error::last_os_error();
        engine.hooks = None;
        CTX.with(|c| c.borrow_mut().take());
        let _ = ready.send(Err(error));
        return;
    }
    *lock(&signal.id) = Some(tid);
    if ready.send(Ok(())).is_err() {
        signal.stop();
    }
    let mut lost = false;
    while !signal.stopped() {
        // SAFETY: `msg` valid; `GetMessageW` juga menjalankan callback hook utas ini.
        let mut msg: MSG = unsafe { zeroed() };
        let r = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if r == 0 || signal.stopped() {
            break;
        }
        if r < 0 {
            let _ = ctx(|c| c.core.stopped(StopReason::Fatal, Instant::now()));
            lost = true;
            break;
        }
        if !msg.hwnd.is_null() {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            continue;
        }
        match msg.message {
            WM_APP => engine.on_wake(),
            WM_TIMER if !engine.on_tick() => {
                lost = true;
                break;
            }
            _ => {}
        }
    }
    if timer != 0 {
        // SAFETY: id timer dari `SetTimer` di atas.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(null_mut(), timer) };
    }
    // Never wait for the monitor watcher with input hooks still installed.
    engine.hooks = None;
    let _ = engine.enter_observe(None);
    drop(_raw);
    drop(mon_watcher);
    // `Stopped` tidak boleh hilang: beri antrean sedikit waktu mengosong (maks ~1 s).
    if lost {
        for _ in 0..20 {
            let busy = ctx(|c| {
                c.core.tick(Instant::now());
                c.core.pending() && !c.core.consumer_gone()
            })
            .unwrap_or(false);
            if !busy {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    CTX.with(|c| c.borrow_mut().take());
}

// ------------------------------------------------------------ Source / Control

pub struct Source {
    _private: (),
}

impl Source {
    /// KONSTRUKTOR BEKU. Tidak memasang hook (itu terjadi di `start`).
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
        cursor::recover_interrupted();
        let state = Arc::new(Mutex::new(ChordState::default()));
        let signal = Arc::new(PumpSignal::default());
        let (ready_tx, ready_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (t_state, t_signal) = (Arc::clone(&state), Arc::clone(&signal));
        // Windows removes a low-level hook that answers too slowly.
        let handle = tetituts::priority::spawn("tetituts-capture", move || {
            run(t_state, events, cmd_rx, ready_tx, t_signal)
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Box::new(Control {
                state,
                cmds: Mutex::new(cmd_tx),
                thread: Mutex::new(Some(handle)),
                signal,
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

/// Satu `Control` per `start`: chord awal `Chord::default()` dan watchdog `None`.
pub struct Control {
    state: Arc<Mutex<ChordState>>,
    cmds: Mutex<mpsc::Sender<Cmd>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    signal: Arc<PumpSignal>,
}

impl Control {
    fn shutdown(&self) {
        self.signal.stop();
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
        }
        cursor::retry_restore();
    }

    fn command(&self, mode: CaptureMode, at: Option<(i32, i32)>) -> io::Result<()> {
        // Utas sudah berhenti: input lokal sudah dipulihkan. Bila perlu, warp langsung.
        let gone = || match mode {
            CaptureMode::Observe => at.map_or(Ok(()), |(x, y)| cursor::warp_logical(x, y)),
            CaptureMode::Suppress => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Input capture has stopped",
            )),
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.signal.stopped()
            || lock(&self.cmds)
                .send(Cmd::SetMode {
                    mode,
                    at,
                    ack: ack_tx,
                })
                .is_err()
        {
            return gone();
        }
        self.signal.wake();
        match ack_rx.recv_timeout(ACK_TIMEOUT) {
            Ok(r) => r,
            Err(RecvTimeoutError::Disconnected) => gone(),
            Err(RecvTimeoutError::Timeout) => {
                if mode == CaptureMode::Suppress {
                    // Jawaban bisa tiba sesudah kita menyerah: antrekan Observe tanpa menunggu.
                    let (ack, _) = mpsc::channel();
                    let _ = lock(&self.cmds).send(Cmd::SetMode {
                        mode: CaptureMode::Observe,
                        at: None,
                        ack,
                    });
                    self.signal.wake();
                }
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The capture thread did not respond to set_mode",
                ))
            }
        }
    }

    fn warp_cmd(&self, x: i32, y: i32) -> io::Result<()> {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.signal.stopped()
            || lock(&self.cmds)
                .send(Cmd::Warp { x, y, ack: ack_tx })
                .is_err()
        {
            return cursor::warp_logical(x, y);
        }
        self.signal.wake();
        match ack_rx.recv_timeout(ACK_TIMEOUT) {
            Ok(r) => r,
            Err(RecvTimeoutError::Disconnected) => cursor::warp_logical(x, y),
            Err(RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The capture thread did not respond to warp",
            )),
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl CaptureControl for Control {
    fn suppress_started_at(&self) -> Option<Instant> {
        let start = lock(&self.state).suppress_since;
        if self.signal.stopped() {
            None
        } else {
            start
        }
    }

    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        self.command(mode, None)
    }

    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        Ok(()) // backend bukan barriers (K-3): tanpa efek
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        if activation.is_some() {
            return Ok(()); // tanpa aktivasi di backend ini: pelepasan lama diabaikan
        }
        self.command(CaptureMode::Observe, at)
    }

    fn warp(&self, x: i32, y: i32) -> io::Result<()> {
        self.warp_cmd(x, y)
    }

    fn any_held(&self) -> io::Result<bool> {
        Ok(physical_held())
    }

    fn set_hide_cursor(&self, on: bool) {
        lock(&self.state).shared = on; // saklar mode pointer bersama (lihat dokumentasi modul)
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        lock(&self.state).settings.set_chord(chord)
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        lock(&self.state).settings.set_watchdog(max)
    }

    fn stop(self: Box<Self>) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_survives_a_missed_wake_and_retires_the_message_queue() {
        // Exercise only a disposable thread's message queue. No input hooks,
        // pointer changes or interaction with another application.
        let signal = Arc::new(PumpSignal::default());
        let worker = signal.clone();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _done = Done(&worker);
            let mut msg: MSG = unsafe { zeroed() };
            unsafe { PeekMessageW(&mut msg, null_mut(), WM_USER, WM_USER, PM_NOREMOVE) };
            *lock(&worker.id) = Some(unsafe { GetCurrentThreadId() });
            tx.send(()).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            while unsafe { PeekMessageW(&mut msg, null_mut(), WM_APP, WM_APP, PM_NOREMOVE) } == 0 {
                assert!(Instant::now() < until, "pump did not wake");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(worker.stopped());
        });
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        signal.stop();
        thread.join().unwrap();
        assert!(lock(&signal.id).is_none());
        signal.stop();
        let no_queue = PumpSignal::default();
        no_queue.stop();
        assert!(no_queue.stopped());
    }
}
