//! Lapisan OS injeksi Wayland (hanya Linux): sesi portal RemoteDesktop (ashpd) -> `ConnectToEIS` ->
//! reis `ei::Context` sebagai SENDER. Semua logika keputusan ada di inti murni `super`.
//!
//! Model utas: satu utas pekerja memegang sesi portal (tetap hidup sampai `Drop`), melakukan
//! handshake, lalu memompa event ei (DeviceAdded/Resumed/Paused/Removed/Disconnected) ke
//! `State` bersama. `dispatch` (utas pemanggil) menulis langsung ke buffer soket ei non-blok
//! di bawah kunci `State`; tidak pernah menunggu portal, dialog, atau soket.

use super::{avail_from, Avail, Cmd, DeviceDesc, Link, Phase, Rect};
use crate::wayland::{clipboard::portal, ei_io};
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, Session};
use reis::ei;
use reis::event::{Connection, Device, DeviceCapability, EiEvent, EiEventConverter};
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

fn ei_timestamp_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_micros().max(1);
    u64::try_from(elapsed).unwrap_or(u64::MAX)
}
use tetituts::proto::MonitorInfo;

#[cfg(test)]
mod portal_tests;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct State {
    closed: Option<io::ErrorKind>,
    established: bool,
    conn: Option<Connection>,
    /// Paralel: `descs[i]` mendeskripsikan `handles[i]`.
    descs: Vec<DeviceDesc>,
    handles: Vec<Device>,
    sequence: u32,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct OsLink {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl OsLink {
    pub(super) fn spawn(clipboard: Option<portal::Client>) -> io::Result<OsLink> {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (state.clone(), stop.clone());
        thread::Builder::new()
            .name("tetituts-wl-inject".into())
            .spawn(move || {
                let result = run(&s, &st, clipboard);
                let mut g = lock(&s);
                g.closed.get_or_insert(match result {
                    Ok(()) => io::ErrorKind::BrokenPipe,
                    Err(e) => e.kind(),
                });
                g.descs.clear();
                g.handles.clear();
                g.conn = None;
            })?;
        Ok(OsLink { state, stop })
    }
}

impl Drop for OsLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Link for OsLink {
    fn phase(&self) -> Phase {
        let g = lock(&self.state);
        if let Some(kind) = g.closed {
            Phase::Closed {
                kind,
                established: g.established,
            }
        } else if !g.established {
            Phase::Pending
        } else if g.descs.iter().any(|d| d.resumed) {
            Phase::Ready
        } else {
            Phase::Paused
        }
    }

    fn avail(&self, monitors: &[MonitorInfo]) -> Avail {
        avail_from(&lock(&self.state).descs, monitors)
    }

    fn send(&mut self, cmd: Cmd) -> io::Result<()> {
        let mut g = lock(&self.state);
        if let Some(kind) = g.closed {
            return Err(io::Error::new(kind, "wayland input: sesi ei ditutup"));
        }
        let conn = g
            .conn
            .clone()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        let idx = g
            .descs
            .iter()
            .position(|d| d.resumed && wants(d, &cmd))
            .ok_or_else(|| io::Error::other("Wayland input: no EI device is ready"))?;
        let dev = &g.handles[idx];
        let missing = || io::Error::other("wayland input: antarmuka device ei hilang");
        match cmd {
            Cmd::Key { code, press } => dev.interface::<ei::Keyboard>().ok_or_else(missing)?.key(
                code,
                if press {
                    ei::keyboard::KeyState::Press
                } else {
                    ei::keyboard::KeyState::Released
                },
            ),
            Cmd::Button { code, press } => {
                dev.interface::<ei::Button>().ok_or_else(missing)?.button(
                    code,
                    if press {
                        ei::button::ButtonState::Press
                    } else {
                        ei::button::ButtonState::Released
                    },
                )
            }
            Cmd::Motion { dx, dy } => dev
                .interface::<ei::Pointer>()
                .ok_or_else(missing)?
                .motion_relative(dx, dy),
            Cmd::Absolute { x, y } => dev
                .interface::<ei::PointerAbsolute>()
                .ok_or_else(missing)?
                .motion_absolute(x, y),
            Cmd::Scroll { dx, dy } => dev
                .interface::<ei::Scroll>()
                .ok_or_else(missing)?
                .scroll_discrete(dx, dy),
        }
        dev.device().frame(conn.serial(), ei_timestamp_us());
        match conn.flush() {
            Ok(()) => Ok(()),
            // Buffer soket penuh: sisa tetap di buffer reis dan terkirim pada flush berikut.
            Err(e) if io::Error::from(e).kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => {
                g.closed = Some(io::ErrorKind::BrokenPipe);
                Err(io::Error::new(io::ErrorKind::BrokenPipe, e))
            }
        }
    }
}

fn wants(d: &DeviceDesc, cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Key { .. } => d.keyboard,
        Cmd::Button { .. } => d.button,
        Cmd::Motion { .. } => d.pointer,
        Cmd::Absolute { .. } => d.pointer_absolute,
        Cmd::Scroll { .. } => d.scroll,
    }
}

// ---------------------------------------------------------------- pekerja

fn portal_err(e: ashpd::Error) -> io::Error {
    let kind = match &e {
        ashpd::Error::Response(_) => io::ErrorKind::PermissionDenied,
        ashpd::Error::RequiresVersion(..) | ashpd::Error::PortalNotFound(_) => {
            io::ErrorKind::Unsupported
        }
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, e.to_string())
}

/// Keep both interfaces on the same connection and the same consent dialog.
/// A missing Clipboard portal must never prevent RemoteDesktop from starting.
fn run(
    state: &Mutex<State>,
    stop: &AtomicBool,
    clipboard: Option<portal::Client>,
) -> io::Result<()> {
    let rd = zbus::block_on(RemoteDesktop::new()).map_err(portal_err)?;
    let session =
        Arc::new(zbus::block_on(rd.create_session(Default::default())).map_err(portal_err)?);
    let opened = zbus::block_on(open_portal(&rd, &session, clipboard, stop));
    let result = match opened {
        Ok((stream, _guard)) => pump(state, stop, stream),
        Err(e) => Err(portal_err(e)),
    };
    let _ = zbus::block_on(session.close());
    result
}

async fn open_portal(
    rd: &RemoteDesktop,
    session: &Arc<Session<RemoteDesktop>>,
    clipboard: Option<portal::Client>,
    stop: &AtomicBool,
) -> Result<(UnixStream, Option<portal::Guard>), ashpd::Error> {
    let options = SelectDevicesOptions::default()
        .set_devices(DeviceType::Keyboard | DeviceType::Pointer)
        .set_persist_mode(PersistMode::DoNot);
    rd.select_devices(session, options).await?.response()?;
    let request = match clipboard {
        Some(client) => client.request(rd, session.clone()).await,
        None => None,
    };
    let response = rd
        .start(session, None, Default::default())
        .await?
        .response()?;
    let fd = rd.connect_to_eis(session, Default::default()).await?;
    let guard = if response.is_clipboard_enabled() && !stop.load(Ordering::Relaxed) {
        request.and_then(portal::Request::activate)
    } else {
        None
    };
    Ok((UnixStream::from(fd), guard))
}

fn pump(state: &Mutex<State>, stop: &AtomicBool, stream: UnixStream) -> io::Result<()> {
    let ctx = ei::Context::new(stream)?;
    let stopped = || stop.load(Ordering::Relaxed);
    let ty = ei::handshake::ContextType::Sender;
    let Some(resp) = ei_io::handshake(&ctx, ty, HANDSHAKE_TIMEOUT, stopped)? else {
        return Ok(());
    };
    let mut conv = EiEventConverter::new(&ctx, resp);
    lock(state).conn = Some(conv.connection().clone());

    // Tunggu bertenggat (ei_io::WAIT): `stop` dan sisa tulisan `send` yang tertahan WouldBlock
    // ditangani paling lambat satu WAIT kemudian; injeksi sendiri tidak lewat utas ini.
    while !stopped() {
        ei_io::pump_once(&ctx, &mut conv)?;
        while let Some(event) = conv.next_event() {
            if !apply(state, conv.connection(), event) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
        }
        let _ = conv.connection().flush();
    }
    Ok(())
}

fn rect(r: &reis::event::Region) -> Rect {
    let c = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
    Rect {
        x: c(r.x),
        y: c(r.y),
        w: r.width,
        h: r.height,
    }
}

fn describe(d: &Device) -> DeviceDesc {
    DeviceDesc {
        resumed: false,
        keyboard: d.has_capability(DeviceCapability::Keyboard),
        pointer: d.has_capability(DeviceCapability::Pointer),
        pointer_absolute: d.has_capability(DeviceCapability::PointerAbsolute),
        button: d.has_capability(DeviceCapability::Button),
        scroll: d.has_capability(DeviceCapability::Scroll),
        regions: d.regions().iter().map(rect).collect(),
    }
}

/// Terapkan satu event. `false` = sesi diputus oleh server (state sudah ditandai).
fn apply(state: &Mutex<State>, conn: &Connection, event: EiEvent) -> bool {
    let mut g = lock(state);
    match event {
        EiEvent::SeatAdded(e) => {
            e.seat.bind_capabilities(&[
                DeviceCapability::Pointer,
                DeviceCapability::PointerAbsolute,
                DeviceCapability::Button,
                DeviceCapability::Scroll,
                DeviceCapability::Keyboard,
            ]);
        }
        EiEvent::DeviceAdded(e) => {
            g.descs.push(describe(&e.device));
            g.handles.push(e.device);
        }
        EiEvent::DeviceResumed(e) => {
            if let Some(i) = g.handles.iter().position(|h| *h == e.device) {
                g.descs[i].resumed = true;
                g.established = true;
                let seq = g.sequence;
                g.sequence = seq.wrapping_add(1);
                e.device.device().start_emulating(conn.serial(), seq);
            }
        }
        EiEvent::DevicePaused(e) => {
            if let Some(i) = g.handles.iter().position(|h| *h == e.device) {
                g.descs[i].resumed = false;
            }
        }
        EiEvent::DeviceRemoved(e) => {
            if let Some(i) = g.handles.iter().position(|h| *h == e.device) {
                g.descs.remove(i);
                g.handles.remove(i);
            }
        }
        EiEvent::Disconnected(e) => {
            g.closed = Some(
                if e.reason == ei::connection::DisconnectReason::Disconnected {
                    io::ErrorKind::PermissionDenied
                } else {
                    io::ErrorKind::Other
                },
            );
            return false;
        }
        _ => {}
    }
    true
}
