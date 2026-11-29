//! Pembekuan kursor lokal saat mengendalikan perangkat lain (XFixes sembunyikan, XInput2 warp).
//! Kerangka WS-01: `freeze()` -> `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `x11::cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`;
//! `CursorGuard::hide(&mut self) -> io::Result<()>`; `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`;
//! `impl Drop` (pulihkan visibilitas); `x11::cursor::position() -> io::Result<(f64, f64)>`.
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("cursor: {what} belum diimplementasikan (kerangka WS-01)"),
    )
}

pub struct CursorGuard {
    _private: (),
}

impl CursorGuard {
    pub fn freeze() -> io::Result<CursorGuard> {
        Err(unsupported("freeze"))
    }

    pub fn hide(&mut self) -> io::Result<()> {
        Err(unsupported("hide"))
    }

    pub fn warp(&self, _x: f64, _y: f64) -> io::Result<()> {
        Err(unsupported("warp"))
    }
}

impl Drop for CursorGuard {
    fn drop(&mut self) {
        // Kerangka: tidak ada yang dipulihkan. WS-71 memulihkan visibilitas kursor.
    }
}

pub fn position() -> io::Result<(f64, f64)> {
    Err(unsupported("position"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_is_unsupported() {
        assert_eq!(
            CursorGuard::freeze().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(position().unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}
