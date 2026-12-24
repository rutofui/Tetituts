//! Pengamat sesi Linux (`SessionWatch`) lewat logind di bus SISTEM D-Bus (zbus blocking).
//!
//! KONSTRUKTOR BEKU: `session::Watch::new() -> io::Result<Watch>`  (impl `SessionWatch`)
//!
//! Session, service ownership and sleep changes share one ordered subscription.
//! A missing or replaced logind service pauses input and clipboard sharing
//! until the user's foreground session can be confirmed again.

#[cfg(target_os = "linux")]
mod monitor;

use std::io;
use std::sync::mpsc::Sender;
use tetituts::ports::{SessionEvent, SessionWatch};

/// A StatusNotifier watcher alone is insufficient. X11 can also use GTK's
/// XEmbed fallback when a tray manager owns the current screen's selection.
/// Never probe XWayland for a native Wayland application.
#[cfg(target_os = "linux")]
pub fn has_tray_host(backend: crate::Backend) -> bool {
    use std::time::Duration;
    if backend == crate::Backend::None {
        return false;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    // Bound connection setup too. A broken session bus must never strand the
    // main window during startup or while deciding whether it is safe to hide.
    let probe = std::thread::Builder::new()
        .name("tetituts-tray-probe".into())
        .spawn(move || {
            if backend == crate::Backend::X11
                && x11rb::connect(None).is_ok_and(|(conn, screen)| {
                    selection_owned(&conn, format!("_NET_SYSTEM_TRAY_S{screen}").as_bytes())
                })
            {
                let _ = tx.send(true);
                return;
            }
            let ready = zbus::blocking::connection::Builder::session()
                .and_then(|b| b.method_timeout(Duration::from_millis(250)).build())
                .and_then(|c| indicator_host(&c))
                .unwrap_or(false);
            let _ = tx.send(ready);
        });
    probe.is_ok() && rx.recv_timeout(Duration::from_millis(350)).unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn selection_owned(conn: &x11rb::rust_connection::RustConnection, name: &[u8]) -> bool {
    use x11rb::protocol::xproto::ConnectionExt;
    conn.intern_atom(true, name)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .filter(|reply| reply.atom != x11rb::NONE)
        .and_then(|reply| conn.get_selection_owner(reply.atom).ok())
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|reply| reply.owner != x11rb::NONE)
}

#[cfg(target_os = "linux")]
fn indicator_host(conn: &zbus::blocking::Connection) -> zbus::Result<bool> {
    zbus::blocking::Proxy::new(
        conn,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    )?
    .get_property("IsStatusNotifierHostRegistered")
}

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

    #[cfg(test)]
    pub(crate) fn without_system_bus<T>(f: impl FnOnce() -> T) -> T {
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(v) => std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", v),
                    None => std::env::remove_var("DBUS_SYSTEM_BUS_ADDRESS"),
                }
            }
        }
        let _guard = Restore(std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS"));
        std::env::set_var(
            "DBUS_SYSTEM_BUS_ADDRESS",
            "unix:path=/nonexistent/tetituts-no-logind",
        );
        f()
    }
}

pub struct Watch {
    #[cfg(target_os = "linux")]
    conn: zbus::blocking::Connection,
}

impl Watch {
    #[cfg(target_os = "linux")]
    pub fn new() -> io::Result<Watch> {
        Ok(Self {
            conn: logind::connect()?,
        })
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
pub struct RetryingWatch;

#[cfg(target_os = "linux")]
fn start_monitor(mut initial: Option<Watch>, events: Sender<SessionEvent>) {
    let _ = std::thread::Builder::new()
        .name("logind-session".into())
        .spawn(move || loop {
            if let Some(watch) = initial.take().or_else(|| Watch::new().ok()) {
                let _ = monitor::monitor(&watch.conn, &events);
            }
            if events.send(SessionEvent::Locked).is_err() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        });
}

#[cfg(target_os = "linux")]
impl SessionWatch for RetryingWatch {
    fn requires_initial_state(&self) -> bool {
        true
    }
    fn watch(&self, events: Sender<SessionEvent>) {
        start_monitor(None, events);
    }
}

#[cfg(target_os = "linux")]
impl SessionWatch for Watch {
    fn requires_initial_state(&self) -> bool {
        true
    }
    fn watch(&self, events: Sender<SessionEvent>) {
        start_monitor(
            Some(Watch {
                conn: self.conn.clone(),
            }),
            events,
        );
    }
}

#[cfg(not(target_os = "linux"))]
impl SessionWatch for Watch {
    fn watch(&self, _events: Sender<SessionEvent>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires Xvfb"]
    fn xembed_needs_a_live_selection_owner() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt;
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].root;
        // Never claim the desktop's real tray selection.
        let name = format!("Tetituts-Test-Tray-{}", std::process::id());
        let name = name.as_bytes();
        assert!(!selection_owned(&conn, name));
        let atom = conn.intern_atom(false, name).unwrap().reply().unwrap().atom;
        assert!(!selection_owned(&conn, name));
        for owner in [root, x11rb::NONE] {
            conn.set_selection_owner(owner, atom, x11rb::CURRENT_TIME)
                .unwrap()
                .check()
                .unwrap();
            assert_eq!(selection_owned(&conn, name), owner == root);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires dbus-daemon for an isolated session bus"]
    fn tray_requires_a_host_and_not_only_a_watcher() {
        use std::io::{BufRead, BufReader};
        use std::process::{Child, Command, Stdio};
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        use zbus::blocking::connection::Builder;

        struct Bus(Child);
        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        struct Watcher(Arc<AtomicBool>);
        #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
        impl Watcher {
            #[zbus(property)]
            fn is_status_notifier_host_registered(&self) -> bool {
                self.0.load(Ordering::Acquire)
            }
        }
        let mut bus = Bus(Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap());
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let connect = || Builder::address(address.trim()).unwrap();
        let client = connect().build().unwrap();
        assert!(!indicator_host(&client).unwrap_or(false));
        let registered = Arc::new(AtomicBool::new(false));
        let _service = connect()
            .name("org.kde.StatusNotifierWatcher")
            .unwrap()
            .serve_at("/StatusNotifierWatcher", Watcher(registered.clone()))
            .unwrap()
            .build()
            .unwrap();
        for visible in [false, true, false] {
            registered.store(visible, Ordering::Release);
            assert_eq!(indicator_host(&client).unwrap(), visible);
        }
    }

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
        logind::without_system_bus(|| {
            let t = std::time::Instant::now();
            if Watch::new().is_ok() {
                panic!("wadah uji seharusnya tanpa logind");
            }
            assert!(
                t.elapsed() < std::time::Duration::from_secs(6),
                "{:?}",
                t.elapsed()
            );
        });
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn host_new_is_err() {
        assert!(Watch::new().is_err());
    }
}
