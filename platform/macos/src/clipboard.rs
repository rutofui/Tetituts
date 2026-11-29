//! Clipboard macOS (`ClipboardBackend`, NSPasteboard). KERANGKA WS-01; isi dari WS-21.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01):
//! `clipboard::System::new(opts: &AdapterOpts) -> io::Result<System>` (pasteboard umum);
//! `clipboard::System::named(name: &str, opts: &AdapterOpts) -> io::Result<System>` (pasteboard bernama,
//! untuk tes WS-21). Struct `System` mengimplementasikan `ClipboardBackend`.
//! Pengisi: WS-21. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Kerangka: `caps()` = `ClipCaps::default()`, `change_token()` = 0, sisanya `Unsupported`.

use crate::AdapterOpts;
use std::io;
use std::path::PathBuf;
use tetituts::ports::{ClipCaps, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend};

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "clipboard: belum diimplementasikan (kerangka WS-01)",
    )
}

#[derive(Debug)]
pub struct System {
    /// `None` = pasteboard umum.
    name: Option<String>,
    profile: String,
}

impl System {
    pub fn new(opts: &AdapterOpts) -> io::Result<System> {
        Ok(System {
            name: None,
            profile: opts.profile.clone(),
        })
    }

    pub fn named(name: &str, opts: &AdapterOpts) -> io::Result<System> {
        Ok(System {
            name: Some(name.to_string()),
            profile: opts.profile.clone(),
        })
    }

    /// Nama pasteboard bernama (`None` = umum).
    pub fn pasteboard_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn profile(&self) -> &str {
        &self.profile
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
    fn constructors_and_skeleton_behaviour() {
        let opts = AdapterOpts::new("p");
        let g = System::new(&opts).unwrap();
        assert_eq!(g.pasteboard_name(), None);
        let mut n = System::named("tetituts-uji", &opts).unwrap();
        assert_eq!(n.pasteboard_name(), Some("tetituts-uji"));
        assert_eq!(n.profile(), "p");
        assert_eq!(n.caps(), ClipCaps::default());
        assert_eq!(n.change_token(), 0);
        assert_eq!(n.peek().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(n.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(matches!(n.write_text("x", 0), Err(ClipWriteError::Io(_))));
        assert!(matches!(n.write_files(&[], 0), Err(ClipWriteError::Io(_))));
        assert!(n.clear_if_token(0).is_err());
    }
}
