//! Kursor: bekukan, sembunyikan, warp, dan posisi (koordinat logis).
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`; `CursorGuard::hide(&mut self) -> io::Result<()>`;
//! `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`; `impl Drop` (pulihkan kursor);
//! `cursor::position() -> io::Result<(f64, f64)>`.
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what}: belum diimplementasikan (kerangka WS-01)"),
    )
}

pub struct CursorGuard {
    _private: (),
}

impl CursorGuard {
    pub fn freeze() -> io::Result<CursorGuard> {
        Err(unsupported("cursor"))
    }

    pub fn hide(&mut self) -> io::Result<()> {
        Err(unsupported("cursor"))
    }

    pub fn warp(&self, _x: f64, _y: f64) -> io::Result<()> {
        Err(unsupported("cursor"))
    }
}

impl Drop for CursorGuard {
    fn drop(&mut self) {}
}

pub fn position() -> io::Result<(f64, f64)> {
    Err(unsupported("cursor"))
}
