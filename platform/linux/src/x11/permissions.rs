//! Izin OS x11. X11 tidak punya model izin ala TCC; yang bisa dilaporkan jujur hanyalah ketersediaan
//! ekstensi: `post_events` = XTEST ada, `listen_events` = XInput 2 ada (`Granted`; tidak ada ->
//! `Denied`; server tak terjangkau -> `Unknown`). `accessibility`, `local_network`, `pasteboard` =
//! `NotApplicable`, `bluetooth` = `Unknown` (seperti Windows). `request`: tiga izin input tidak punya
//! dialog (kembali `Ok`, seperti Windows); sisanya `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `x11::permissions::Os::new() -> io::Result<Os>`  (impl `OsPermissions`)
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use tetituts::ports::{OsPermissions, PermKind, PermState, PermStatus};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::ConnectionExt as _;

pub struct Os {
    /// `(xtest ada, xinput2 ada)`; `None` = server tak terjangkau saat probe.
    probe: Option<(bool, bool)>,
}

/// Probe sekali saat konstruksi (ketersediaan ekstensi tidak berubah selama server hidup).
fn probe() -> Option<(bool, bool)> {
    let display = std::env::var("DISPLAY").ok()?;
    let display = crate::x11::local_display(&display)?;
    let (conn, _) = x11rb::connect(Some(&display)).ok()?;
    let xtest = conn.query_extension(b"XTEST").ok()?.reply().ok()?.present;
    let xi2 = conn
        .xinput_xi_query_version(2, 0)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some();
    Some((xtest, xi2))
}

fn state(present: bool) -> PermState {
    if present {
        PermState::Granted
    } else {
        PermState::Denied
    }
}

fn status_from(probe: Option<(bool, bool)>) -> PermStatus {
    let (post, listen) = match probe {
        Some((xtest, xi2)) => (state(xtest), state(xi2)),
        None => (PermState::Unknown, PermState::Unknown),
    };
    PermStatus {
        post_events: post,
        listen_events: listen,
        accessibility: PermState::NotApplicable,
        local_network: PermState::NotApplicable,
        bluetooth: PermState::Unknown,
        pasteboard: PermState::NotApplicable,
    }
}

impl Os {
    pub fn new() -> io::Result<Os> {
        Ok(Os { probe: probe() })
    }
}

impl OsPermissions for Os {
    fn status(&self) -> PermStatus {
        status_from(self.probe)
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        match which {
            PermKind::PostEvents | PermKind::ListenEvents | PermKind::Accessibility => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "permissions: tidak berlaku di X11",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_maps_extension_presence() {
        let s = status_from(Some((true, false)));
        assert_eq!(s.post_events, PermState::Granted);
        assert_eq!(s.listen_events, PermState::Denied);
        assert_eq!(s.accessibility, PermState::NotApplicable);
        let u = status_from(None);
        assert_eq!(u.post_events, PermState::Unknown);
        assert_eq!(u.listen_events, PermState::Unknown);
    }

    #[test]
    fn request_input_kinds_ok_others_unsupported() {
        let o = Os { probe: None };
        assert!(o.request(PermKind::PostEvents).is_ok());
        assert_eq!(
            o.request(PermKind::Bluetooth).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_permissions_reports_extensions() {
        assert!(
            std::env::var_os("DISPLAY").is_some(),
            "DISPLAY tidak ada: tes ini wajib dijalankan di Xvfb"
        );
        let s = Os::new().unwrap().status();
        assert_eq!(s.post_events, PermState::Granted, "{s:?}");
        assert_eq!(s.listen_events, PermState::Granted, "{s:?}");
    }
}
