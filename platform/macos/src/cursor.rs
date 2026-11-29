//! Kursor macOS: bekukan/sembunyikan/lompat. KERANGKA WS-01; isi dari WS-20.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01):
//! `cursor::CursorGuard::freeze() -> io::Result<CursorGuard>`;
//! `CursorGuard::hide(&mut self) -> io::Result<()>`;
//! `CursorGuard::warp(&self, x: f64, y: f64) -> io::Result<()>`;
//! `impl Drop for CursorGuard` (memulihkan asosiasi kursor dan visibilitas);
//! `cursor::position() -> io::Result<(f64, f64)>`.
//! Pengisi: WS-20. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Kerangka: semua `Unsupported` (`freeze` gagal, sehingga `CursorGuard` belum bisa dibuat).

use std::io;

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "cursor: belum diimplementasikan (kerangka WS-01)",
    )
}

#[derive(Debug)]
pub struct CursorGuard {
    _private: (),
}

impl CursorGuard {
    /// Memisahkan kursor dari gerak mouse fisik (dipulihkan saat `Drop`).
    pub fn freeze() -> io::Result<CursorGuard> {
        Err(unsupported())
    }

    pub fn hide(&mut self) -> io::Result<()> {
        Err(unsupported())
    }

    pub fn warp(&self, _x: f64, _y: f64) -> io::Result<()> {
        Err(unsupported())
    }
}

impl Drop for CursorGuard {
    fn drop(&mut self) {
        // Kerangka: tidak ada yang dipulihkan karena tidak pernah ada yang diubah.
    }
}

/// Posisi kursor global (koordinat layar, titik).
pub fn position() -> io::Result<(f64, f64)> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_is_unsupported() {
        assert_eq!(
            CursorGuard::freeze().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(position().unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}
