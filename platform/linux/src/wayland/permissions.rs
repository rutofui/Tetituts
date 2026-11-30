//! Izin OS wayland (WS-72 S-MON).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `wayland::permissions::Os::new() -> io::Result<Os>`  (impl `OsPermissions`)
//!
//! Wayland tidak punya izin persisten yang bisa dibaca (tanpa model TCC). Persetujuan diberikan lewat
//! dialog portal saat sesi dibuat (capture/inject). Karena itu `status()` hanya melaporkan
//! KETERSEDIAAN antarmuka portal (properti `version` di `org.freedesktop.portal.Desktop`):
//! - `PostEvents`   <- `org.freedesktop.portal.RemoteDesktop`
//! - `ListenEvents` <- `org.freedesktop.portal.InputCapture`
//!   tersedia -> `NotDetermined` (tidak ada cara membaca persetujuan sebelumnya; dialog muncul saat sesi dibuat);
//!   tidak ada antarmuka -> `NotApplicable` (portal/compositor ini tak mendukung); bus tak terjangkau -> `Unknown`.
//! - `Pasteboard`: `NotApplicable`. Clipboard WS-72 hanya jalur data-control (C1, tanpa izin); jalur portal
//!   Clipboard (C2, persetujuan dalam sesi RemoteDesktop) belum dikerjakan (keputusan Opus WS-72 D-3).
//! - `Accessibility`, `LocalNetwork`, `Bluetooth`: `NotApplicable` (sama seperti x11).
//!
//! Probe D-Bus berjalan di utas latar yang dimulai `new()` (tidak memblokir); selama belum selesai
//! `status()` mengembalikan `Unknown` untuk dua jenis portal. Hasil probe tidak diulang (ponytail:
//! sekali per proses; tambahkan probe ulang bila portal belum hidup saat startup terbukti masalah).
//!
//! `request(which)`: tidak membuka dialog sendiri (dialog muncul saat capture/inject membuat sesi).
//! `PostEvents`/`ListenEvents` -> `Ok(())` tanpa efek; jenis lain -> `Err(Unsupported)`.

use std::io;
use std::sync::{Arc, Mutex};
use tetituts::ports::{OsPermissions, PermKind, PermState, PermStatus};

/// Hasil probe satu antarmuka portal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum Probe {
    /// Antarmuka ada, dengan `version`.
    Version(u32),
    /// Bus terjangkau tetapi antarmuka tidak ada.
    Missing,
    /// Bus/portal tak terjangkau.
    Unreachable,
}

/// Hasil probe dua antarmuka portal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Probes {
    pub input_capture: Probe,
    pub remote_desktop: Probe,
}

fn map_probe(p: Probe) -> PermState {
    match p {
        Probe::Version(v) if v >= 1 => PermState::NotDetermined,
        Probe::Version(_) | Probe::Missing => PermState::NotApplicable,
        Probe::Unreachable => PermState::Unknown,
    }
}

/// `None` = probe belum selesai.
pub(crate) fn status_from(p: Option<Probes>) -> PermStatus {
    let (l, r) = match p {
        Some(p) => (map_probe(p.input_capture), map_probe(p.remote_desktop)),
        None => (PermState::Unknown, PermState::Unknown),
    };
    PermStatus {
        post_events: r,
        listen_events: l,
        accessibility: PermState::NotApplicable,
        local_network: PermState::NotApplicable,
        bluetooth: PermState::NotApplicable,
        pasteboard: PermState::NotApplicable,
    }
}

pub struct Os {
    probes: Arc<Mutex<Option<Probes>>>,
}

#[cfg(target_os = "linux")]
fn probe_all() -> Probes {
    use zbus::blocking::{Connection, Proxy};
    let Ok(conn) = Connection::session() else {
        let u = Probe::Unreachable;
        return Probes {
            input_capture: u,
            remote_desktop: u,
        };
    };
    let one = |iface: &'static str| {
        match Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            iface,
        )
        .and_then(|p| p.get_property::<u32>("version"))
        {
            Ok(v) => Probe::Version(v),
            // Antarmuka tak dikenal / properti tak ada; sambungan sendiri sudah terbukti hidup.
            Err(_) => Probe::Missing,
        }
    };
    Probes {
        input_capture: one("org.freedesktop.portal.InputCapture"),
        remote_desktop: one("org.freedesktop.portal.RemoteDesktop"),
    }
}

impl Os {
    pub fn new() -> io::Result<Os> {
        let probes = Arc::new(Mutex::new(None));
        #[cfg(target_os = "linux")]
        {
            let slot = probes.clone();
            std::thread::Builder::new()
                .name("wl-perm-probe".into())
                .spawn(move || {
                    let p = probe_all();
                    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
                })?;
        }
        Ok(Os { probes })
    }
}

impl OsPermissions for Os {
    fn status(&self) -> PermStatus {
        let p = *self.probes.lock().unwrap_or_else(|e| e.into_inner());
        if cfg!(target_os = "linux") {
            status_from(p)
        } else {
            PermStatus::uniform(PermState::NotApplicable)
        }
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        match which {
            PermKind::PostEvents | PermKind::ListenEvents => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "permissions: tidak ada izin OS untuk jenis ini di Wayland",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Probe = Probe::Version(1);

    #[test]
    fn mapping_available_missing_unreachable() {
        assert_eq!(map_probe(Probe::Version(2)), PermState::NotDetermined);
        assert_eq!(map_probe(Probe::Version(0)), PermState::NotApplicable);
        assert_eq!(map_probe(Probe::Missing), PermState::NotApplicable);
        assert_eq!(map_probe(Probe::Unreachable), PermState::Unknown);
    }

    #[test]
    fn status_assigns_each_kind_to_its_portal() {
        let s = status_from(Some(Probes {
            input_capture: V,
            remote_desktop: Probe::Unreachable,
        }));
        assert_eq!(s.listen_events, PermState::NotDetermined);
        assert_eq!(s.post_events, PermState::Unknown);
        assert_eq!(s.pasteboard, PermState::NotApplicable);
        assert_eq!(s.accessibility, PermState::NotApplicable);
        assert_eq!(s.local_network, PermState::NotApplicable);
        assert_eq!(s.bluetooth, PermState::NotApplicable);
    }

    #[test]
    fn status_before_probe_is_unknown_for_portals() {
        let s = status_from(None);
        assert_eq!(
            (s.post_events, s.listen_events, s.pasteboard),
            (
                PermState::Unknown,
                PermState::Unknown,
                PermState::NotApplicable
            )
        );
    }

    #[test]
    fn request_kinds() {
        let o = Os::new().unwrap();
        assert!(o.request(PermKind::PostEvents).is_ok());
        assert!(o.request(PermKind::ListenEvents).is_ok());
        for k in [
            PermKind::Pasteboard,
            PermKind::Accessibility,
            PermKind::LocalNetwork,
            PermKind::Bluetooth,
        ] {
            assert_eq!(o.request(k).unwrap_err().kind(), io::ErrorKind::Unsupported);
        }
    }

    #[test]
    fn status_does_not_block() {
        let o = Os::new().unwrap();
        let _ = o.status();
    }
}
