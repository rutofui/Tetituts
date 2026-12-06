//! Kursor macOS: bekukan/sembunyikan/lompat dengan penjaga `Drop`. Diisi WS-20 (butir 7).
//!
//! KONSTRUKTOR BEKU:
//! `cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`;
//! `CursorGuard::hide(&mut self) -> io::Result<()>`;
//! `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`;
//! `impl Drop for CursorGuard` (memulihkan asosiasi kursor dan visibilitas);
//! `cursor::position() -> io::Result<(f64, f64)>`.
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak. Tambahan aditif:
//! `warp_cursor` (lompat tanpa penjaga), `HideState` (pembukuan murni), dan untuk mode
//! pointer bersama `CursorGuard::is_hidden` + `CursorGuard::keep_hidden` (tegaskan ulang).
//!
//! Perilaku:
//! - `freeze` = `CGAssociateMouseAndMouseCursorPosition(false)`: kursor tidak lagi mengikuti
//!   mouse; event mouse tetap membawa delta (KT-1 (a)/(b) diukur uji-diri `capture`).
//! - `hide` = `CGDisplayHideCursor(layar utama)`, idempoten per penjaga (satu hide, satu show
//!   di `Drop`, jadi hitungan sembunyi OS seimbang). BATAS (KT-1 H4/(e)): OS hanya
//!   menyembunyikan kursor untuk proses yang aktif (depan); dari latar belakang panggilan dapat
//!   `Ok` tetapi kursor tetap terlihat. Karena itu `hide` lebih dulu memasang properti koneksi
//!   WindowServer "SetsCursorInBackground" (sekali per proses). Simbolnya privat, jadi HANYA
//!   dicari lewat `dlsym` (tidak pernah ditautkan: simbol yang hilang di macOS baru tidak boleh
//!   menggagalkan peluncuran). Tanpa simbol itu `hide` berperilaku seperti dulu.
//! - `keep_hidden` (dipanggil utas capture tiap putaran): tersembunyi menurut pembukuan tetapi
//!   OS melaporkan terlihat -> show lalu hide. Tetap terlihat -> menyerah untuk penjaga ini
//!   (hitungan OS diseimbangkan, kursor beku dan terlihat seperti dulu) dan satu baris log.
//! - `warp` = `CGWarpMouseCursorPosition` (titik global Quartz, kiri-atas layar utama). Tidak
//!   mengubah `CGSetLocalEventsSuppressionInterval` (efek samping global): gerak lokal dapat
//!   tertahan singkat sesudah warp; kosmetik.
//! - `Drop` SELALU mengasosiasikan ulang kursor (idempoten, walau `freeze` tak pernah
//!   berhasil sebagian) dan menampilkan kursor hanya bila penjaga ini yang menyembunyikannya.

use std::ffi::{c_char, c_void, CStr};
use std::io;
use std::sync::{Once, OnceLock};

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    // `boolean_t` = int pada macOS, bukan bool.
    fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
    fn CGCursorIsVisible() -> u32;
    fn CGMainDisplayID() -> u32;
    fn CGWarpMouseCursorPosition(point: Point) -> i32;
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> Point;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: *const c_void);
    static kCFBooleanTrue: *const c_void;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> *const c_void;
}
extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// Izinkan proses latar menyembunyikan kursor; dicoba tepat sekali per proses. `false` bila
/// simbol privatnya tidak ada atau WindowServer menolak (pemanggil tetap lanjut seperti dulu).
fn allow_background_hide() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        // SAFETY: `dlsym(RTLD_DEFAULT)` hanya mencari di image yang sudah dimuat; penunjuk
        // non-null dipanggil dengan tanda tangan C yang diukur probe (macOS 27.3); string CF
        // dibuat dan dilepas di sini.
        unsafe {
            let find = |name: &CStr| dlsym(-2isize as *mut c_void, name.as_ptr()); // RTLD_DEFAULT
            let mut conn = find(c"_CGSDefaultConnection");
            if conn.is_null() {
                conn = find(c"CGSMainConnectionID");
            }
            let set = find(c"CGSSetConnectionProperty");
            if conn.is_null() || set.is_null() {
                return false;
            }
            let conn: extern "C" fn() -> i32 = std::mem::transmute(conn);
            let set: extern "C" fn(i32, i32, *const c_void, *const c_void) -> i32 =
                std::mem::transmute(set);
            // 0x0800_0100 = kCFStringEncodingUTF8.
            let key = CFStringCreateWithCString(
                std::ptr::null(),
                c"SetsCursorInBackground".as_ptr(),
                0x0800_0100,
            );
            if key.is_null() {
                return false;
            }
            let id = conn();
            let err = set(id, id, key, kCFBooleanTrue);
            CFRelease(key);
            err == 0
        }
    })
}

fn cg_result(err: i32, what: &str) -> io::Result<()> {
    if err == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("{what} failed (CGError {err})")))
    }
}

/// Pembukuan murni visibilitas kursor satu penjaga (tanpa OS, mudah dites): hanya satu `hide`
/// yang diteruskan ke OS dan `show` hanya dilakukan bila penjaga ini yang menyembunyikan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HideState {
    hidden: bool,
}

impl HideState {
    /// `true` bila OS perlu dipanggil (`CGDisplayHideCursor`); `false` bila sudah tersembunyi.
    pub fn want_hide(&self) -> bool {
        !self.hidden
    }

    /// Dipanggil setelah `CGDisplayHideCursor` BERHASIL.
    pub fn mark_hidden(&mut self) {
        self.hidden = true;
    }

    /// `true` tepat sekali per `mark_hidden`: pemanggil harus memanggil `CGDisplayShowCursor`.
    pub fn take_show(&mut self) -> bool {
        std::mem::take(&mut self.hidden)
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
}

/// Titik sentuh OS penjaga (bisa diganti tes, seperti `inject::Os`): `associate(terhubung)`,
/// `hide()`, `show()`; masing-masing mengembalikan `CGError` (0 = ok). `visible()` = kursor
/// terlihat menurut OS.
#[derive(Clone, Copy, Debug)]
struct Os {
    associate: fn(bool) -> i32,
    hide: fn() -> i32,
    show: fn() -> i32,
    visible: fn() -> bool,
}

// SAFETY (semuanya): panggilan CoreGraphics tanpa penunjuk.
const REAL_OS: Os = Os {
    associate: |connected| unsafe { CGAssociateMouseAndMouseCursorPosition(u32::from(connected)) },
    hide: || {
        allow_background_hide();
        unsafe { CGDisplayHideCursor(CGMainDisplayID()) }
    },
    show: || unsafe { CGDisplayShowCursor(CGMainDisplayID()) },
    visible: || unsafe { CGCursorIsVisible() != 0 },
};

#[derive(Debug)]
pub struct CursorGuard {
    hide: HideState,
    os: Os,
}

impl CursorGuard {
    /// Memisahkan kursor dari gerak mouse fisik (dipulihkan saat `Drop`).
    pub fn freeze() -> io::Result<CursorGuard> {
        Self::freeze_with(REAL_OS)
    }

    fn freeze_with(os: Os) -> io::Result<CursorGuard> {
        // Penjaga dibuat dulu supaya `Drop` memulihkan walau urutan sesudahnya panik.
        let guard = CursorGuard {
            hide: HideState::default(),
            os,
        };
        let err = (os.associate)(false);
        cg_result(err, "CGAssociateMouseAndMouseCursorPosition(false)")?;
        Ok(guard)
    }

    /// Menyembunyikan kursor (idempoten). Lihat batas latar belakang di dokumentasi modul.
    pub fn hide(&mut self) -> io::Result<()> {
        if !self.hide.want_hide() {
            return Ok(());
        }
        let err = (self.os.hide)();
        cg_result(err, "CGDisplayHideCursor")?;
        self.hide.mark_hidden();
        Ok(())
    }

    pub fn warp(&self, x: f64, y: f64) -> io::Result<()> {
        warp_cursor(x, y)
    }

    /// Penjaga ini sedang menyembunyikan kursor.
    pub fn is_hidden(&self) -> bool {
        self.hide.is_hidden()
    }

    /// Menegaskan ulang `hide` (lihat dokumentasi modul). Tanpa `hide` sebelumnya: tanpa efek
    /// dan tanpa panggilan OS. `false` hanya saat menyerah (kursor tetap terlihat).
    pub fn keep_hidden(&mut self) -> bool {
        if !self.hide.is_hidden() || !(self.os.visible)() {
            return true;
        }
        (self.os.show)(); // menyeimbangkan hide lama
        let rehidden = (self.os.hide)() == 0;
        if rehidden && !(self.os.visible)() {
            return true;
        }
        // Menyerah: pembukuan dikosongkan dan hide kedua (bila berhasil) diseimbangkan.
        self.hide.take_show();
        if rehidden {
            (self.os.show)();
        }
        static LOGGED: Once = Once::new();
        LOGGED.call_once(|| {
            eprintln!("macOS cursor: the cursor could not be hidden in the background; it stays visible while this Mac follows the shared pointer");
        });
        false
    }
}

impl Drop for CursorGuard {
    fn drop(&mut self) {
        // Urutan: tampilkan dulu (hanya bila kita yang menyembunyikan), lalu asosiasi ulang.
        // Galat tidak bisa dilaporkan dari Drop; keduanya idempoten dan aman diulang.
        if self.hide.take_show() {
            (self.os.show)();
        }
        (self.os.associate)(true);
    }
}

/// Memindahkan kursor ke titik global Quartz tanpa penjaga (mis. memulihkan posisi awal).
pub fn warp_cursor(x: f64, y: f64) -> io::Result<()> {
    // SAFETY: nilai titik dilewatkan per nilai.
    let err = unsafe { CGWarpMouseCursorPosition(Point { x, y }) };
    cg_result(err, "CGWarpMouseCursorPosition")
}

/// Posisi kursor global (koordinat layar, titik).
pub fn position() -> io::Result<(f64, f64)> {
    // SAFETY: `CGEventCreate(NULL)` membuat event dengan lokasi kursor saat ini; dilepas di bawah.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return Err(io::Error::other("CGEventCreate failed"));
        }
        let p = CGEventGetLocation(event);
        CFRelease(event);
        Ok((p.x, p.y))
    }
}

#[cfg(test)]
pub(crate) mod input_tests {
    use super::*;

    #[test]
    fn input_hide_state_is_balanced() {
        let mut s = HideState::default();
        assert!(!s.is_hidden());
        assert!(!s.take_show(), "tanpa hide tidak ada show");
        assert!(s.want_hide());
        s.mark_hidden();
        assert!(s.is_hidden());
        assert!(!s.want_hide(), "hide kedua tidak diteruskan ke OS");
        assert!(s.take_show(), "satu show per hide");
        assert!(!s.take_show(), "show kedua tidak ada");
        assert!(s.want_hide(), "bisa disembunyikan lagi sesudah show");
    }

    // Titik sentuh OS tiruan: log panggilan per utas tes + hasil yang bisa digagalkan.
    thread_local! {
        static LOG: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
        static FAIL: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
        // Berapa jawaban `visible()` berikutnya yang "terlihat".
        static VISIBLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn fake_os() -> Os {
        Os {
            associate: |c| {
                log(if c { "assoc1" } else { "assoc0" });
                i32::from(!c && FAIL.get().0)
            },
            hide: || {
                log("hide");
                i32::from(FAIL.get().1)
            },
            show: || {
                log("show");
                0
            },
            visible: || {
                log("visible?");
                let left = VISIBLE.get();
                VISIBLE.set(left.saturating_sub(1));
                left > 0
            },
        }
    }

    /// Untuk tes `capture`: penjaga beku dengan OS tiruan (log per utas, lihat `take_log`).
    pub(crate) fn fake_guard() -> CursorGuard {
        FAIL.set((false, false));
        VISIBLE.set(0);
        CursorGuard::freeze_with(fake_os()).unwrap()
    }

    pub(crate) fn log(s: &'static str) {
        LOG.with(|l| l.borrow_mut().push(s));
    }

    pub(crate) fn take_log() -> Vec<&'static str> {
        LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
    }

    /// Jalankan `f` dengan OS tiruan (`fail` = (freeze gagal, hide gagal)); kembalikan log.
    fn run(fail: (bool, bool), f: impl FnOnce(Os)) -> Vec<&'static str> {
        LOG.with(|l| l.borrow_mut().clear());
        FAIL.set(fail);
        VISIBLE.set(0);
        f(fake_os());
        LOG.with(|l| l.borrow().clone())
    }

    #[test]
    fn input_cursor_drop_shows_before_reassociating() {
        let l = run((false, false), |os| {
            let mut g = CursorGuard::freeze_with(os).unwrap();
            g.hide().unwrap();
            g.hide().unwrap(); // idempoten: satu hide ke OS
        });
        assert_eq!(l, ["assoc0", "hide", "show", "assoc1"]);
    }

    #[test]
    fn input_cursor_drop_without_hide_only_reassociates() {
        let l = run((false, false), |os| {
            drop(CursorGuard::freeze_with(os).unwrap())
        });
        assert_eq!(l, ["assoc0", "assoc1"]);
    }

    #[test]
    fn input_cursor_failed_hide_is_not_booked_and_not_shown() {
        let l = run((false, true), |os| {
            let mut g = CursorGuard::freeze_with(os).unwrap();
            assert!(g.hide().is_err());
        });
        assert_eq!(
            l,
            ["assoc0", "hide", "assoc1"],
            "tanpa show, tetap asosiasi ulang"
        );
    }

    #[test]
    fn input_cursor_failed_freeze_still_reassociates_without_show() {
        let l = run((true, false), |os| {
            assert!(CursorGuard::freeze_with(os).is_err());
        });
        assert_eq!(l, ["assoc0", "assoc1"]);
    }

    #[test]
    fn input_keep_hidden_reasserts_only_a_hidden_cursor_that_reappeared() {
        let l = run((false, false), |os| {
            let mut g = CursorGuard::freeze_with(os).unwrap();
            assert!(g.keep_hidden(), "tanpa hide: tanpa panggilan OS");
            g.hide().unwrap();
            assert!(g.keep_hidden(), "masih tersembunyi: hanya dibaca");
            VISIBLE.set(1); // muncul lagi, hide ulang berhasil
            assert!(g.keep_hidden() && g.is_hidden());
        });
        assert_eq!(
            l,
            [
                "assoc0", "hide", "visible?", "visible?", "show", "hide", "visible?", "show",
                "assoc1"
            ],
            "hitungan hide/show OS tetap seimbang"
        );
    }

    #[test]
    fn input_keep_hidden_gives_up_balanced_when_hide_is_ineffective() {
        let l = run((false, false), |os| {
            let mut g = CursorGuard::freeze_with(os).unwrap();
            g.hide().unwrap();
            VISIBLE.set(u32::MAX); // hide tidak berpengaruh (mis. simbol privat hilang)
            assert!(!g.keep_hidden() && !g.is_hidden());
            assert!(g.keep_hidden(), "sesudah menyerah: tanpa panggilan OS lagi");
        });
        assert_eq!(
            l,
            ["assoc0", "hide", "visible?", "show", "hide", "visible?", "show", "assoc1"],
            "dua hide, dua show, tanpa show di Drop"
        );
    }

    /// Probe OS nyata (manual: `-- --ignored system_background_hide`): kursor tersembunyi
    /// <= ~50 ms dari proses latar, lalu dipulihkan `Drop`.
    #[test]
    #[ignore = "menyembunyikan kursor nyata sekejap"]
    fn system_background_hide_is_effective_and_restored() {
        let mut g = CursorGuard::freeze().unwrap();
        g.hide().unwrap();
        let kept = g.keep_hidden();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let hidden = !(REAL_OS.visible)();
        drop(g);
        assert!(allow_background_hide(), "simbol privat CGS tidak tersedia");
        assert!(kept && hidden, "hide latar tidak berpengaruh");
        assert!((REAL_OS.visible)(), "Drop harus menampilkan kursor lagi");
    }

    #[test]
    fn input_cg_result_maps_errors() {
        assert!(cg_result(0, "x").is_ok());
        let e = cg_result(1001, "x").unwrap_err();
        assert!(e.to_string().contains("1001") && e.to_string().contains('x'));
    }
}
