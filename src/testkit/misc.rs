//! `FixedMonitors`, `ManualSession`, `GrantedPermissions`, `NoPower` (murni).

use super::lock;
use crate::ports::{
    MonitorProvider, OsPermissions, PermKind, PermState, PermStatus, PowerHint, SessionEvent,
    SessionWatch,
};
use crate::proto::MonitorInfo;
use std::io;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------- monitor

struct MonState {
    monitors: Vec<MonitorInfo>,
    watchers: Vec<Sender<()>>,
    fail: bool,
}

pub struct FixedMonitors {
    shared: Arc<Mutex<MonState>>,
}

#[derive(Clone)]
pub struct MonitorsHandle {
    shared: Arc<Mutex<MonState>>,
}

impl FixedMonitors {
    pub fn new(monitors: Vec<MonitorInfo>) -> Self {
        Self {
            shared: Arc::new(Mutex::new(MonState {
                monitors,
                watchers: Vec::new(),
                fail: false,
            })),
        }
    }

    /// Satu monitor utama 1920x1080 di (0,0), skala 1.0.
    pub fn single() -> Self {
        Self::new(vec![monitor("m0", 0, 0, 1920, 1080, true)])
    }

    pub fn handle(&self) -> MonitorsHandle {
        MonitorsHandle {
            shared: self.shared.clone(),
        }
    }
}

/// Pembantu membuat `MonitorInfo` skala 1.0.
pub fn monitor(id: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
    MonitorInfo {
        id: id.into(),
        x,
        y,
        w,
        h,
        scale_milli: 1000,
        primary,
    }
}

impl MonitorProvider for FixedMonitors {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        let s = lock(&self.shared);
        if s.fail {
            return Err(io::Error::other("injected monitor failure"));
        }
        Ok(s.monitors.clone())
    }

    fn watch(&self, changed: Sender<()>) {
        lock(&self.shared).watchers.push(changed);
    }
}

impl MonitorsHandle {
    /// Ganti daftar lalu beri tahu semua watcher (yang penerimanya sudah dibuang dilepas).
    pub fn set(&self, monitors: Vec<MonitorInfo>) {
        let mut s = lock(&self.shared);
        s.monitors = monitors;
        s.watchers.retain(|w| w.send(()).is_ok());
    }

    /// Beri tahu watcher tanpa mengubah daftar.
    pub fn notify(&self) {
        lock(&self.shared).watchers.retain(|w| w.send(()).is_ok());
    }

    pub fn set_fail(&self, fail: bool) {
        lock(&self.shared).fail = fail;
    }

    pub fn watcher_count(&self) -> usize {
        lock(&self.shared).watchers.len()
    }
}

// ---------------------------------------------------------------- sesi

pub struct ManualSession {
    shared: Arc<Mutex<Vec<Sender<SessionEvent>>>>,
}

#[derive(Clone)]
pub struct SessionHandle {
    shared: Arc<Mutex<Vec<Sender<SessionEvent>>>>,
}

impl ManualSession {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn handle(&self) -> SessionHandle {
        SessionHandle {
            shared: self.shared.clone(),
        }
    }
}

impl Default for ManualSession {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionWatch for ManualSession {
    fn watch(&self, events: Sender<SessionEvent>) {
        lock(&self.shared).push(events);
    }
}

impl SessionHandle {
    pub fn emit(&self, event: SessionEvent) {
        lock(&self.shared).retain(|w| w.send(event).is_ok());
    }

    pub fn watcher_count(&self) -> usize {
        lock(&self.shared).len()
    }
}

// ---------------------------------------------------------------- izin

pub struct GrantedPermissions {
    requests: Arc<Mutex<Vec<PermKind>>>,
}

#[derive(Clone)]
pub struct PermissionsHandle {
    requests: Arc<Mutex<Vec<PermKind>>>,
}

impl GrantedPermissions {
    pub fn new() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn handle(&self) -> PermissionsHandle {
        PermissionsHandle {
            requests: self.requests.clone(),
        }
    }
}

impl Default for GrantedPermissions {
    fn default() -> Self {
        Self::new()
    }
}

impl OsPermissions for GrantedPermissions {
    fn status(&self) -> PermStatus {
        PermStatus::uniform(PermState::Granted)
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        lock(&self.requests).push(which);
        Ok(())
    }
}

impl PermissionsHandle {
    pub fn requests(&self) -> Vec<PermKind> {
        lock(&self.requests).clone()
    }
}

// ---------------------------------------------------------------- daya

/// `PowerHint` tanpa efek; `hold_active` mengembalikan penjaga kosong.
pub struct NoPower;

impl PowerHint for NoPower {
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        Box::new(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, TryRecvError};

    #[test]
    fn monitors_swap_and_notify() {
        let m = FixedMonitors::single();
        let h = m.handle();
        let (tx, rx) = channel();
        m.watch(tx);
        assert_eq!(m.monitors().unwrap().len(), 1);
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Empty);
        h.set(vec![
            monitor("a", 0, 0, 10, 10, true),
            monitor("b", 10, 0, 10, 10, false),
        ]);
        rx.try_recv().unwrap();
        assert_eq!(m.monitors().unwrap().len(), 2);
        h.set_fail(true);
        assert!(m.monitors().is_err());
        drop(rx);
        h.notify();
        assert_eq!(h.watcher_count(), 0);
    }

    #[test]
    fn session_events_reach_watchers() {
        let s = ManualSession::new();
        let h = s.handle();
        let (tx, rx) = channel();
        s.watch(tx);
        h.emit(SessionEvent::Locked);
        h.emit(SessionEvent::DidWake);
        assert_eq!(rx.try_recv().unwrap(), SessionEvent::Locked);
        assert_eq!(rx.try_recv().unwrap(), SessionEvent::DidWake);
        drop(rx);
        h.emit(SessionEvent::Unlocked);
        assert_eq!(h.watcher_count(), 0);
    }

    #[test]
    fn permissions_granted_and_requests_recorded() {
        let p = GrantedPermissions::new();
        let h = p.handle();
        let st = p.status();
        assert_eq!(st.post_events, PermState::Granted);
        assert_eq!(st.pasteboard, PermState::Granted);
        p.request(PermKind::Accessibility).unwrap();
        p.request(PermKind::Bluetooth).unwrap();
        assert_eq!(h.requests(), [PermKind::Accessibility, PermKind::Bluetooth]);
    }

    #[test]
    fn no_power_guard_drops_cleanly() {
        let guard = NoPower.hold_active("tes");
        drop(guard);
    }
}
