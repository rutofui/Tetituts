//! Status izin OS. Windows tidak punya TCC; UIPI dilaporkan lewat galat dispatch (T-5).
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `permissions::Os::new() -> io::Result<Os>` (impl `OsPermissions`).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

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
        PermStatus {
            post_events: PermState::Granted,
            listen_events: PermState::Granted,
            accessibility: PermState::Granted,
            local_network: PermState::NotApplicable,
            bluetooth: PermState::Unknown,
            pasteboard: PermState::NotApplicable,
        }
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        // Tidak ada dialog izin di Windows untuk tiga izin pertama: tidak ada yang diminta.
        match which {
            PermKind::PostEvents | PermKind::ListenEvents | PermKind::Accessibility => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "permissions: tidak berlaku di Windows",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_matches_design() {
        let s = Os::new().unwrap().status();
        assert_eq!(s.post_events, PermState::Granted);
        assert_eq!(s.listen_events, PermState::Granted);
        assert_eq!(s.accessibility, PermState::Granted);
        assert_eq!(s.local_network, PermState::NotApplicable);
        assert_eq!(s.bluetooth, PermState::Unknown);
        assert_eq!(
            Os::new()
                .unwrap()
                .request(PermKind::Bluetooth)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
}
