//! Capture hook tingkat rendah (WH_KEYBOARD_LL/WH_MOUSE_LL) sebagai `InputSource` (K-3, U-3, D-20).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `capture::Source::new() -> io::Result<Source>` (impl `InputSource`; `start` → `Box<capture::Control>`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Berkas ini hanya lapisan FFI tipis. Semua keputusan (terjemahan event, mode `Observe`/`Suppress`,
//! delta, chord, watchdog, antrean, deteksi hook dicopot) ada di `chord_state.rs` (murni, dites di host).
//!
//! Perilaku (belum dijalankan di Windows nyata; butir GF-WIN.2/.4/.8):
//! - Satu utas `tetituts-capture` memasang KEDUA hook secara permanen dan memompa pesan dengan
//!   `GetMessageW`; `stop()` memposting `WM_QUIT` ke utas itu lalu join. Callback hanya menerjemahkan,
//!   memutuskan lewat `Core`, `try_send`, dan kembali (batas `LowLevelHooksTimeout`); kerja lain
//!   (kursor, perintah mode, pemeriksaan berkala) berjalan di pompa pesan lewat `WM_APP`/`WM_TIMER`.
//! - `Observe`: semua event diteruskan (`CallNextHookEx`); posisi/tombol/roda dilaporkan, tuts tidak.
//! - `Suppress`: event non-`TAG` ditelan (nilai kembali 1). Kursor dijangkarkan di pusat monitor di
//!   bawah kursor (`SetCursorPos`) dan disembunyikan; delta = `pt` hook - jangkar, karena event gerak
//!   ditelan sehingga kursor tidak pernah bergerak [?]. Bila gerak menyimpang, kursor diatur ulang ke
//!   jangkar pada tick berikutnya (25 ms). Ini delta BERAKSELERASI (Raw Input tak dipakai: butuh fitur
//!   `windows-sys` `Win32_UI_Input` yang belum dideklarasikan); selisih T-3 diterima.
//! - Event hasil injeksi sendiri (`dwExtraInfo == inject::TAG`) selalu lolos dan tak dilaporkan.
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
use crate::{cursor, inject, monitors};
use cursor::CursorGuard;
use std::cell::RefCell;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, SourceCaps, StopReason,
};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_APP, WM_QUIT, WM_TIMER, WM_USER,
};

// Konstanta murni di chord_state.rs dikunci ke nilai windows-sys (gagal kompilasi bila berbeda).
const _: () = {
    use windows_sys::Win32::UI::WindowsAndMessaging as w;
    assert!(chord_state::LLKHF_EXTENDED == w::LLKHF_EXTENDED);
    assert!(chord_state::LLKHF_UP == w::LLKHF_UP);
    assert!(chord_state::WM_MOUSEMOVE == w::WM_MOUSEMOVE);
    assert!(chord_state::WM_LBUTTONDOWN == w::WM_LBUTTONDOWN);
    assert!(chord_state::WM_LBUTTONUP == w::WM_LBUTTONUP);
    assert!(chord_state::WM_RBUTTONDOWN == w::WM_RBUTTONDOWN);
    assert!(chord_state::WM_RBUTTONUP == w::WM_RBUTTONUP);
    assert!(chord_state::WM_MBUTTONDOWN == w::WM_MBUTTONDOWN);
    assert!(chord_state::WM_MBUTTONUP == w::WM_MBUTTONUP);
    assert!(chord_state::WM_MOUSEWHEEL == w::WM_MOUSEWHEEL);
    assert!(chord_state::WM_MOUSEHWHEEL == w::WM_MOUSEHWHEEL);
};

const HC_ACTION: i32 = 0;
/// Periode tick utas capture (pengosongan antrean, watchdog, jangkar kursor).
const TICK_MS: u32 = 25;
const SLOW_CHECK: Duration = Duration::from_millis(250);
const MONITOR_REFRESH: Duration = Duration::from_secs(1);
/// Batas tunggu jawaban utas capture untuk `set_mode`.
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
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

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION && lparam != 0 {
        // SAFETY: untuk `HC_ACTION` lparam menunjuk `KBDLLHOOKSTRUCT` valid selama callback.
        let h = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let ev = translate_key(h.scanCode, h.flags, h.dwExtraInfo, inject::TAG);
        if decide(h.time, |core| core.key(ev, Instant::now())) {
            return 1;
        }
    }
    // SAFETY: meneruskan argumen hook apa adanya.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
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

struct Cmd {
    mode: CaptureMode,
    at: Option<(i32, i32)>,
    ack: mpsc::Sender<io::Result<()>>,
}

struct Engine {
    hooks: Option<Hooks>,
    cmds: Receiver<Cmd>,
    last_slow: Instant,
    last_monitors: Instant,
}

impl Engine {
    fn enter_suppress(&mut self) -> io::Result<()> {
        if ctx(|c| c.core.mode())? == CaptureMode::Suppress {
            return Ok(());
        }
        let monitors = monitors::physical().unwrap_or_default();
        let pos = cursor::position_physical()?;
        let mut anchor = center_of(&monitors, pos).unwrap_or(pos);
        let mut guard = CursorGuard::freeze()?;
        let _ = guard.hide(); // kosmetik (R-8): kegagalan menyembunyikan tidak fatal
        if cursor::warp_physical(anchor.0, anchor.1).is_err() {
            anchor = pos; // tak bisa memindah: jangkar di tempat sekarang
        }
        let mask = held_mods_mask();
        ctx(|c| {
            if !monitors.is_empty() {
                c.core.set_monitors(monitors);
            }
            c.core.seed_mods(mask);
            c.core.enter_suppress(Instant::now(), anchor);
            c.cursor = Some(guard);
        })
    }

    fn enter_observe(&mut self, at: Option<(i32, i32)>) -> io::Result<()> {
        let cursor = ctx(|c| {
            c.core.enter_observe(Instant::now());
            c.core.take_restore();
            c.cursor.take()
        })?;
        // Kursor tetap tersembunyi sampai warp selesai, lalu selalu dipulihkan.
        let result = at.map_or(Ok(()), |(x, y)| cursor::warp_logical(x, y));
        drop(cursor);
        result
    }

    fn apply(&mut self, mode: CaptureMode, at: Option<(i32, i32)>) -> io::Result<()> {
        match mode {
            CaptureMode::Suppress => self.enter_suppress(),
            CaptureMode::Observe => self.enter_observe(at),
        }
    }

    /// `WM_APP`: perintah `set_mode` dan pemulihan kursor sesudah penurunan otomatis.
    fn on_wake(&mut self) {
        while let Ok(Cmd { mode, at, ack }) = self.cmds.try_recv() {
            let r = self.apply(mode, at);
            let ok = r.is_ok();
            let sent = ack.send(r).is_ok();
            if mode == CaptureMode::Suppress && ok && !sent {
                // Pemanggil sudah menyerah (timeout) padahal Suppress berhasil: gagal-terbuka (D-20).
                let _ = self.enter_observe(None);
            }
        }
        let _ = ctx(|c| {
            if c.core.take_restore() {
                c.cursor.take();
            }
        });
    }

    /// `WM_TIMER`. `false` = sumber berhenti (konsumen hilang atau hook tak bisa dipasang ulang).
    fn on_tick(&mut self) -> bool {
        let now = Instant::now();
        let Ok((gone, drift)) = ctx(|c| {
            c.core.tick(now);
            if c.core.take_restore() {
                c.cursor.take();
            }
            (c.core.consumer_gone(), c.core.take_drift())
        }) else {
            return true;
        };
        if gone {
            return false;
        }
        if let Some((x, y)) = drift {
            let _ = cursor::warp_physical(x, y); // atur ulang ke jangkar; kosmetik bila gagal
        }
        if now.saturating_duration_since(self.last_monitors) >= MONITOR_REFRESH {
            self.last_monitors = now;
            if let Ok(m) = monitors::physical() {
                let _ = ctx(|c| c.core.set_monitors(m));
            }
        }
        if now.saturating_duration_since(self.last_slow) >= SLOW_CHECK {
            self.last_slow = now;
            return self.check_hooks(now);
        }
        true
    }

    /// Hook dicopot sistem tanpa kabar (T-7): input terjadi tetapi callback tak terpanggil.
    ///
    /// BATAS YANG DIKETAHUI (GF-WIN.2/.4, belum diuji di Windows nyata): hook LL proses integritas
    /// Medium TIDAK menerima input saat jendela depan ber-elevasi (UIPI), dan input pena/sentuh
    /// memperbarui `GetLastInputInfo` tanpa lewat hook LL mouse. Keduanya tampak seperti "hook
    /// dicopot" di sini, sehingga terjadi `ForceLocal(TapTimeout)` + pasang ulang (tidak merusak,
    /// tetapi Suppress berhenti sendiri). Sengaja tidak dibedakan: itu butuh `GetForegroundWindow` +
    /// pembacaan integritas proses (token), tidak murah dan tak dapat dites murni.
    fn check_hooks(&mut self, now: Instant) -> bool {
        let Some(input) = last_input_tick() else {
            return true;
        };
        let stalled = ctx(|c| hook_stalled(input, c.last_hook)).unwrap_or(false);
        if !stalled {
            return true;
        }
        let _ = ctx(|c| {
            c.core.demote(Demote::TapTimeout, now);
            c.core.take_restore();
            c.cursor.take();
        });
        self.hooks = None; // lepas yang lama (jika masih ada) sebelum memasang ulang
        match Hooks::install() {
            Ok(h) => {
                self.hooks = Some(h);
                let _ = ctx(|c| c.last_hook = input);
                true
            }
            Err(_) => {
                let _ = ctx(|c| c.core.stopped(StopReason::Fatal, now));
                false
            }
        }
    }
}

struct Done<'a>(&'a AtomicBool);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Tubuh utas capture. `ready` menerima id utas (untuk `PostThreadMessageW`) atau galat pemasangan.
fn run(
    state: Arc<Mutex<ChordState>>,
    tx: SyncSender<Captured>,
    cmds: Receiver<Cmd>,
    ready: mpsc::Sender<io::Result<u32>>,
    finished: Arc<AtomicBool>,
) {
    let _done = Done(&finished);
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
    let mut engine = Engine {
        hooks: Some(hooks),
        cmds,
        last_slow: now,
        last_monitors: now,
    };
    let _ = ready.send(Ok(tid));
    // SAFETY: timer utas (tanpa jendela) menghasilkan `WM_TIMER` di antrean utas ini.
    let timer = unsafe { SetTimer(null_mut(), 0, TICK_MS, None) };
    let mut lost = false;
    loop {
        // SAFETY: `msg` valid; `GetMessageW` juga menjalankan callback hook utas ini.
        let mut msg: MSG = unsafe { zeroed() };
        let r = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if r == 0 {
            break; // WM_QUIT dari `stop()`
        }
        if r < 0 {
            let _ = ctx(|c| c.core.stopped(StopReason::Fatal, Instant::now()));
            lost = true;
            break;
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
    // Input lokal kembali SEBELUM apa pun: hook dilepas, kursor dipulihkan.
    engine.hooks = None;
    let _ = ctx(|c| c.cursor.take());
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
    /// KONSTRUKTOR BEKU (K-8, WS-01). Tidak memasang hook (itu terjadi di `start`).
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
        cursor::restore_system_cursors(); // sesi sebelumnya bisa mati saat Suppress (kursor tersembunyi global)
        let state = Arc::new(Mutex::new(ChordState::default()));
        let finished = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (t_state, t_finished) = (Arc::clone(&state), Arc::clone(&finished));
        let handle = std::thread::Builder::new()
            .name("tetituts-capture".into())
            .spawn(move || run(t_state, events, cmd_rx, ready_tx, t_finished))?;
        match ready_rx.recv() {
            Ok(Ok(tid)) => Ok(Box::new(Control {
                state,
                cmds: Mutex::new(cmd_tx),
                thread: Mutex::new(Some(handle)),
                tid,
                finished,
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

/// Satu `Control` per `start`: chord awal `Chord::default()` dan watchdog `None`.
pub struct Control {
    state: Arc<Mutex<ChordState>>,
    cmds: Mutex<mpsc::Sender<Cmd>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    tid: u32,
    finished: Arc<AtomicBool>,
}

impl Control {
    fn wake(&self) {
        if !self.finished.load(Ordering::Acquire) {
            // SAFETY: tanpa penunjuk. // ponytail: id utas bisa dipakai ulang bila utas selesai tepat
            // di antara pemeriksaan dan pemanggilan ini; jendelanya mikrodetik, abaikan.
            unsafe { PostThreadMessageW(self.tid, WM_APP, 0, 0) };
        }
    }

    fn shutdown(&self) {
        if !self.finished.load(Ordering::Acquire) {
            // SAFETY: tanpa penunjuk.
            unsafe { PostThreadMessageW(self.tid, WM_QUIT, 0, 0) };
        }
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
        }
        cursor::restore_system_cursors(); // jaring pengaman setelah utas capture selesai
    }

    fn command(&self, mode: CaptureMode, at: Option<(i32, i32)>) -> io::Result<()> {
        // Utas sudah berhenti: input lokal sudah dipulihkan. Bila perlu, warp langsung.
        let gone = || match mode {
            CaptureMode::Observe => at.map_or(Ok(()), |(x, y)| cursor::warp_logical(x, y)),
            CaptureMode::Suppress => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "capture sudah berhenti",
            )),
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.finished.load(Ordering::Acquire)
            || lock(&self.cmds)
                .send(Cmd {
                    mode,
                    at,
                    ack: ack_tx,
                })
                .is_err()
        {
            return gone();
        }
        self.wake();
        match ack_rx.recv_timeout(ACK_TIMEOUT) {
            Ok(r) => r,
            Err(RecvTimeoutError::Disconnected) => gone(),
            Err(RecvTimeoutError::Timeout) => {
                if mode == CaptureMode::Suppress {
                    // Jawaban bisa tiba sesudah kita menyerah: antrekan Observe tanpa menunggu.
                    let (ack, _) = mpsc::channel();
                    let _ = lock(&self.cmds).send(Cmd {
                        mode: CaptureMode::Observe,
                        at: None,
                        ack,
                    });
                    self.wake();
                }
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "utas capture tidak menjawab set_mode",
                ))
            }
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
        cursor::warp_logical(x, y)
    }

    /// `GetAsyncKeyState` untuk VK 1..=254 (tuts dan tombol mouse), tanpa tuts kunci (Caps/Num/Scroll).
    fn any_held(&self) -> io::Result<bool> {
        Ok((1..=254_i32)
            .filter(|vk| !matches!(vk, 0x14 | 0x90 | 0x91))
            // SAFETY: tanpa penunjuk; bit tertinggi = sedang turun.
            .any(|vk| unsafe { GetAsyncKeyState(vk) } < 0))
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        lock(&self.state).set_chord(chord)
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        lock(&self.state).set_watchdog(max)
    }

    fn stop(self: Box<Self>) {
        self.shutdown();
    }
}
