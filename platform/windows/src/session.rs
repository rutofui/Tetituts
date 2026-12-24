//! Pantau kunci/buka layar dan tidur/bangun (WTS, daya).
//!
//! KONSTRUKTOR BEKU: `session::Watch::new() -> io::Result<Watch>` (impl `SessionWatch`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Mekanisme (kecocokan-port.md 3.3, kolom win): `Watch::watch` memulai satu utas yang memiliki
//! jendela tersembunyi tingkat-atas (siaran daya tidak sampai ke jendela message-only) dan pompa
//! pesan. `WTSRegisterSessionNotification(NOTIFY_FOR_THIS_SESSION)` -> `WM_WTSSESSION_CHANGE`
//! (kunci/buka, sambung/putus konsol), `WM_POWERBROADCAST` (suspend/resume). Keadaan awal diperiksa
//! lewat desktop input: gagal dibuka atau bukan "Default" = terkunci. Utas berhenti bersih saat
//! `Watch` di-drop (`WM_CLOSE` -> `DestroyWindow` -> `PostQuitMessage`) atau saat `send` gagal.
//!
//! Semua keputusan ada di fungsi/tipe murni (`wts_action`, `power_signal`, `desktop_is_default`,
//! `Tracker`) yang dites di host; FFI ada di submodul `sys` (hanya Windows).
//!
//! Gerbang `lib.rs` yang dibutuhkan agar tes murni jalan di host:
//! `#[cfg(any(windows, test))] pub mod session;` (bagian FFI sudah `cfg(windows)` di dalam berkas).
//! Layar mati TANPA kunci/tidur BUKAN event (kecocokan-port.md T-14): tidak ada pendaftaran
//! `GUID_CONSOLE_DISPLAY_STATE`, dan `PBT_POWERSETTINGCHANGE` tidak menghasilkan `SessionEvent`
//! (engine memperlakukan `WillSleep` sebagai kunci; layar mati karena idle akan menolak kendali).
//! `WillSleep`/`DidWake` hanya dari `PBT_APMSUSPEND`/`PBT_APMRESUME*`. Pada mesin Modern Standby,
//! apakah `PBT_APMSUSPEND` terkirim HARUS dibuktikan di GF-WIN.8.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::{SessionEvent, SessionWatch};

// Nilai Win32 (stabil, terdokumentasi); dipakai agar fungsi murni tidak bergantung windows-sys.
const WTS_CONSOLE_CONNECT: usize = 1;
const WTS_CONSOLE_DISCONNECT: usize = 2;
const WTS_REMOTE_CONNECT: usize = 3;
const WTS_REMOTE_DISCONNECT: usize = 4;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const PBT_APMSUSPEND: usize = 4;
const PBT_APMRESUMESUSPEND: usize = 7;
const PBT_APMRESUMEAUTOMATIC: usize = 18;

/// Sinyal mentah yang sudah dinormalkan dari pesan Win32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signal {
    Lock,
    Unlock,
    Suspend,
    /// `PBT_APMRESUMEAUTOMATIC`: selalu dikirim setelah bangun.
    Resume,
    /// `PBT_APMRESUMESUSPEND`: hanya setelah ada input pengguna; duplikat dari `Resume`.
    ResumeSuspend,
}

/// Hasil pemetaan `WM_WTSSESSION_CHANGE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WtsAction {
    Signal(Signal),
    /// Sambung ulang: sesi mungkin masih terkunci; periksa desktop input.
    Probe,
}

fn wts_action(code: usize) -> Option<WtsAction> {
    match code {
        WTS_SESSION_LOCK => Some(WtsAction::Signal(Signal::Lock)),
        WTS_SESSION_UNLOCK => Some(WtsAction::Signal(Signal::Unlock)),
        // pergantian pengguna: sesi ini tidak lagi memegang input/layar
        WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => Some(WtsAction::Signal(Signal::Lock)),
        WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => Some(WtsAction::Probe),
        _ => None,
    }
}

fn power_signal(code: usize) -> Option<Signal> {
    match code {
        PBT_APMSUSPEND => Some(Signal::Suspend),
        PBT_APMRESUMEAUTOMATIC => Some(Signal::Resume),
        PBT_APMRESUMESUSPEND => Some(Signal::ResumeSuspend),
        _ => None,
    }
}

/// Nama desktop input (UTF-16, boleh ber-NUL di ujung) -> apakah itu "Default" (layar kerja).
fn desktop_is_default(name: &[u16]) -> bool {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("Default")
}

/// `None` = `OpenInputDesktop`/nama gagal -> terkunci (desktop aman/UAC/layar kunci).
fn locked_from_desktop(name: Option<&[u16]>) -> bool {
    !name.is_some_and(desktop_is_default)
}

fn lock_signal(locked: bool) -> Signal {
    if locked {
        Signal::Lock
    } else {
        Signal::Unlock
    }
}

/// Menggabungkan sinyal menjadi `SessionEvent` tanpa ganda: `Locked` hanya pada transisi
/// terbuka -> terkunci (dan sebaliknya), `WillSleep`/`DidWake` hanya berpasangan.
#[derive(Debug, Default)]
struct Tracker {
    locked: bool,
    asleep: bool,
}

impl Tracker {
    fn apply(&mut self, s: Signal) -> Option<SessionEvent> {
        match s {
            Signal::Lock if !self.locked => {
                self.locked = true;
                Some(SessionEvent::Locked)
            }
            Signal::Unlock if self.locked => {
                self.locked = false;
                Some(SessionEvent::Unlocked)
            }
            Signal::Suspend if !self.asleep => {
                self.asleep = true;
                Some(SessionEvent::WillSleep)
            }
            Signal::Resume => {
                self.asleep = false;
                Some(SessionEvent::DidWake)
            }
            Signal::ResumeSuspend if self.asleep => {
                self.asleep = false;
                Some(SessionEvent::DidWake)
            }
            _ => None,
        }
    }
}

#[cfg(windows)]
struct SessionEntry {
    shared: std::sync::Arc<sys::Shared>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
pub struct Watch {
    shared: std::sync::Mutex<Vec<SessionEntry>>,
}

#[cfg(windows)]
impl Watch {
    pub fn new() -> io::Result<Watch> {
        Ok(Watch {
            shared: std::sync::Mutex::new(Vec::new()),
        })
    }
}

#[cfg(windows)]
impl SessionWatch for Watch {
    fn watch(&self, events: Sender<SessionEvent>) {
        let shared = std::sync::Arc::new(sys::Shared::default());
        let t = shared.clone();
        if let Ok(handle) = std::thread::Builder::new()
            .name("session-watch".into())
            .spawn(move || sys::run(events, t))
        {
            self.shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(SessionEntry {
                    shared,
                    handle: Some(handle),
                });
        }
    }
}

#[cfg(windows)]
impl Drop for Watch {
    fn drop(&mut self) {
        let mut entries = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        for entry in entries.iter() {
            entry.shared.stop();
        }
        for entry in entries.iter_mut() {
            if let Some(h) = entry.handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, UOI_NAME,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW,
        TranslateMessage, GWLP_USERDATA, MSG, WM_CLOSE, WM_DESTROY, WM_POWERBROADCAST,
        WM_WTSSESSION_CHANGE, WNDCLASSW,
    };

    const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

    /// Dibagi antara `Watch` (pemilik) dan utas jendela.
    #[derive(Default)]
    pub struct Shared {
        hwnd: AtomicUsize,
        stop: AtomicBool,
    }

    impl Shared {
        pub fn stop(&self) {
            self.stop.store(true, Ordering::SeqCst);
            let h = self.hwnd.load(Ordering::SeqCst);
            if h != 0 {
                // Aman dari utas mana pun; bila jendela sudah hilang, panggilan gagal tanpa efek.
                unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) };
            }
        }
    }

    struct State {
        tx: Sender<SessionEvent>,
        tracker: Tracker,
        registered: bool,
        shared: Arc<Shared>,
    }

    impl State {
        /// `false` = penerima hilang; jendela harus ditutup.
        fn feed(&mut self, s: Signal) -> bool {
            match self.tracker.apply(s) {
                Some(ev) => self.tx.send(ev).is_ok(),
                None => true,
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Terkunci bila desktop input tak bisa dibuka atau bukan "Default".
    fn input_locked() -> bool {
        unsafe {
            let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
            if desk.is_null() {
                return locked_from_desktop(None);
            }
            let mut buf = [0u16; 128];
            let mut needed = 0u32;
            let ok = GetUserObjectInformationW(
                desk,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(&buf) as u32,
                &mut needed,
            );
            CloseDesktop(desk);
            locked_from_desktop((ok != 0).then_some(&buf[..]))
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        match msg {
            WM_WTSSESSION_CHANGE if !state.is_null() => {
                let sig = match wts_action(wp) {
                    Some(WtsAction::Signal(s)) => Some(s),
                    Some(WtsAction::Probe) => Some(lock_signal(input_locked())),
                    None => None,
                };
                if let Some(s) = sig {
                    if s == Signal::Unlock {
                        crate::cursor::retry_restore();
                    }
                    if !(*state).feed(s) {
                        DestroyWindow(hwnd);
                    }
                }
                0
            }
            WM_POWERBROADCAST if !state.is_null() => {
                if let Some(s) = power_signal(wp) {
                    if !(*state).feed(s) {
                        DestroyWindow(hwnd);
                    }
                }
                1 // TRUE: izinkan
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                if !state.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let s = &mut *state;
                    s.shared.hwnd.store(0, Ordering::SeqCst);
                    if s.registered {
                        s.registered = false;
                        WTSUnRegisterSessionNotification(hwnd);
                    }
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    pub fn run(tx: Sender<SessionEvent>, shared: Arc<Shared>) {
        unsafe {
            let hinst = GetModuleHandleW(null());
            let class = wide("TetitutsSessionWatch");
            {
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wndproc),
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
                    return;
                }
            }
            // Tingkat-atas tak terlihat (bukan HWND_MESSAGE): hanya ini yang menerima siaran daya.
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                return;
            }
            let locked = input_locked();
            let mut state = Box::new(State {
                tx,
                tracker: Tracker::default(),
                registered: false,
                shared: Arc::clone(&shared),
            });
            let alive = !locked || state.feed(Signal::Lock);
            // Ownership stays on this thread. The callback borrows through the
            // raw pointer until WM_DESTROY detaches it, including early WM_QUIT.
            let state = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != state as isize {
                DestroyWindow(hwnd);
                drop(Box::from_raw(state));
                return;
            }
            shared.hwnd.store(hwnd as usize, Ordering::SeqCst);
            let registered = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0;
            (*state).registered = registered;
            if !alive || shared.stop.load(Ordering::SeqCst) {
                DestroyWindow(hwnd);
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if shared.hwnd.swap(0, Ordering::SeqCst) != 0 {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if (*state).registered {
                    WTSUnRegisterSessionNotification(hwnd);
                }
                DestroyWindow(hwnd);
            }
            drop(Box::from_raw(state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn wts_codes_map() {
        assert_eq!(wts_action(7), Some(WtsAction::Signal(Signal::Lock)));
        assert_eq!(wts_action(8), Some(WtsAction::Signal(Signal::Unlock)));
        assert_eq!(wts_action(2), Some(WtsAction::Signal(Signal::Lock)));
        assert_eq!(wts_action(4), Some(WtsAction::Signal(Signal::Lock)));
        assert_eq!(wts_action(1), Some(WtsAction::Probe));
        assert_eq!(wts_action(3), Some(WtsAction::Probe));
        assert_eq!(wts_action(5), None); // WTS_SESSION_LOGON
        assert_eq!(wts_action(0), None);
    }

    #[test]
    fn power_codes_map() {
        assert_eq!(power_signal(4), Some(Signal::Suspend));
        assert_eq!(power_signal(18), Some(Signal::Resume));
        assert_eq!(power_signal(7), Some(Signal::ResumeSuspend));
        assert_eq!(power_signal(0x0A), None); // PBT_APMPOWERSTATUSCHANGE
    }

    /// notifikasi display-state (`PBT_POWERSETTINGCHANGE`, 0x8013) bukan sinyal apa pun,
    /// sehingga tidak pernah menjadi `SessionEvent` (layar mati tanpa kunci bukan event).
    #[test]
    fn display_state_notification_is_not_an_event() {
        const PBT_POWERSETTINGCHANGE: usize = 0x8013;
        assert_eq!(power_signal(PBT_POWERSETTINGCHANGE), None);
        // WillSleep tetap hanya dari suspend sungguhan
        let mut t = Tracker::default();
        assert_eq!(power_signal(PBT_APMSUSPEND), Some(Signal::Suspend));
        assert_eq!(t.apply(Signal::Suspend), Some(SessionEvent::WillSleep));
        assert_eq!(t.apply(Signal::Resume), Some(SessionEvent::DidWake));
    }

    #[test]
    fn desktop_probe() {
        assert!(desktop_is_default(&w("Default")));
        assert!(desktop_is_default(&w("default")));
        let mut nul = w("Default");
        nul.extend([0, 0x41]);
        assert!(desktop_is_default(&nul));
        assert!(!desktop_is_default(&w("Winlogon")));
        assert!(!desktop_is_default(&[]));
        assert!(locked_from_desktop(None));
        assert!(locked_from_desktop(Some(&w("Winlogon"))));
        assert!(!locked_from_desktop(Some(&w("Default"))));
        assert_eq!(lock_signal(true), Signal::Lock);
        assert_eq!(lock_signal(false), Signal::Unlock);
    }

    #[test]
    fn tracker_dedups_lock_and_pairs_sleep() {
        let mut t = Tracker::default();
        assert_eq!(t.apply(Signal::Unlock), None);
        assert_eq!(t.apply(Signal::Lock), Some(SessionEvent::Locked));
        assert_eq!(t.apply(Signal::Lock), None);
        assert_eq!(t.apply(Signal::Unlock), Some(SessionEvent::Unlocked));
        assert_eq!(t.apply(Signal::Suspend), Some(SessionEvent::WillSleep));
        assert_eq!(t.apply(Signal::Suspend), None);
        assert_eq!(t.apply(Signal::Resume), Some(SessionEvent::DidWake));
        assert_eq!(t.apply(Signal::ResumeSuspend), None);
        // bangun yang hanya dikirim sebagai ResumeSuspend tetap terlapor
        assert_eq!(t.apply(Signal::Suspend), Some(SessionEvent::WillSleep));
        assert_eq!(t.apply(Signal::ResumeSuspend), Some(SessionEvent::DidWake));
        assert_eq!(t.apply(Signal::ResumeSuspend), None);
    }
}
