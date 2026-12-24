//! Lapisan OS injeksi Wayland (hanya Linux): sesi portal RemoteDesktop (ashpd) -> `ConnectToEIS` ->
//! reis `ei::Context` sebagai SENDER. Semua logika keputusan ada di inti murni `super`.
//!
//! Model utas: satu utas pekerja memegang sesi portal (tetap hidup sampai `Drop`), melakukan
//! handshake, lalu memompa event ei (DeviceAdded/Resumed/Paused/Removed/Disconnected) ke
//! `State` bersama. `dispatch` (utas pemanggil) menulis langsung ke buffer soket ei non-blok
//! di bawah kunci `State`; tidak pernah menunggu portal, dialog, atau soket.

use super::{avail_from, Avail, Cmd, DeviceDesc, Link, Phase, Rect};
use crate::wayland::portal_wait::{bounded, cancellable, cleanup, consent, parent_window, STARTUP};
use crate::wayland::{clipboard::portal, ei_io};
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, Session};
use futures_lite::{future, StreamExt};
use reis::ei;
use reis::event::{Connection, Device, DeviceCapability, EiEvent, EiEventConverter};
use std::future::Future;
use std::io;
use std::os::unix::net::UnixStream;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Context, Poll, Waker};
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
    ready: bool,
    mutter: bool,
    conn: Option<Connection>,
    /// Paralel: `descs[i]` mendeskripsikan `handles[i]`.
    descs: Vec<DeviceDesc>,
    handles: Vec<Device>,
    sequence: u32,
}

impl State {
    fn update_devices(&mut self) {
        // A seat may expose independent keyboard, relative and absolute
        // devices in any order. Do not grant control on the first resume.
        let live = avail_from(&self.descs, &[]);
        self.ready = live.keyboard && live.button && live.pointer;
        self.established |= self.ready;
    }

    fn phase(&self) -> Phase {
        if let Some(kind) = self.closed {
            Phase::Closed {
                kind,
                established: self.established,
            }
        } else if self.ready {
            Phase::Ready
        } else if self.established {
            Phase::Paused
        } else {
            Phase::Pending
        }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct OsLink {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl OsLink {
    pub(super) fn spawn(clipboard: Option<portal::Client>) -> io::Result<OsLink> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let state = Arc::new(Mutex::new(State {
            mutter: desktop
                .split(':')
                .any(|part| part.eq_ignore_ascii_case("GNOME")),
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (state.clone(), stop.clone());
        let worker = thread::Builder::new()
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
        Ok(OsLink {
            state,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for OsLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Link for OsLink {
    fn phase(&self) -> Phase {
        lock(&self.state).phase()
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
            Cmd::Scroll { dx, dy } => {
                let wheel = dev.interface::<ei::Scroll>().ok_or_else(missing)?;
                match wheel_event(g.mutter, dx, dy) {
                    WheelEvent::Steps(x, y) => wheel.scroll_discrete(x, y),
                    WheelEvent::Pixels(x, y) => wheel.scroll(x, y),
                }
            }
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

#[derive(Debug, PartialEq)]
enum WheelEvent {
    Steps(i32, i32),
    Pixels(f32, f32),
}

fn wheel_event(mutter: bool, dx: i32, dy: i32) -> WheelEvent {
    // Bound work just as on X11. Some compositors post one event per
    // detent, so an extreme coalesced delta must not stall the desktop.
    const LIMIT: i32 = 8 * 120;
    let (dx, dy) = (dx.clamp(-LIMIT, LIMIT), dy.clamp(-LIMIT, LIMIT));
    if mutter && (dx % 120 != 0 || dy % 120 != 0) {
        // Mutter 46–50 truncates discrete deltas to whole detents. Its
        // virtual wheel accepts 10 logical pixels per detent on the
        // continuous path. Use exactly one representation per frame.
        WheelEvent::Pixels(dx as f32 / 12.0, dy as f32 / 12.0)
    } else {
        WheelEvent::Steps(dx, dy)
    }
}

fn wants(d: &DeviceDesc, cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Key { .. } => d.keyboard,
        Cmd::Button { .. } => d.button,
        Cmd::Motion { .. } => d.pointer,
        Cmd::Absolute { x, y } => {
            d.pointer_absolute
                && d.regions.iter().any(|region| {
                    let left = f64::from(region.x);
                    let top = f64::from(region.y);
                    (left..left + f64::from(region.w)).contains(&f64::from(*x))
                        && (top..top + f64::from(region.h)).contains(&f64::from(*y))
                })
        }
        Cmd::Scroll { .. } => d.scroll,
    }
}

// ---------------------------------------------------------------- pekerja

fn portal_err(e: ashpd::Error) -> io::Error {
    io::Error::new(crate::wayland::portal_wait::error_kind(&e), e.to_string())
}

/// Keep both interfaces on the same connection and the same consent dialog.
/// A missing Clipboard portal must never prevent RemoteDesktop from starting.
fn run(
    state: &Mutex<State>,
    stop: &AtomicBool,
    clipboard: Option<portal::Client>,
) -> io::Result<()> {
    let conn = zbus::block_on(cancellable(
        stop,
        bounded(STARTUP, async {
            zbus::Connection::session().await.map_err(io::Error::other)
        }),
    ))?;
    run_with_connection(conn, state, stop, clipboard)
}

fn run_with_connection(
    conn: zbus::Connection,
    state: &Mutex<State>,
    stop: &AtomicBool,
    clipboard: Option<portal::Client>,
) -> io::Result<()> {
    let (rd, session, lost) = zbus::block_on(cancellable(
        stop,
        bounded(STARTUP, async {
            let rd = RemoteDesktop::with_connection(conn)
                .await
                .map_err(portal_err)?;
            // Do not show a permission dialog for a session that cannot
            // provide an EIS connection even with the user's approval.
            if rd.version() < crate::wayland::REMOTE_DESKTOP_MIN_VERSION {
                return Err(io::ErrorKind::Unsupported.into());
            }
            let lost = crate::wayland::portal_wait::broker_loss(rd.connection()).await?;
            let session = rd
                .create_session(Default::default())
                .await
                .map_err(portal_err)?;
            Ok((rd, Arc::new(session), lost))
        }),
    ))?;
    let result: io::Result<()> = zbus::block_on(async {
        let closed = cancellable(
            stop,
            bounded(STARTUP, async {
                session.receive_closed().await.map_err(portal_err)
            }),
        )
        .await?;
        let mut ended = pin!(future::or(lost, async {
            let mut stream = pin!(closed);
            match stream.next().await {
                Some(_) => io::ErrorKind::PermissionDenied.into(),
                None => io::ErrorKind::BrokenPipe.into(),
            }
        }));
        let (stream, _guard) = future::or(
            async { Err(ended.as_mut().await) },
            open_portal(&rd, &session, clipboard, stop),
        )
        .await?;
        pump(state, stop, stream, ended.as_mut())
    });
    // Block new dispatches before waiting for the broker's final reply.
    lock(state).closed.get_or_insert(
        result
            .as_ref()
            .err()
            .map_or(io::ErrorKind::BrokenPipe, io::Error::kind),
    );
    zbus::block_on(cleanup(session.close()));
    result
}

async fn open_portal(
    rd: &RemoteDesktop,
    session: &Arc<Session<RemoteDesktop>>,
    clipboard: Option<portal::Client>,
    stop: &AtomicBool,
) -> io::Result<(UnixStream, Option<portal::Guard>)> {
    cancellable(stop, async {
        let options = SelectDevicesOptions::default()
            .set_devices(DeviceType::Keyboard | DeviceType::Pointer)
            .set_persist_mode(PersistMode::DoNot);
        bounded(STARTUP, async {
            rd.select_devices(session, options)
                .await
                .and_then(|request| request.response())
                .map_err(portal_err)
        })
        .await?;
        let request = match clipboard {
            Some(client) => bounded(STARTUP, async {
                Ok(client.request(rd, session.clone()).await)
            })
            .await
            .unwrap_or(None),
            None => None,
        };
        // The portal's Start step may be waiting for a person to respond.
        let response = consent(stop, async {
            rd.start(session, parent_window().as_ref(), Default::default())
                .await
                .and_then(|request| request.response())
                .map_err(portal_err)
        })
        .await?;
        if !response
            .devices()
            .contains(DeviceType::Keyboard | DeviceType::Pointer)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let fd = bounded(STARTUP, async {
            rd.connect_to_eis(session, Default::default())
                .await
                .map_err(portal_err)
        })
        .await?;
        let guard = if response.is_clipboard_enabled() && !stop.load(Ordering::Acquire) {
            request.and_then(portal::Request::activate)
        } else {
            None
        };
        Ok((UnixStream::from(fd), guard))
    })
    .await
}

fn pump(
    state: &Mutex<State>,
    stop: &AtomicBool,
    stream: UnixStream,
    mut ended: Pin<&mut impl Future<Output = io::Error>>,
) -> io::Result<()> {
    let ctx = ei::Context::new(stream)?;
    let mut failure = None;
    // The EIS loop already wakes at least once every WAIT. Check both
    // D-Bus signals here, including during the initial EI handshake.
    let mut stopped = || {
        if stop.load(Ordering::Acquire) {
            return true;
        }
        if let Poll::Ready(error) = ended.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            lock(state).closed.get_or_insert(error.kind());
            failure = Some(error);
            return true;
        }
        false
    };
    let ty = ei::handshake::ContextType::Sender;
    let Some(resp) = ei_io::handshake(&ctx, ty, HANDSHAKE_TIMEOUT, &mut stopped)? else {
        return failure.map_or(Ok(()), Err);
    };
    let mut conv = EiEventConverter::new(&ctx, resp);
    lock(state).conn = Some(conv.connection().clone());
    let devices_by = Instant::now() + HANDSHAKE_TIMEOUT;

    // Tunggu bertenggat (ei_io::WAIT): `stop` dan sisa tulisan `send` yang tertahan WouldBlock
    // ditangani paling lambat satu WAIT kemudian; injeksi sendiri tidak lewat utas ini.
    while !stopped() {
        ei_io::pump_once(&ctx, &mut conv)?;
        if stopped() {
            break;
        }
        while let Some(event) = conv.next_event() {
            if !apply(state, conv.connection(), event) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
        }
        let status = lock(state).phase();
        match status {
            Phase::Closed { kind, .. } => return Err(kind.into()),
            Phase::Pending if Instant::now() >= devices_by => {
                return Err(io::ErrorKind::TimedOut.into())
            }
            _ => {}
        }
        if let Err(e) = conv.connection().flush() {
            let e = io::Error::from(e);
            if e.kind() != io::ErrorKind::WouldBlock {
                return Err(e);
            }
        }
    }
    failure.map_or(Ok(()), Err)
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
                g.update_devices();
                let seq = g.sequence;
                g.sequence = seq.wrapping_add(1);
                e.device.device().start_emulating(conn.serial(), seq);
            }
        }
        EiEvent::DevicePaused(e) => {
            if let Some(i) = g.handles.iter().position(|h| *h == e.device) {
                g.descs[i].resumed = false;
                g.update_devices();
            }
        }
        EiEvent::DeviceRemoved(e) => {
            if let Some(i) = g.handles.iter().position(|h| *h == e.device) {
                g.descs.remove(i);
                g.handles.remove(i);
                g.update_devices();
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
