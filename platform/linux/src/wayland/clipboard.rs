//! Clipboard wayland. Kerangka WS-01: `caps()` = `ClipCaps::default()`, token 0, operasi lain
//! `Unsupported` (tambahan kontrak G-0b; diisi WS-72).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `wayland::clipboard::System::new(opts: &AdapterOpts) -> io::Result<System>`
//! (impl `ClipboardBackend`)
//! Pengisi: WS-72. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use crate::AdapterOpts;
use std::io;
use std::path::PathBuf;
use tetituts::ports::{ClipCaps, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend};

pub struct System {
    /// Nama profil, bagian penanda asal clipboard (dipakai pengisi).
    #[allow(dead_code)]
    profile: String,
}

impl System {
    pub fn new(opts: &AdapterOpts) -> io::Result<System> {
        Ok(System {
            profile: opts.profile.clone(),
        })
    }
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "clipboard: belum diimplementasikan (kerangka WS-01)",
    )
}

impl ClipboardBackend for System {
    fn caps(&self) -> ClipCaps {
        ClipCaps::default()
    }

    fn change_token(&self) -> u64 {
        0
    }

    fn peek(&self) -> io::Result<ClipMeta> {
        Err(unsupported())
    }

    fn read(&self) -> io::Result<ClipRead> {
        Err(unsupported())
    }

    fn write_text(&mut self, _text: &str, _expect: u64) -> Result<u64, ClipWriteError> {
        Err(ClipWriteError::Io(unsupported()))
    }

    fn write_files(&mut self, _paths: &[PathBuf], _expect: u64) -> Result<u64, ClipWriteError> {
        Err(ClipWriteError::Io(unsupported()))
    }

    fn clear_if_token(&mut self, _token: u64) -> io::Result<bool> {
        Err(unsupported())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_caps_and_errors() {
        let mut s = System::new(&AdapterOpts::new("tes")).unwrap();
        assert_eq!(s.caps(), ClipCaps::default());
        assert_eq!(s.change_token(), 0);
        assert_eq!(s.peek().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(s.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(matches!(s.write_text("x", 0), Err(ClipWriteError::Io(_))));
        assert!(matches!(s.write_files(&[], 0), Err(ClipWriteError::Io(_))));
        assert!(s.clear_if_token(0).is_err());
    }
}
