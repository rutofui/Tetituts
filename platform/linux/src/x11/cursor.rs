//! Pembekuan kursor lokal saat mengendalikan perangkat lain (XFixes sembunyikan, WarpPointer).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `x11::cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`;
//! `CursorGuard::hide(&mut self) -> io::Result<()>`; `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`;
//! `impl Drop` (pulihkan visibilitas); `x11::cursor::position() -> io::Result<(f64, f64)>`.
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak. Tambahan
//! aditif: `CursorGuard::anchor`, `CursorGuard::reanchor`, dan `connect_local` (dipakai capture).
//!
//! Perilaku:
//! - Koordinat = piksel root X (ruang logis `MonitorInfo` adaptor X11, skala 1:1; X11 tidak punya
//!   skala logis sendiri).
//! - Penjaga memegang koneksi X SENDIRI. `hide` = XFixes `HideCursor(root)` (idempoten per
//!   penjaga); `Drop` = `ShowCursor` bila penjaga ini yang menyembunyikan. Bila proses mati,
//!   server X memulihkan kursor sendiri saat koneksi putus.
//! - `freeze` mencatat posisi sekarang sebagai jangkar; `reanchor` melompatkan kursor kembali ke
//!   jangkar (gerak mentah XInput2 tetap sampai ke capture, jadi kursor tak perlu bergerak).
//! - `warp` = `WarpPointer` (tidak memicu event mentah XInput2, jadi tidak ikut tercapture).

use std::io;
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

fn x_err(what: &str, e: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("cursor: {what}: {e}"))
}

/// Koneksi ke display LOKAL dari `DISPLAY` (non-lokal ditolak, `Unsupported`). Mengembalikan
/// koneksi dan nomor layar.
pub(crate) fn connect_local() -> io::Result<(RustConnection, usize)> {
    let display = std::env::var("DISPLAY").map_err(|_| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "DISPLAY tidak diatur (bukan sesi X11)",
        )
    })?;
    let display = super::local_display(&display).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "X11 hanya mendukung display lokal (soket Unix)",
        )
    })?;
    // Server yang baru naik (atau sedang sibuk menutup klien lain) kadang memutus jabat tangan
    // pertama (`Connection reset`/EOF): coba ulang sebentar sebelum menyerah.
    let mut last = None;
    for attempt in 0..5 {
        match x11rb::connect(Some(&display)) {
            Ok(c) => return Ok(c),
            Err(e @ x11rb::errors::ConnectError::IoError(_)) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(50 * (attempt + 1)));
            }
            Err(e) => return Err(x_err("koneksi X gagal", e)),
        }
    }
    Err(x_err(
        "koneksi X gagal",
        last.expect("minimal satu percobaan"),
    ))
}

fn clamp_i16(v: f64) -> i16 {
    v.round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

pub struct CursorGuard {
    conn: RustConnection,
    root: Window,
    hidden: bool,
    anchor: (i32, i32),
}

impl CursorGuard {
    pub fn freeze() -> io::Result<CursorGuard> {
        let (conn, screen) = connect_local()?;
        let root = conn.setup().roots[screen].root;
        conn.xfixes_query_version(4, 0)
            .map_err(|e| x_err("XFixes", e))?
            .reply()
            .map_err(|e| x_err("XFixes tidak tersedia", e))?;
        let anchor = query(&conn, root)?;
        Ok(CursorGuard {
            conn,
            root,
            hidden: false,
            anchor,
        })
    }

    pub fn hide(&mut self) -> io::Result<()> {
        if self.hidden {
            return Ok(());
        }
        self.conn
            .xfixes_hide_cursor(self.root)
            .map_err(|e| x_err("HideCursor", e))?
            .check()
            .map_err(|e| x_err("HideCursor", e))?;
        self.hidden = true;
        Ok(())
    }

    pub fn warp(&self, x: f64, y: f64) -> io::Result<()> {
        self.conn
            .warp_pointer(
                x11rb::NONE,
                self.root,
                0,
                0,
                0,
                0,
                clamp_i16(x),
                clamp_i16(y),
            )
            .map_err(|e| x_err("WarpPointer", e))?;
        self.conn.flush().map_err(|e| x_err("flush", e))
    }

    /// Posisi saat `freeze` (piksel root).
    pub fn anchor(&self) -> (i32, i32) {
        self.anchor
    }

    /// Kembalikan kursor ke jangkar.
    pub fn reanchor(&self) -> io::Result<()> {
        self.warp(f64::from(self.anchor.0), f64::from(self.anchor.1))
    }
}

impl Drop for CursorGuard {
    fn drop(&mut self) {
        // Hanya bila penjaga ini yang menyembunyikan (hitungan sembunyi server seimbang).
        if self.hidden {
            let _ = self.conn.xfixes_show_cursor(self.root);
            let _ = self.conn.flush();
        }
    }
}

fn query(conn: &RustConnection, root: Window) -> io::Result<(i32, i32)> {
    let r = conn
        .query_pointer(root)
        .map_err(|e| x_err("QueryPointer", e))?
        .reply()
        .map_err(|e| x_err("QueryPointer", e))?;
    Ok((i32::from(r.root_x), i32::from(r.root_y)))
}

/// Posisi pointer sekarang (piksel root). Membuka koneksi singkat per panggilan.
pub fn position() -> io::Result<(f64, f64)> {
    let (conn, screen) = connect_local()?;
    let (x, y) = query(&conn, conn.setup().roots[screen].root)?;
    Ok((f64::from(x), f64::from(y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_rounds_and_saturates() {
        assert_eq!(clamp_i16(1.4), 1);
        assert_eq!(clamp_i16(1.5), 2);
        assert_eq!(clamp_i16(-1e9), i16::MIN);
        assert_eq!(clamp_i16(1e9), i16::MAX);
        assert_eq!(clamp_i16(f64::NAN), 0);
    }

    /// Menunggu pointer mencapai `want` (WarpPointer dari koneksi lain tidak sinkron).
    fn settle(want: (f64, f64)) -> (f64, f64) {
        let mut got = position().expect("butuh server X (DISPLAY)");
        for _ in 0..50 {
            if got == want {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            got = position().unwrap();
        }
        got
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_cursor_hide_warp_position_and_drop() {
        let mut g = CursorGuard::freeze().expect("butuh server X (DISPLAY)");
        g.warp(300.0, 200.0).unwrap();
        assert_eq!(settle((300.0, 200.0)), (300.0, 200.0));
        // hide idempoten
        g.hide().unwrap();
        g.hide().unwrap();
        g.warp(10.0, 20.0).unwrap();
        assert_eq!(settle((10.0, 20.0)), (10.0, 20.0));
        // koordinat negatif/di luar layar dijepit server ke tepi
        g.warp(-50.0, 99999.0).unwrap();
        let (x, y) = settle((0.0, 1079.0));
        assert_eq!((x, y), (0.0, 1079.0));
        drop(g);
        // setelah Drop kursor tampil lagi: HideCursor kedua dari penjaga baru tidak ditolak
        // (hitungan server seimbang) dan Drop tidak gagal.
        let mut g2 = CursorGuard::freeze().unwrap();
        g2.hide().unwrap();
        drop(g2);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_cursor_reanchor_returns_to_freeze_position() {
        let first = CursorGuard::freeze().expect("butuh server X (DISPLAY)");
        first.warp(640.0, 480.0).unwrap();
        settle((640.0, 480.0));
        let g = CursorGuard::freeze().unwrap();
        assert_eq!(g.anchor(), (640, 480));
        g.warp(5.0, 5.0).unwrap();
        settle((5.0, 5.0));
        g.reanchor().unwrap();
        assert_eq!(settle((640.0, 480.0)), (640.0, 480.0));
    }
}
