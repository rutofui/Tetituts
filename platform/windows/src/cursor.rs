//! Kursor Windows: bekukan, sembunyikan, warp, dan posisi (koordinat logis).
//!
//! KONSTRUKTOR BEKU: `cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`; `CursorGuard::hide(&mut self) -> io::Result<()>`;
//! `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`; `impl Drop` (pulihkan kursor);
//! `cursor::position() -> io::Result<(f64, f64)>`.
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak. Tambahan aditif (dipakai
//! `capture`): `position_physical`, `warp_physical`, `warp_logical`.
//!
//! Perilaku (belum dijalankan di Windows nyata; lihat GF-WIN.2):
//! - `freeze`: Windows tidak punya "pisahkan kursor dari mouse" seperti macOS; kursor dibekukan
//!   oleh hook `capture` (event gerak ditelan, kursor dijangkarkan di pusat monitor). `freeze`
//!   hanya mencatat posisi awal dan menyediakan penjaga pemulihan.
//! - `hide`: menimpa kursor sistem standar dengan kursor kosong (`SetSystemCursor`); `Drop`
//!   memulihkannya (`SPI_SETCURSORS`, memuat ulang dari pengaturan pengguna). Idempoten.
//! - Semua panggilan koordinat memakai DPI awareness Per-Monitor-V2 untuk utas pemanggil
//!   (`SetThreadDpiAwarenessContext`, dikembalikan sesudahnya) sehingga koordinat = piksel fisik.

mod recovery;
mod watch;
pub use watch::desktop_process;
pub(crate) use watch::ExitWatch;

use crate::monitor_layout;
use recovery::Reservation;
use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateCursor, DestroyCursor, GetCursorPos, GetSystemMetrics, SetCursorPos, SetSystemCursor,
    SystemParametersInfoW, OCR_APPSTARTING, OCR_CROSS, OCR_HAND, OCR_IBEAM, OCR_NO, OCR_NORMAL,
    OCR_SIZEALL, OCR_SIZENESW, OCR_SIZENS, OCR_SIZENWSE, OCR_SIZEWE, OCR_UP, OCR_WAIT, SM_CXCURSOR,
    SM_CYCURSOR, SPI_SETCURSORS,
};

const OCR_HELP: u32 = 32651;
static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);
static RESTORE_PENDING: AtomicBool = AtomicBool::new(false);

/// Kursor sistem yang diganti kosong oleh `hide`.
const HIDDEN: [u32; 14] = [
    OCR_NORMAL,
    OCR_IBEAM,
    OCR_WAIT,
    OCR_CROSS,
    OCR_UP,
    OCR_SIZENWSE,
    OCR_SIZENESW,
    OCR_SIZEWE,
    OCR_SIZENS,
    OCR_SIZEALL,
    OCR_NO,
    OCR_HAND,
    OCR_APPSTARTING,
    OCR_HELP,
];

/// Jalankan `f` dengan utas ini Per-Monitor-V2, lalu kembalikan kesadaran DPI sebelumnya.
fn per_monitor_v2<T>(f: impl FnOnce() -> T) -> T {
    // SAFETY: panggilan Win32 tanpa penunjuk; nilai kembalian = konteks lama (null bila gagal).
    let prev = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let r = f();
    if !prev.is_null() {
        unsafe { SetThreadDpiAwarenessContext(prev) };
    }
    r
}

/// Posisi kursor dalam piksel fisik desktop virtual.
pub(crate) fn position_physical() -> io::Result<(i32, i32)> {
    per_monitor_v2(|| {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: `p` valid selama panggilan.
        if unsafe { GetCursorPos(&mut p) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((p.x, p.y))
    })
}

/// Lompat ke piksel fisik desktop virtual dan pastikan mendarat (memanggil ulang sekali untuk
/// bug DPI campuran lintas-monitor Windows); mengembalikan posisi pendaratan aktual.
pub(crate) fn warp_physical_verified(x: i32, y: i32) -> io::Result<(i32, i32)> {
    per_monitor_v2(|| {
        for _ in 0..2 {
            if unsafe { SetCursorPos(x, y) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut actual = POINT { x: 0, y: 0 };
            if unsafe { GetCursorPos(&mut actual) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if (actual.x, actual.y) == (x, y) {
                return Ok((x, y));
            }
        }
        Err(io::Error::other(
            "The cursor did not reach the physical anchor",
        ))
    })
}

/// Lompat ke piksel fisik desktop virtual.
pub(crate) fn warp_physical(x: i32, y: i32) -> io::Result<()> {
    warp_physical_verified(x, y).map(|_| ())
}

pub(crate) fn is_hidden() -> bool {
    CURSOR_HIDDEN.load(Ordering::Acquire)
}

/// Lompat ke titik di ruang logis `MonitorInfo` (di luar semua monitor: `InvalidInput`).
pub(crate) fn warp_logical(x: i32, y: i32) -> io::Result<()> {
    let physical = crate::monitors::physical()?;
    let (px, py) = monitor_layout::to_physical(&physical, x, y).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("warp: titik ({x}, {y}) di luar semua monitor"),
        )
    })?;
    warp_physical(px, py)
}

pub struct CursorGuard {
    reservation: Option<Reservation>,
    origin: (i32, i32),
}

impl CursorGuard {
    /// Mencatat posisi awal; pembekuan sebenarnya dilakukan hook capture (lihat dokumentasi modul).
    pub fn freeze() -> io::Result<CursorGuard> {
        Ok(CursorGuard {
            reservation: None,
            origin: position_physical()?,
        })
    }

    /// Posisi fisik saat `freeze`.
    pub fn origin(&self) -> (i32, i32) {
        self.origin
    }

    /// Menyembunyikan kursor sistem (idempoten). Kegagalan sebagian tetap dipulihkan `Drop`.
    pub fn hide(&mut self) -> io::Result<()> {
        if self.reservation.is_some() {
            return Ok(());
        }
        // Kursor transparan ukuran sistem: AND = 1 (pertahankan latar), XOR = 0.
        let cw = unsafe { GetSystemMetrics(SM_CXCURSOR) }.clamp(16, 256) as usize;
        let ch = unsafe { GetSystemMetrics(SM_CYCURSOR) }.clamp(16, 256) as usize;
        let stride = cw.div_ceil(16) * 2;
        let and = vec![0xff_u8; stride * ch];
        let xor = vec![0_u8; stride * ch];
        let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
        // A visible cursor is preferable to a hidden cursor we cannot recover.
        let reservation = Reservation::acquire()?;
        reservation.mark()?;
        self.reservation = Some(reservation);
        CURSOR_HIDDEN.store(true, Ordering::Release);
        let mut first_err = None;
        for id in HIDDEN {
            // SAFETY: buffer selaras WORD berukuran `stride * ch`; `SetSystemCursor` mengambil alih
            // kursor bila berhasil, bila gagal kita yang membebaskannya.
            let cursor = unsafe {
                CreateCursor(
                    hinst,
                    0,
                    0,
                    cw as i32,
                    ch as i32,
                    and.as_ptr().cast(),
                    xor.as_ptr().cast(),
                )
            };
            if cursor.is_null() {
                first_err.get_or_insert_with(io::Error::last_os_error);
                continue;
            }
            if unsafe { SetSystemCursor(cursor, id) } == 0 {
                first_err.get_or_insert_with(io::Error::last_os_error);
                unsafe { DestroyCursor(cursor) };
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    /// Lompat ke titik logis (`f64` dibulatkan).
    pub fn warp(&self, x: f64, y: f64) -> io::Result<()> {
        warp_logical(x.round() as i32, y.round() as i32)
    }
}

impl Drop for CursorGuard {
    fn drop(&mut self) {
        if let Some(reservation) = &self.reservation {
            let restored = reservation.restore(true, reload);
            CURSOR_HIDDEN.store(false, Ordering::Release);
            RESTORE_PENDING.store(!restored, Ordering::Release);
        }
    }
}

fn reload() -> bool {
    // SAFETY: SPI_SETCURSORS reloads the configured scheme and takes no pointer.
    unsafe { SystemParametersInfoW(SPI_SETCURSORS, 0, null_mut(), 0) != 0 }
}

/// During panic the owner may still be running. Leave its recovery marker
/// intact in case the panic aborts the process before the guard is dropped.
pub(crate) fn emergency_restore() {
    if is_hidden() {
        reload();
    }
}

pub(crate) fn recover_interrupted() {
    if let Ok(reservation) = Reservation::acquire() {
        RESTORE_PENDING.store(!reservation.restore(false, reload), Ordering::Release);
    }
}

pub(crate) fn retry_restore() {
    if RESTORE_PENDING.load(Ordering::Acquire) {
        recover_interrupted();
    }
}

/// Posisi kursor di ruang logis `MonitorInfo`.
pub fn position() -> io::Result<(f64, f64)> {
    let (px, py) = position_physical()?;
    let physical = crate::monitors::physical()?;
    monitor_layout::to_logical(&physical, px, py)
        .map(|(x, y)| (f64::from(x), f64::from(y)))
        .ok_or_else(|| io::Error::other("posisi kursor di luar semua monitor"))
}
