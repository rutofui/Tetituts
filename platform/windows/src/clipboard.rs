//! Clipboard Windows (teks Unicode, daftar berkas, pendengar perubahan).
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `clipboard::System::new(opts: &AdapterOpts) -> io::Result<System>` (impl `ClipboardBackend`). Tanpa `named`.
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use crate::AdapterOpts;
use std::io;
use std::path::PathBuf;
use tetituts::ports::{ClipCaps, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend};

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what}: belum diimplementasikan (kerangka WS-01)"),
    )
}

pub struct System {
    _profile: String,
}

impl System {
    pub fn new(opts: &AdapterOpts) -> io::Result<System> {
        Ok(System {
            _profile: opts.profile.clone(),
        })
    }
}

impl ClipboardBackend for System {
    fn caps(&self) -> ClipCaps {
        ClipCaps::default()
    }

    fn change_token(&self) -> u64 {
        0
    }

    fn peek(&self) -> io::Result<ClipMeta> {
        Err(unsupported("clipboard"))
    }

    fn read(&self) -> io::Result<ClipRead> {
        Err(unsupported("clipboard"))
    }

    fn write_text(&mut self, _text: &str, _expect: u64) -> Result<u64, ClipWriteError> {
        Err(ClipWriteError::Io(unsupported("clipboard")))
    }

    fn write_files(&mut self, _paths: &[PathBuf], _expect: u64) -> Result<u64, ClipWriteError> {
        Err(ClipWriteError::Io(unsupported("clipboard")))
    }

    fn clear_if_token(&mut self, _token: u64) -> io::Result<bool> {
        Err(unsupported("clipboard"))
    }
}
