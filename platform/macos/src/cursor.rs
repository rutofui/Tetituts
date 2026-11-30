//! Kursor macOS: bekukan/sembunyikan/lompat dengan penjaga `Drop`. Diisi WS-20 (butir 7).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01):
//! `cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`;
//! `CursorGuard::hide(&mut self) -> io::Result<()>`;
//! `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`;
//! `impl Drop for CursorGuard` (memulihkan asosiasi kursor dan visibilitas);
//! `cursor::position() -> io::Result<(f64, f64)>`.
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak. Tambahan aditif:
//! `warp_cursor` (lompat tanpa penjaga) dan `HideState` (pembukuan murni).
//!
//! Perilaku:
//! - `freeze` = `CGAssociateMouseAndMouseCursorPosition(false)`: kursor tidak lagi mengikuti
//!   mouse; event mouse tetap membawa delta (KT-1 (a)/(b) diukur uji-diri `capture`).
//! - `hide` = `CGDisplayHideCursor(layar utama)`, idempoten per penjaga (satu hide, satu show
//!   di `Drop`, jadi hitungan sembunyi OS seimbang). BATAS (KT-1 H4/(e)): OS hanya
//!   menyembunyikan kursor untuk proses yang aktif (depan); dari latar belakang panggilan dapat
//!   `Ok` tetapi kursor tetap terlihat. Itu kosmetik (R-8) dan tidak diperiksa di sini.
//! - `warp` = `CGWarpMouseCursorPosition` (titik global Quartz, kiri-atas layar utama). Tidak
//!   mengubah `CGSetLocalEventsSuppressionInterval` (efek samping global): gerak lokal dapat
//!   tertahan singkat sesudah warp; kosmetik.
//! - `Drop` SELALU mengasosiasikan ulang kursor (idempoten, walau `freeze` tak pernah
//!   berhasil sebagian) dan menampilkan kursor hanya bila penjaga ini yang menyembunyikannya.

use std::ffi::c_void;
use std::io;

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
    fn CGMainDisplayID() -> u32;
    fn CGWarpMouseCursorPosition(point: Point) -> i32;
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> Point;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: *const c_void);
}

fn cg_result(err: i32, what: &str) -> io::Result<()> {
    if err == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{what} gagal (kode CGError {err})"
        )))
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
/// `hide()`, `show()`; masing-masing mengembalikan `CGError` (0 = ok).
#[derive(Clone, Copy, Debug)]
struct Os {
    associate: fn(bool) -> i32,
    hide: fn() -> i32,
    show: fn() -> i32,
}

// SAFETY (ketiganya): panggilan CoreGraphics tanpa penunjuk.
const REAL_OS: Os = Os {
    associate: |connected| unsafe { CGAssociateMouseAndMouseCursorPosition(u32::from(connected)) },
    hide: || unsafe { CGDisplayHideCursor(CGMainDisplayID()) },
    show: || unsafe { CGDisplayShowCursor(CGMainDisplayID()) },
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
            return Err(io::Error::other("CGEventCreate gagal"));
        }
        let p = CGEventGetLocation(event);
        CFRelease(event);
        Ok((p.x, p.y))
    }
}

#[cfg(test)]
mod input_tests {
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
    }

    fn log(s: &'static str) {
        LOG.with(|l| l.borrow_mut().push(s));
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
        }
    }

    /// Jalankan `f` dengan OS tiruan (`fail` = (freeze gagal, hide gagal)); kembalikan log.
    fn run(fail: (bool, bool), f: impl FnOnce(Os)) -> Vec<&'static str> {
        LOG.with(|l| l.borrow_mut().clear());
        FAIL.set(fail);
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
    fn input_cg_result_maps_errors() {
        assert!(cg_result(0, "x").is_ok());
        let e = cg_result(1001, "x").unwrap_err();
        assert!(e.to_string().contains("1001") && e.to_string().contains('x'));
    }
}
