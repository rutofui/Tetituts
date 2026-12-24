//! Izin OS wayland (WS-72 S-MON).
//!
//! KONSTRUKTOR BEKU: `wayland::permissions::Os::new() -> io::Result<Os>`  (impl `OsPermissions`)
//!
//! Wayland tidak punya izin persisten yang bisa dibaca (tanpa model TCC). Persetujuan diberikan lewat
//! dialog portal saat sesi dibuat (capture/inject). Karena itu `status()` hanya melaporkan
//! KETERSEDIAAN antarmuka portal (properti `version` di `org.freedesktop.portal.Desktop`):
//! - `PostEvents`   <- `org.freedesktop.portal.RemoteDesktop` v2+ (ConnectToEIS)
//! - `ListenEvents` <- `org.freedesktop.portal.InputCapture`
//!   tersedia -> `NotDetermined` (tidak ada cara membaca persetujuan sebelumnya; dialog muncul saat sesi dibuat);
//!   tidak ada antarmuka -> `NotApplicable` (portal/compositor ini tak mendukung); bus tak terjangkau -> `Unknown`.
//! - `Pasteboard`: `NotApplicable`. Clipboard memakai data-control atau akses yang diberikan
//!   dalam sesi RemoteDesktop. Ketersediaan aktual berasal dari backend clipboard.
//! - `Accessibility`, `LocalNetwork`, `Bluetooth`: `NotApplicable` (sama seperti x11).
//!
//! Probe D-Bus berjalan di utas latar yang dimulai `new()` (tidak memblokir); selama belum selesai
//! `status()` mengembalikan `Unknown` untuk dua jenis portal sampai hasil pertama tersedia.
//! Probe diulang di latar agar permulaan yang lambat atau pergantian portal terdeteksi.
//!
//! `request(which)`: tidak membuka dialog sendiri (dialog muncul saat capture/inject membuat sesi).
//! `PostEvents`/`ListenEvents` -> `Ok(())` tanpa efek; jenis lain -> `Err(Unsupported)`.

use std::io;
#[cfg(target_os = "linux")]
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

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn map_probe(p: Probe, minimum_version: u32) -> PermState {
    match p {
        Probe::Version(v) if v >= minimum_version => PermState::NotDetermined,
        Probe::Version(_) | Probe::Missing => PermState::NotApplicable,
        Probe::Unreachable => PermState::Unknown,
    }
}

/// `None` = probe belum selesai.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn status_from(p: Option<Probes>) -> PermStatus {
    let (l, r) = match p {
        Some(p) => (
            map_probe(p.input_capture, 1),
            map_probe(p.remote_desktop, super::REMOTE_DESKTOP_MIN_VERSION),
        ),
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
    #[cfg(target_os = "linux")]
    probes: Arc<Mutex<Cache>>,
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct Cache {
    result: Option<Probes>,
    checked: Option<std::time::Instant>,
    running: bool,
}

#[cfg(target_os = "linux")]
fn probe_all() -> Probes {
    use super::portal_wait::{bounded, STARTUP};
    use zbus::{Connection, Proxy};

    async fn one(conn: &Connection, iface: &'static str) -> Probe {
        let proxy = Proxy::new(
            conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            iface,
        )
        .await;
        let result = match proxy {
            Ok(proxy) => proxy.get_property::<u32>("version").await,
            Err(error) => Err(error),
        };
        match result {
            Ok(version) => Probe::Version(version),
            Err(zbus::Error::InterfaceNotFound) => Probe::Missing,
            Err(zbus::Error::MethodError(name, ..))
                if name.ends_with("UnknownInterface") || name.ends_with("UnknownProperty") =>
            {
                Probe::Missing
            }
            Err(zbus::Error::FDO(error))
                if matches!(
                    *error,
                    zbus::fdo::Error::UnknownInterface(_) | zbus::fdo::Error::UnknownProperty(_)
                ) =>
            {
                Probe::Missing
            }
            Err(_) => Probe::Unreachable,
        }
    }
    zbus::block_on(bounded(STARTUP, async {
        let conn = Connection::session().await.map_err(io::Error::other)?;
        let (input_capture, remote_desktop) = futures_lite::future::zip(
            one(&conn, "org.freedesktop.portal.InputCapture"),
            one(&conn, "org.freedesktop.portal.RemoteDesktop"),
        )
        .await;
        Ok(Probes {
            input_capture,
            remote_desktop,
        })
    }))
    .unwrap_or(Probes {
        input_capture: Probe::Unreachable,
        remote_desktop: Probe::Unreachable,
    })
}

impl Os {
    pub fn new() -> io::Result<Os> {
        let os = Os {
            #[cfg(target_os = "linux")]
            probes: Arc::default(),
        };
        #[cfg(target_os = "linux")]
        os.refresh(false)?;
        Ok(os)
    }

    #[cfg(target_os = "linux")]
    fn refresh(&self, requested: bool) -> io::Result<()> {
        use std::time::{Duration, Instant};
        let mut cache = self.probes.lock().unwrap_or_else(|e| e.into_inner());
        if cache.running
            || (!requested
                && cache
                    .checked
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(30)))
        {
            return Ok(());
        }
        cache.running = true;
        let slot = self.probes.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("wl-perm-probe".into())
            .spawn(move || {
                let p = probe_all();
                let mut cache = slot.lock().unwrap_or_else(|e| e.into_inner());
                cache.checked = Some(Instant::now());
                cache.result = Some(p);
                cache.running = false;
            })
        {
            cache.running = false;
            return Err(error);
        }
        Ok(())
    }
}

impl OsPermissions for Os {
    fn status(&self) -> PermStatus {
        #[cfg(target_os = "linux")]
        {
            let _ = self.refresh(false);
            status_from(self.probes.lock().unwrap_or_else(|e| e.into_inner()).result)
        }
        #[cfg(not(target_os = "linux"))]
        PermStatus::uniform(PermState::NotApplicable)
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        match which {
            PermKind::PostEvents | PermKind::ListenEvents => {
                #[cfg(target_os = "linux")]
                self.refresh(true)?;
                Ok(())
            }
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "System permissions: this permission is unavailable on Wayland",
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
        assert_eq!(map_probe(Probe::Version(2), 2), PermState::NotDetermined);
        assert_eq!(map_probe(Probe::Version(0), 1), PermState::NotApplicable);
        assert_eq!(map_probe(Probe::Missing, 1), PermState::NotApplicable);
        assert_eq!(map_probe(Probe::Unreachable, 1), PermState::Unknown);
    }

    #[test]
    fn only_remote_desktop_needs_version_two_for_eis() {
        let s = status_from(Some(Probes {
            input_capture: V,
            remote_desktop: V,
        }));
        assert_eq!(s.listen_events, PermState::NotDetermined);
        assert_eq!(s.post_events, PermState::NotApplicable);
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
