//! Daftar monitor macOS (`MonitorProvider`) lewat CoreGraphics (tanpa NSScreen/thread utama).
//!
//! KONSTRUKTOR BEKU: `monitors::Provider::new() -> io::Result<Provider>` (impl `MonitorProvider`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! `monitors()`: tampilan AKTIF yang bukan cermin sekunder (`CGDisplayMirrorsDisplay == 0`);
//! `id` = `display::uuid_for` (UUID 36 huruf besar; tampilan tanpa UUID dilewati); `x,y,w,h` =
//! `CGDisplayBounds` (titik logis, koordinat global, asal = pojok kiri atas layar utama);
//! `scale_milli` = 1000 x lebar piksel / lebar titik mode tampilan (cadangan 1000, minimum 1000);
//! `primary` = `CGMainDisplayID`. Urutan resmi (provider satu-satunya sumber urutan):
//! utama dulu, lalu `(x, y, id)` ([`sort_monitors`]). Aman dari thread mana pun.
//!
//! `watch`: thread latar yang mengirim `()` saat daftar berubah. Dua pemicu:
//! 1. `CGDisplayRegisterReconfigurationCallback` (fase "begin" diabaikan). Header
//!    (`CGDisplayConfiguration.h`): callback dipanggil "when the app is listening for events, on the
//!    event processing thread" (runloop thread utama), atau dari dalam fungsi rekonfigurasi bila
//!    proses ini yang mengubah. Jadi hanya sampai bila runloop utama berputar (aplikasi desktop ya;
//!    tes dan proses tanpa runloop tidak). Callback hanya menaruh bendera + membangunkan thread.
//! 2. Polling cadangan tiap [`POLL`] yang membandingkan `monitors()` dengan terakhir kali.
//!
//! Setelah pemicu callback, thread menunggu tenang [`DEBOUNCE`] (kejadian beruntun digabung), lalu
//! hanya mengirim bila daftar benar-benar berbeda. Thread berhenti (dan mencabut callback) saat `send`
//! gagal atau `Provider` di-drop.

use crate::display;
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tetituts::ports::MonitorProvider;
use tetituts::proto::MonitorInfo;

/// Selang polling cadangan.
const POLL: Duration = Duration::from_secs(1);
/// Diam yang ditunggu setelah pemicu sebelum membandingkan daftar.
const DEBOUNCE: Duration = Duration::from_millis(250);

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type ReconfigCallback = extern "C" fn(display: u32, flags: u32, user_info: *mut c_void);
const K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG: u32 = 1;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayMirrorsDisplay(display: u32) -> u32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGDisplayCopyDisplayMode(display: u32) -> *mut c_void;
    fn CGDisplayModeGetWidth(mode: *mut c_void) -> usize;
    fn CGDisplayModeGetPixelWidth(mode: *mut c_void) -> usize;
    fn CGDisplayModeRelease(mode: *mut c_void);
    fn CGDisplayRegisterReconfigurationCallback(
        callback: ReconfigCallback,
        user_info: *mut c_void,
    ) -> i32;
    fn CGDisplayRemoveReconfigurationCallback(
        callback: ReconfigCallback,
        user_info: *mut c_void,
    ) -> i32;
}

fn active_displays() -> io::Result<Vec<u32>> {
    let mut count: u32 = 0;
    // SAFETY: `max` = 0 dan penampung null diizinkan; hanya mengisi `count`.
    let err = unsafe { CGGetActiveDisplayList(0, std::ptr::null_mut(), &mut count) };
    if err != 0 {
        return Err(io::Error::other(format!(
            "CGGetActiveDisplayList failed (code {err})"
        )));
    }
    let cap = count as usize + 8;
    let mut ids = vec![0u32; cap];
    let mut got: u32 = 0;
    // SAFETY: `ids` punya `cap` elemen; `got` diisi sistem.
    let err = unsafe { CGGetActiveDisplayList(cap as u32, ids.as_mut_ptr(), &mut got) };
    if err != 0 {
        return Err(io::Error::other(format!(
            "CGGetActiveDisplayList failed (code {err})"
        )));
    }
    ids.truncate(got as usize);
    Ok(ids)
}

/// `scale_milli` dari lebar piksel dan lebar titik (murni). Tak sah -> 1000; minimum 1000.
fn scale_milli(pixel_w: usize, point_w: usize) -> u32 {
    if pixel_w == 0 || point_w == 0 {
        return 1000;
    }
    let v = (pixel_w as u64 * 1000 + point_w as u64 / 2) / point_w as u64;
    (v.min(u32::MAX as u64) as u32).max(1000)
}

fn display_scale_milli(id: u32) -> u32 {
    // SAFETY: mengembalikan mode dengan +1 retain (aturan Copy) atau null.
    let mode = unsafe { CGDisplayCopyDisplayMode(id) };
    if mode.is_null() {
        return 1000;
    }
    // SAFETY: `mode` sah sampai `CGDisplayModeRelease` di bawah.
    let (px, pt) = unsafe {
        (
            CGDisplayModeGetPixelWidth(mode),
            CGDisplayModeGetWidth(mode),
        )
    };
    // SAFETY: `mode` milik kita (aturan Copy), dilepas tepat sekali.
    unsafe { CGDisplayModeRelease(mode) };
    scale_milli(px, pt)
}

/// Urutan resmi: utama dulu, lalu `(x, y, id)` (murni).
pub fn sort_monitors(list: &mut [MonitorInfo]) {
    list.sort_by(|a, b| {
        b.primary
            .cmp(&a.primary)
            .then(a.x.cmp(&b.x))
            .then(a.y.cmp(&b.y))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub(crate) fn snapshot() -> io::Result<Vec<MonitorInfo>> {
    let main = display::main_display();
    let mut out = Vec::new();
    for id in active_displays()? {
        // SAFETY: fungsi tanpa efek samping; id tak dikenal dikembalikan apa adanya.
        if unsafe { CGDisplayMirrorsDisplay(id) } != 0 {
            continue;
        }
        let Some(uuid) = display::uuid_for(id) else {
            continue;
        };
        // SAFETY: fungsi tanpa efek samping; id tak sah -> CGRectZero.
        let b = unsafe { CGDisplayBounds(id) };
        let (w, h) = (b.size.width.round(), b.size.height.round());
        if w < 1.0 || h < 1.0 {
            continue;
        }
        out.push(MonitorInfo {
            id: uuid,
            x: b.origin.x.round() as i32,
            y: b.origin.y.round() as i32,
            w: w as u32,
            h: h as u32,
            scale_milli: display_scale_milli(id),
            primary: id == main,
        });
    }
    sort_monitors(&mut out);
    Ok(out)
}

#[derive(Debug)]
pub struct Provider {
    ctl: Arc<Control>,
}

impl Provider {
    pub fn new() -> io::Result<Provider> {
        Ok(Provider {
            ctl: Arc::new(Control::default()),
        })
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.ctl
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stop = true;
        self.ctl.cv.notify_all();
    }
}

impl MonitorProvider for Provider {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        snapshot()
    }

    fn watch(&self, changed: Sender<()>) {
        let ctl = self.ctl.clone();
        let spawned = std::thread::Builder::new()
            .name("tetituts-monitors-watch".into())
            .spawn(move || {
                // Pendaftaran callback: `user_info` = pegangan Arc yang sengaja bocor (satu per
                // `watch`, ~64 byte): callback yang sedang berjalan di thread lain saat dicabut
                // tidak boleh menyentuh memori yang sudah dibebaskan.
                let user = Arc::into_raw(ctl.clone()) as *mut c_void;
                // SAFETY: `reconfig_callback` bertanda tangan sah dan `user` berlaku selamanya.
                let registered =
                    unsafe { CGDisplayRegisterReconfigurationCallback(reconfig_callback, user) }
                        == 0;
                run_watch(&ctl, snapshot_ok, &changed, POLL, DEBOUNCE);
                if registered {
                    // SAFETY: pasangan argumen sama dengan pendaftaran.
                    unsafe { CGDisplayRemoveReconfigurationCallback(reconfig_callback, user) };
                }
            });
        // Gagal membuat thread: tidak ada pemantauan (kemampuan kosong), bukan galat fatal.
        drop(spawned);
    }
}

/// `snapshot()` yang menelan galat (galat sementara = "tidak diketahui", bukan perubahan).
fn snapshot_ok() -> Option<Vec<MonitorInfo>> {
    snapshot().ok()
}

#[derive(Debug, Default)]
struct State {
    /// Callback rekonfigurasi (fase "selesai") masuk sejak terakhir diperiksa.
    triggered: bool,
    stop: bool,
}

#[derive(Debug, Default)]
struct Control {
    state: Mutex<State>,
    cv: Condvar,
    /// Thread pemantau sedang berjalan (untuk tes: bukti berhenti).
    alive: AtomicBool,
}

extern "C" fn reconfig_callback(_display: u32, flags: u32, user_info: *mut c_void) {
    if flags & K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG != 0 || user_info.is_null() {
        return;
    }
    // SAFETY: `user_info` berasal dari `Arc::into_raw` dan tidak pernah dibebaskan.
    let ctl = unsafe { &*(user_info as *const Control) };
    ctl.state
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .triggered = true;
    ctl.cv.notify_all();
}

/// Inti pemantau (bebas CoreGraphics agar bisa diuji): kembali bila `ctl.stop` atau `send` gagal.
fn run_watch(
    ctl: &Control,
    mut snap: impl FnMut() -> Option<Vec<MonitorInfo>>,
    changed: &Sender<()>,
    poll: Duration,
    debounce: Duration,
) {
    ctl.alive.store(true, Ordering::SeqCst);
    let mut last = snap();
    let mut st = ctl.state.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        if st.stop {
            break;
        }
        if !st.triggered {
            st = ctl
                .cv
                .wait_timeout(st, poll)
                .unwrap_or_else(|p| p.into_inner())
                .0;
            if st.stop {
                break;
            }
        }
        if st.triggered {
            // Gabungkan kejadian beruntun: tunggu sampai tenang selama `debounce`.
            loop {
                st.triggered = false;
                let deadline = Instant::now() + debounce;
                while !st.stop && !st.triggered {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    st = ctl
                        .cv
                        .wait_timeout(st, deadline - now)
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                }
                if st.stop || !st.triggered {
                    break;
                }
            }
            if st.stop {
                break;
            }
        }
        drop(st);
        let now = snap();
        if let Some(n) = now {
            if last.as_ref().is_some_and(|l| *l != n) && changed.send(()).is_err() {
                break;
            }
            last = Some(n);
        }
        st = ctl.state.lock().unwrap_or_else(|p| p.into_inner());
    }
    ctl.alive.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn mon(id: &str, x: i32, y: i32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x,
            y,
            w: 100,
            h: 100,
            scale_milli: 1000,
            primary,
        }
    }

    #[test]
    fn sort_puts_primary_first_then_x_y_id() {
        let mut v = vec![
            mon("D", 0, 0, false),
            mon("C", -100, 50, false),
            mon("A", 0, 0, false),
            mon("P", 300, 0, true),
            mon("B", -100, 0, false),
        ];
        sort_monitors(&mut v);
        let ids: Vec<_> = v.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["P", "B", "C", "A", "D"]);
        let mut again = v.clone();
        again.reverse();
        sort_monitors(&mut again);
        assert_eq!(again, v);
    }

    #[test]
    fn scale_is_pixel_over_point_with_fallback() {
        assert_eq!(scale_milli(2880, 1440), 2000);
        assert_eq!(scale_milli(1920, 1920), 1000);
        assert_eq!(scale_milli(3420, 1710), 2000);
        assert_eq!(scale_milli(0, 100), 1000);
        assert_eq!(scale_milli(100, 0), 1000);
        assert_eq!(scale_milli(900, 1000), 1000); // tak pernah di bawah 1000
        assert_eq!(scale_milli(3024, 1512), 2000);
        assert_eq!(scale_milli(3, 2), 1500);
    }

    #[test]
    fn provider_new_and_monitors_do_not_panic() {
        let p = Provider::new().unwrap();
        let _ = p.monitors().unwrap();
    }

    /// Kendali uji: `run_watch` di thread dengan daftar palsu yang bisa diubah.
    struct Rig {
        ctl: Arc<Control>,
        list: Arc<Mutex<Vec<MonitorInfo>>>,
        join: std::thread::JoinHandle<()>,
    }

    fn rig(tx: Sender<()>) -> Rig {
        rig_poll(tx, Duration::from_millis(30), Duration::from_millis(40))
    }

    fn rig_poll(tx: Sender<()>, poll: Duration, debounce: Duration) -> Rig {
        let ctl = Arc::new(Control::default());
        let list = Arc::new(Mutex::new(vec![mon("A", 0, 0, true)]));
        let (c2, l2) = (ctl.clone(), list.clone());
        let (ready, started) = channel();
        let join = std::thread::spawn(move || {
            let mut ready = Some(ready);
            run_watch(
                &c2,
                || {
                    let snapshot = l2.lock().unwrap().clone();
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(());
                    }
                    Some(snapshot)
                },
                &tx,
                poll,
                debounce,
            )
        });
        // Tunggu snapshot awal diambil agar perubahan uji dihitung sebagai perubahan.
        started.recv_timeout(Duration::from_secs(3)).unwrap();
        Rig { ctl, list, join }
    }

    /// `join` dengan batas waktu supaya tes tidak menggantung.
    fn join_within(join: std::thread::JoinHandle<()>, secs: u64) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !join.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(join.is_finished(), "thread tidak berhenti");
        join.join().unwrap();
    }

    fn trigger(ctl: &Control) {
        ctl.state.lock().unwrap().triggered = true;
        ctl.cv.notify_all();
    }

    #[test]
    fn no_change_sends_nothing_even_when_triggered() {
        let (tx, rx) = channel();
        let r = rig(tx);
        trigger(&r.ctl);
        std::thread::sleep(Duration::from_millis(200));
        assert!(rx.try_recv().is_err());
        r.ctl.state.lock().unwrap().stop = true;
        r.ctl.cv.notify_all();
        join_within(r.join, 3);
    }

    #[test]
    fn burst_of_changes_is_coalesced_into_one_signal() {
        let (tx, rx) = channel();
        // Polling dimatikan (selang panjang): bila polling 30 ms jatuh tepat di antara `push` dan
        // `trigger`, polling sah mengirim sinyal sendiri dan tes jadi tidak deterministik.
        let r = rig_poll(tx, Duration::from_secs(60), Duration::from_millis(200));
        for i in 1..=5 {
            r.list.lock().unwrap().push(mon("X", i, 0, false));
            trigger(&r.ctl);
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        assert!(rx.try_recv().is_err(), "harus satu sinyal");
        r.ctl.state.lock().unwrap().stop = true;
        r.ctl.cv.notify_all();
        join_within(r.join, 3);
    }

    #[test]
    fn polling_alone_detects_change_without_callback() {
        let (tx, rx) = channel();
        let r = rig(tx);
        r.list.lock().unwrap().push(mon("B", 100, 0, false));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        r.ctl.state.lock().unwrap().stop = true;
        r.ctl.cv.notify_all();
        join_within(r.join, 3);
    }

    #[test]
    fn thread_exits_when_receiver_dropped() {
        let (tx, rx) = channel();
        let r = rig(tx);
        drop(rx);
        r.list.lock().unwrap().push(mon("B", 100, 0, false));
        join_within(r.join, 3); // kembali sendiri tanpa stop
    }

    #[test]
    fn begin_phase_and_null_user_info_are_ignored_by_callback() {
        let ctl = Arc::new(Control::default());
        let p = Arc::as_ptr(&ctl) as *mut c_void;
        reconfig_callback(1, K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG, p);
        assert!(!ctl.state.lock().unwrap().triggered);
        reconfig_callback(1, 0, std::ptr::null_mut());
        reconfig_callback(1, 1 << 1, p);
        assert!(ctl.state.lock().unwrap().triggered);
    }

    #[test]
    fn dropping_provider_stops_real_watch_thread() {
        let p = Provider::new().unwrap();
        let ctl = p.ctl.clone();
        let (tx, _rx) = channel();
        p.watch(tx);
        let wait = |want: bool| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while ctl.alive.load(Ordering::SeqCst) != want && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            ctl.alive.load(Ordering::SeqCst) == want
        };
        assert!(wait(true), "thread pemantau tidak jalan");
        drop(p);
        assert!(wait(false), "thread pemantau tidak berhenti");
    }
}
