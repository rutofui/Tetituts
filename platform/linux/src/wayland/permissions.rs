//! Izin OS wayland. Kerangka WS-01: `status()` semua `NotApplicable` (tanpa model izin ala TCC),
//! `request` -> `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `wayland::permissions::Os::new() -> io::Result<Os>`  (impl `OsPermissions`)
//! Pengisi: WS-72. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use tetituts::ports::{OsPermissions, PermKind, PermState, PermStatus};

pub struct Os {
    _private: (),
}

impl Os {
    pub fn new() -> io::Result<Os> {
        Ok(Os { _private: () })
    }
}

impl OsPermissions for Os {
    fn status(&self) -> PermStatus {
        PermStatus::uniform(PermState::NotApplicable)
    }

    fn request(&self, _which: PermKind) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "permissions: belum diimplementasikan (kerangka WS-01)",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_status_and_request() {
        let o = Os::new().unwrap();
        assert_eq!(o.status(), PermStatus::uniform(PermState::NotApplicable));
        assert_eq!(
            o.request(PermKind::PostEvents).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
