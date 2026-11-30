//! Pengamat sesi Linux (`SessionWatch`) lewat logind di bus SISTEM D-Bus (zbus blocking).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `session::Watch::new() -> io::Result<Watch>`  (impl `SessionWatch`)
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Sumber: sinyal `Lock`/`Unlock` pada objek sesi proses ini (`GetSessionByPID`, cadangan
//! `XDG_SESSION_ID`) dan `PrepareForSleep(bool)` pada `org.freedesktop.login1.Manager` (true ->
//! `WillSleep`, false -> `DidWake`); pemetaannya murni di [`map_signal`]. Sesi yang tak ditemukan
//! tidak menggagalkan `new()` (hanya tidur/bangun yang diamati).
//! `new()` mengembalikan `Err` cepat tanpa bus sistem/logind (batas waktu panggilan 5 detik) dan non-Linux;
//! `lib.rs` lalu memakai komponen nol. `watch` memakai dua utas latar (sesi, manager) yang berhenti saat
//! `send` gagal (diketahui pada sinyal berikutnya) atau koneksi putus.

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::{SessionEvent, SessionWatch};

/// Memetakan sinyal logind ke peristiwa port (murni). `sleeping` = argumen `PrepareForSleep`.
pub fn map_signal(member: &str, sleeping: Option<bool>) -> Option<SessionEvent> {
    match (member, sleeping) {
        ("Lock", _) => Some(SessionEvent::Locked),
        ("Unlock", _) => Some(SessionEvent::Unlocked),
        ("PrepareForSleep", Some(true)) => Some(SessionEvent::WillSleep),
        ("PrepareForSleep", Some(false)) => Some(SessionEvent::DidWake),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod logind {
    use std::io;
    use std::time::Duration;
    use zbus::blocking::{connection::Builder, Connection, Proxy};

    pub const DEST: &str = "org.freedesktop.login1";
    pub const MANAGER_PATH: &str = "/org/freedesktop/login1";
    pub const MANAGER_IFACE: &str = "org.freedesktop.login1.Manager";

    pub fn err(e: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!("logind: {e}"))
    }

    pub fn manager(conn: &Connection) -> io::Result<Proxy<'static>> {
        Proxy::new(conn, DEST, MANAGER_PATH, MANAGER_IFACE).map_err(err)
    }

    /// Bus sistem + logind terjangkau (satu panggilan `ListSessions` memastikannya; mengaktifkan
    /// layanan bila bisa diaktifkan). Panggilan metode dibatasi 5 detik.
    pub fn connect() -> io::Result<Connection> {
        let conn = Builder::system()
            .and_then(|b| b.method_timeout(Duration::from_secs(5)).build())
            .map_err(err)?;
        manager(&conn)?
            .call_method("ListSessions", &())
            .map_err(err)?;
        Ok(conn)
    }
}

pub struct Watch {
    #[cfg(target_os = "linux")]
    conn: zbus::blocking::Connection,
    #[cfg(target_os = "linux")]
    session: Option<zbus::zvariant::OwnedObjectPath>,
}

impl Watch {
    #[cfg(target_os = "linux")]
    pub fn new() -> io::Result<Watch> {
        let conn = logind::connect()?;
        let mgr = logind::manager(&conn)?;
        let by_pid: Result<zbus::zvariant::OwnedObjectPath, _> =
            mgr.call("GetSessionByPID", &(std::process::id(),));
        let session = by_pid.ok().or_else(|| {
            let id = std::env::var("XDG_SESSION_ID")
                .ok()
                .filter(|s| !s.is_empty())?;
            mgr.call("GetSession", &(id,)).ok()
        });
        Ok(Watch { conn, session })
    }

    /// Non-Linux: tidak ada logind; pemanggil memakai komponen nol.
    #[cfg(not(target_os = "linux"))]
    pub fn new() -> io::Result<Watch> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "session: logind hanya di Linux",
        ))
    }
}

#[cfg(target_os = "linux")]
fn pump(proxy: zbus::blocking::Proxy<'static>, events: Sender<SessionEvent>) {
    let Ok(signals) = proxy.receive_all_signals() else {
        return;
    };
    for msg in signals {
        let header = msg.header();
        let Some(member) = header.member() else {
            continue;
        };
        let arg = msg.body().deserialize::<bool>().ok();
        if let Some(ev) = map_signal(member.as_str(), arg) {
            if events.send(ev).is_err() {
                return;
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl SessionWatch for Watch {
    fn watch(&self, events: Sender<SessionEvent>) {
        use zbus::blocking::Proxy;
        if let Some(path) = &self.session {
            if let Ok(p) = Proxy::new(
                &self.conn,
                logind::DEST,
                path.clone(),
                "org.freedesktop.login1.Session",
            ) {
                let tx = events.clone();
                let _ = std::thread::Builder::new()
                    .name("logind-session".into())
                    .spawn(move || pump(p, tx));
            }
        }
        if let Ok(p) = logind::manager(&self.conn) {
            let _ = std::thread::Builder::new()
                .name("logind-sleep".into())
                .spawn(move || pump(p, events));
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl SessionWatch for Watch {
    fn watch(&self, _events: Sender<SessionEvent>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_map_to_session_events() {
        assert_eq!(map_signal("Lock", None), Some(SessionEvent::Locked));
        assert_eq!(map_signal("Unlock", None), Some(SessionEvent::Unlocked));
        assert_eq!(
            map_signal("PrepareForSleep", Some(true)),
            Some(SessionEvent::WillSleep)
        );
        assert_eq!(
            map_signal("PrepareForSleep", Some(false)),
            Some(SessionEvent::DidWake)
        );
        assert_eq!(map_signal("PrepareForSleep", None), None);
        assert_eq!(map_signal("SessionNew", Some(true)), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh wadah tanpa logind: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_session_new_fails_fast_without_logind() {
        let t = std::time::Instant::now();
        // Wadah uji tidak punya bus sistem/logind (GF-X11.9 untuk logind nyata).
        if Watch::new().is_ok() {
            panic!("wadah uji seharusnya tanpa logind");
        }
        assert!(
            t.elapsed() < std::time::Duration::from_secs(6),
            "{:?}",
            t.elapsed()
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn host_new_is_err() {
        assert!(Watch::new().is_err());
    }
}
