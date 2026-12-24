//! Sesi portal InputCapture (ashpd) + soket libei sebagai RECEIVER (reis). Hanya Linux.
//! Tidak ada logika keputusan di sini: sinyal portal dan event libei disuapkan ke [`Core`]
//! (machine.rs, dites di host) dan efeknya ([`ReleaseOp`]) dijalankan.
//!
//! Utas:
//! - `tetituts-wl-portal`: `zbus::block_on` satu loop async yang memiliki `InputCapture` dan sesi
//!   (sesi meminjam proxy, jadi tak bisa dibagi) dan men-`poll` sinyal portal + kotak perintah
//!   ([`Mailbox`]) secara bergiliran. Semua panggilan portal terjadi di sini.
//! - `tetituts-wl-ei`: handshake lalu pompa libei dengan poll bertenggat ([`ei_io`]) -> `Core`.
//! - `tetituts-wl-tick`: backlog, watchdog, antrean macet (`Core::tick`) tiap 25 ms.
//!
//! Cancellation drops the pending portal future and shuts down the EIS socket.
//! Disable and Close have short, independent deadlines. All workers are joined.

use super::machine::{self, Core, Mailbox, ReleaseOp};
use crate::wayland::ei_io;
use crate::wayland::portal_wait::{
    bounded, broker_loss, cancellable, cleanup, consent, parent_window, session_path, STARTUP,
};
use ashpd::desktop::input_capture::{
    Barrier as PBarrier, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions,
    StartOptions, Zones,
};
use ashpd::desktop::Session;
use futures_lite::StreamExt;
use reis::{ei, event::DeviceCapability, event::EiEvent, event::EiEventConverter};
use std::io;
use std::os::unix::net::UnixStream;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tetituts::ports::{Barrier, Captured};
use zbus::export::futures_core::Stream;

mod edges;
#[cfg(test)]
mod portal_tests;

const TICK: Duration = Duration::from_millis(25);
/// Handshake libei yang tak dijawab compositor selama ini -> `start` gagal (dialog portal sudah
/// selesai saat itu, jadi ini bukan menunggu pengguna).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Do not leave a change pending in the portal after reporting failure.
const CALL_TIMEOUT: Duration = Duration::from_secs(1);
const REPLY_TIMEOUT: Duration = Duration::from_millis(1250);
type Ready = Sender<io::Result<()>>;

type Reply = Sender<io::Result<()>>;

pub(super) enum Cmd {
    SetBarriers {
        rev: u32,
        barriers: Vec<Barrier>,
        reply: Reply,
    },
    Release {
        op: ReleaseOp,
        reply: Option<Reply>,
    },
    Stop,
}

/// Pegangan ke utas-utas capture; dimiliki `Control`.
pub(super) struct Link {
    core: Arc<Mutex<Core>>,
    mailbox: Arc<Mailbox<Cmd>>,
    portal: JoinHandle<()>,
    cancel: Arc<AtomicBool>,
    tick: JoinHandle<()>,
    tick_stop: Arc<AtomicBool>,
}

fn gone() -> io::Error {
    io::Error::new(
        io::ErrorKind::BrokenPipe,
        "wayland::capture: the capture session has stopped",
    )
}

impl Link {
    fn call(&self, make: impl FnOnce(Reply) -> Cmd) -> io::Result<()> {
        let (tx, rx) = channel();
        self.mailbox.send(make(tx)).map_err(|_| gone())?;
        let result = wait_reply(&rx, REPLY_TIMEOUT);
        if result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
        {
            self.cancel.store(true, Ordering::Release);
            let _ = self.mailbox.send(Cmd::Stop);
            lock(&self.core).fatal(Instant::now());
        }
        result
    }

    pub(super) fn set_barriers(&self, rev: u32, barriers: Vec<Barrier>) -> io::Result<()> {
        self.call(|reply| Cmd::SetBarriers {
            rev,
            barriers,
            reply,
        })
    }

    pub(super) fn release(&self, op: ReleaseOp) -> io::Result<()> {
        self.call(|reply| Cmd::Release {
            op,
            reply: Some(reply),
        })
    }

    pub(super) fn stop(self) {
        self.core
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin_stop();
        self.cancel.store(true, Ordering::Release);
        let _ = self.mailbox.send(Cmd::Stop);
        self.tick_stop.store(true, Ordering::SeqCst);
        self.tick.thread().unpark();
        let _ = self.tick.join();
        let _ = self.portal.join();
    }
}

/// Jawaban panggilan portal dalam `timeout`, atau `TimedOut` (pemanggil lalu memulihkan keadaan
/// seperti galat lain). Kanal putus = utas portal sudah berhenti.
fn wait_reply(rx: &Receiver<io::Result<()>>, timeout: Duration) -> io::Result<()> {
    use std::sync::mpsc::RecvTimeoutError;
    match rx.recv_timeout(timeout) {
        Ok(r) => r,
        Err(RecvTimeoutError::Timeout) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "wayland::capture: the portal did not respond",
        )),
        Err(RecvTimeoutError::Disconnected) => Err(gone()),
    }
}

// ---------------------------------------------------------------- galat

fn io_err(e: ashpd::Error) -> io::Error {
    io::Error::new(
        crate::wayland::portal_wait::error_kind(&e),
        format!("wayland::capture: {e}"),
    )
}

// ---------------------------------------------------------------- probe

async fn supports_input(ic: &InputCapture) -> io::Result<bool> {
    // Portal yang lebih baru bisa menawarkan bit tambahan yang belum dikenal ashpd.
    // Tetap wajibkan kedua perangkat yang akan diminta, tanpa meminta kemampuan lain.
    let available = ic
        .get_property::<u32>("SupportedCapabilities")
        .await
        .map_err(io::Error::other)?;
    let required = (Capabilities::Keyboard | Capabilities::Pointer).bits();
    Ok(available & required == required)
}

/// Probe murah: antarmuka ada dan mengiklankan Keyboard+Pointer. Hasil dikirim lewat kanal;
/// `Source::caps` menunggu paling lama `PROBE_TIMEOUT`.
pub(super) fn spawn_probe() -> Option<Receiver<bool>> {
    let (tx, rx) = channel();
    thread::Builder::new()
        .name("tetituts-wl-probe".into())
        .spawn(move || {
            let ok = zbus::block_on(bounded(STARTUP, async {
                let ic = InputCapture::new().await.map_err(io_err)?;
                supports_input(&ic).await
            }))
            .unwrap_or(false);
            let _ = tx.send(ok);
        })
        .ok()?;
    Some(rx)
}

// ---------------------------------------------------------------- start

pub(super) fn start(
    events: SyncSender<Captured>,
    cancel: Arc<AtomicBool>,
) -> io::Result<(Arc<Mutex<Core>>, Link)> {
    let core = Arc::new(Mutex::new(Core::new(events)));
    let mailbox = Arc::new(Mailbox::new());
    let (ready_tx, ready_rx) = channel();
    let portal = thread::Builder::new()
        .name("tetituts-wl-portal".into())
        .spawn({
            let (core, mailbox) = (core.clone(), mailbox.clone());
            let cancel = cancel.clone();
            move || {
                zbus::block_on(run(core, mailbox.clone(), ready_tx, &cancel));
                mailbox.close();
            }
        })?;
    // Dialog izin portal dapat memakan waktu pengguna: tanpa tenggat (U-3(h)).
    match ready_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = portal.join();
            return Err(e);
        }
        Err(_) => {
            let _ = portal.join();
            return Err(io::Error::other(
                "wayland::capture: the portal thread stopped unexpectedly",
            ));
        }
    };
    let tick_stop = Arc::new(AtomicBool::new(false));
    let tick = thread::Builder::new()
        .name("tetituts-wl-tick".into())
        .spawn({
            let (core, mailbox, stop) = (core.clone(), mailbox.clone(), tick_stop.clone());
            move || tick_main(core, mailbox, stop)
        });
    let tick = match tick {
        Ok(tick) => tick,
        Err(error) => {
            cancel.store(true, Ordering::Release);
            let _ = mailbox.send(Cmd::Stop);
            let _ = portal.join();
            return Err(error);
        }
    };
    let link = Link {
        core: core.clone(),
        mailbox,
        portal,
        cancel,
        tick,
        tick_stop,
    };
    Ok((core, link))
}

fn lock(core: &Mutex<Core>) -> std::sync::MutexGuard<'_, Core> {
    core.lock().unwrap_or_else(|e| e.into_inner())
}

fn tick_main(core: Arc<Mutex<Core>>, mailbox: Arc<Mailbox<Cmd>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        thread::park_timeout(TICK);
        let (op, dead) = {
            let mut c = lock(&core);
            (c.tick(Instant::now()), c.is_dead())
        };
        if let Some(op) = op {
            let _ = mailbox.send(Cmd::Release { op, reply: None });
        }
        if dead {
            // Engine tak mendengarkan lagi: tutup sesi (tanpa event; penerima sudah hilang).
            let _ = mailbox.send(Cmd::Stop);
            break;
        }
    }
}

// ---------------------------------------------------------------- libei

/// Menutup soket ei saat dilepas, supaya pompa libei (poll) bangun dengan EOF dan berakhir.
struct EiSock {
    socket: UnixStream,
    worker: Option<JoinHandle<()>>,
}

impl Drop for EiSock {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn ei_main(
    stream: UnixStream,
    core: Arc<Mutex<Core>>,
    mailbox: Arc<Mailbox<Cmd>>,
    hs: Sender<io::Result<()>>,
) {
    let fail = |m: String| {
        let _ = hs.send(Err(io::Error::other(format!(
            "wayland::capture: libei: {m}"
        ))));
    };
    let ctx = match ei::Context::new(stream) {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    // Bukan `handshake_blocking`/iterator reis: keduanya poll(0) = spin (lihat ei_io).
    let ty = ei::handshake::ContextType::Receiver;
    let resp = match ei_io::handshake(&ctx, ty, HANDSHAKE_TIMEOUT, || false) {
        Ok(Some(r)) => r,
        Ok(None) => return fail("Handshake aborted".into()),
        Err(e) => return fail(e.to_string()),
    };
    let mut conv = EiEventConverter::new(&ctx, resp);
    let _ = hs.send(Ok(()));
    'pump: while ei_io::pump_once(&ctx, &mut conv).is_ok() {
        while let Some(ev) = conv.next_event() {
            if matches!(ev, EiEvent::Disconnected(_)) {
                break 'pump;
            }
            if let Some(op) = handle_ei(&ctx, &core, ev, Instant::now()) {
                let _ = mailbox.send(Cmd::Release { op, reply: None });
            }
        }
    }
    // EOF/galat: compositor mati atau soket kita ditutup. Saat `stop()` inti sudah `stopped`.
    lock(&core).fatal(Instant::now());
    let _ = mailbox.send(Cmd::Stop);
}

fn handle_ei(
    ctx: &ei::Context,
    core: &Mutex<Core>,
    ev: EiEvent,
    now: Instant,
) -> Option<ReleaseOp> {
    let pressed = |s: ei::button::ButtonState| s == ei::button::ButtonState::Press;
    match ev {
        EiEvent::SeatAdded(s) => {
            s.seat.bind_capabilities(&[
                DeviceCapability::Pointer,
                DeviceCapability::Keyboard,
                DeviceCapability::Scroll,
                DeviceCapability::Button,
            ]);
            let _ = ctx.flush();
            None
        }
        EiEvent::DeviceStartEmulating(start) => {
            lock(core).emulating(now, start.sequence);
            None
        }
        EiEvent::PointerMotion(m) => {
            lock(core).motion(now, m.dx, m.dy);
            None
        }
        EiEvent::Button(b) => {
            lock(core).button(now, b.button, pressed(b.state));
            None
        }
        EiEvent::KeyboardKey(k) => {
            lock(core).key(now, k.key, k.state == ei::keyboard::KeyState::Press)
        }
        EiEvent::ScrollDiscrete(s) => {
            lock(core).scroll_discrete(s.discrete_dx, s.discrete_dy);
            None
        }
        EiEvent::ScrollDelta(s) => {
            lock(core).scroll_delta(s.dx, s.dy);
            None
        }
        EiEvent::ScrollStop(_) | EiEvent::ScrollCancel(_) => {
            lock(core).scroll_stop();
            None
        }
        EiEvent::Frame(_) => {
            lock(core).frame(now);
            None
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- portal

async fn run(
    core: Arc<Mutex<Core>>,
    mailbox: Arc<Mailbox<Cmd>>,
    ready: Ready,
    cancel: &AtomicBool,
) {
    let mut ready = Some(ready);
    let res = async {
        // Own the bus connection so cancelling a v1 CreateSession also
        // disconnects the requester, even before it has a session handle.
        let ic = cancellable(
            cancel,
            bounded(STARTUP, async {
                let conn = zbus::Connection::session()
                    .await
                    .map_err(io::Error::other)?;
                InputCapture::with_connection(conn).await.map_err(io_err)
            }),
        )
        .await?;
        let lost = cancellable(cancel, bounded(STARTUP, broker_loss(ic.connection()))).await?;
        futures_lite::future::or(
            async { Err(lost.await) },
            run_session(&ic, &core, &mailbox, &mut ready, cancel),
        )
        .await
    }
    .await;
    match (res, ready.take()) {
        (Err(e), Some(r)) => {
            let _ = r.send(Err(e));
        }
        (Err(_), None) => lock(&core).fatal(Instant::now()),
        (Ok(()), _) => {}
    }
    lock(&core).begin_stop();
}

async fn run_session(
    ic: &InputCapture,
    core: &Arc<Mutex<Core>>,
    mailbox: &Arc<Mailbox<Cmd>>,
    ready: &mut Option<Ready>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let wanted = Capabilities::Keyboard | Capabilities::Pointer;
    let (session, caps) = if ic.version() >= 2 {
        let session = cancellable(
            cancel,
            bounded(STARTUP, async {
                ic.create_session2(Default::default()).await.map_err(io_err)
            }),
        )
        .await?;
        let started = consent(cancel, async {
            ic.start(
                &session,
                parent_window().as_ref(),
                StartOptions::default().set_capabilities(wanted),
            )
            .await
            .and_then(|r| r.response())
            .map_err(io_err)
        })
        .await;
        match started {
            Ok(response) => (session, response.capabilities()),
            Err(error) => {
                cleanup(session.close()).await;
                return Err(error);
            }
        }
    } else {
        consent(cancel, async {
            ic.create_session(
                parent_window().as_ref(),
                CreateSessionOptions::default().set_capabilities(wanted),
            )
            .await
            .map_err(io_err)
        })
        .await?
    };
    let r = cancellable(
        cancel,
        serve(ic, &session, caps.contains(wanted), core, mailbox, ready),
    )
    .await;
    if ready.is_none() {
        cleanup(ic.disable(&session, Default::default())).await;
    }
    cleanup(session.close()).await;
    r
}

/// Penghalang ke portal; `Err(InvalidInput)` memuat id yang ditolak compositor. Bila ada yang
/// ditolak, himpunan dikosongkan di portal (semua-atau-tidak).
async fn apply_barriers(
    ic: &InputCapture,
    session: &Session<InputCapture>,
    zone_set: u32,
    barriers: &[Barrier],
) -> io::Result<()> {
    let list: Vec<PBarrier> = machine::to_portal(barriers)?
        .into_iter()
        .map(|(id, pos)| PBarrier::new(id, pos))
        .collect();
    let resp = ic
        .set_pointer_barriers(session, &list, zone_set, Default::default())
        .await
        .map_err(io_err)?
        .response()
        .map_err(io_err)?;
    let failed: Vec<u32> = resp.failed_barriers().iter().map(|b| b.get()).collect();
    if failed.is_empty() {
        return Ok(());
    }
    let _ = ic
        .set_pointer_barriers(session, &[], zone_set, Default::default())
        .await;
    Err(machine::failed_barriers_error(&failed))
}

async fn fetch_zones(ic: &InputCapture, session: &Session<InputCapture>) -> io::Result<Zones> {
    ic.zones(session, Default::default())
        .await
        .map_err(io_err)?
        .response()
        .map_err(io_err)
}

/// Replace the complete set while capture is disabled. GNOME refuses
/// changes to an enabled session. SetPointerBarriers also suspends
/// capture on other backends, so always re-enable after a successful update.
async fn replace_barriers(
    ic: &InputCapture,
    session: &Session<InputCapture>,
    core: &Mutex<Core>,
    armed: &mut Option<edges::Armed>,
    barriers: &[Barrier],
) -> io::Result<()> {
    if armed.is_some() {
        ic.disable(session, Default::default())
            .await
            .map_err(io_err)?;
        *armed = None;
        // Explicit Disable does not send Deactivated.
        lock(core).disabled(Instant::now());
    }
    let zones = fetch_zones(ic, session).await?;
    apply_barriers(ic, session, zones.zone_set(), barriers).await?;
    if !barriers.is_empty() {
        ic.enable(session, Default::default())
            .await
            .map_err(io_err)?;
        *armed = Some(edges::Armed::new(&zones, barriers));
    }
    Ok(())
}

async fn update_barriers(
    ic: &InputCapture,
    session: &Session<InputCapture>,
    core: &Mutex<Core>,
    armed: &mut Option<edges::Armed>,
    legacy: bool,
    rev: u32,
    next: &[Barrier],
) -> io::Result<()> {
    if let Some(set) = armed {
        if legacy {
            // Mutter 46–48 cannot reattach the EIS seat. Keep its physical
            // edges when a peer disconnects, but never route a stale ID.
            machine::to_portal(next)?;
            if !set.covers(next) {
                return Err(fresh_session_required());
            }
            let release = lock(core).retain_activation(Instant::now(), rev, next);
            if let Some(op) = release {
                do_release(ic, session, op).await?;
            }
            return Ok(());
        }
        if set.matches(next) {
            return Ok(());
        }
    } else if next.is_empty() {
        return Ok(());
    }
    replace_barriers(ic, session, core, armed, next).await
}

fn fresh_session_required() -> io::Error {
    io::Error::other(
        "GNOME needs a new input capture session after the display configuration changed",
    )
}

async fn do_release(
    ic: &InputCapture,
    session: &Session<InputCapture>,
    op: ReleaseOp,
) -> io::Result<()> {
    ic.release(
        session,
        ReleaseOptions::default()
            .set_activation_id(op.activation)
            .set_cursor_position(op.at),
    )
    .await
    .map_err(io_err)
}

enum Ev<A, D, Z> {
    Cmd(Option<Cmd>),
    Activated(Option<A>),
    Deactivated(Option<D>),
    Disabled(bool),
    Zones(Option<Z>),
    Closed(bool),
}

async fn serve(
    ic: &InputCapture,
    session: &Session<InputCapture>,
    caps_ok: bool,
    core: &Arc<Mutex<Core>>,
    mailbox: &Arc<Mailbox<Cmd>>,
    ready: &mut Option<Ready>,
) -> io::Result<()> {
    if !caps_ok {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "wayland::capture: the compositor did not grant keyboard and pointer access to InputCapture",
        ));
    }
    // Langganan sinyal SEBELUM enable agar tak ada yang terlewat.
    let (activated, deactivated, disabled, zones_changed, closed, fd) = bounded(STARTUP, async {
        Ok((
            ic.receive_activated().await.map_err(io_err)?,
            ic.receive_deactivated().await.map_err(io_err)?,
            ic.receive_disabled().await.map_err(io_err)?,
            ic.receive_zones_changed().await.map_err(io_err)?,
            session.receive_closed().await.map_err(io_err)?,
            ic.connect_to_eis(session, Default::default())
                .await
                .map_err(io_err)?,
        ))
    })
    .await?;
    // Other remote desktops may share this bus. Never activate, disable
    // or reconfigure our barriers based on another session's signals.
    let path = session_path(session)?;
    let mut activated = pin!(activated.filter(|s| s.session_handle().as_str() == path.as_str()));
    let mut deactivated =
        pin!(deactivated.filter(|s| s.session_handle().as_str() == path.as_str()));
    let mut disabled = pin!(disabled.filter(|s| s.session_handle().as_str() == path.as_str()));
    let mut zones_changed =
        pin!(zones_changed.filter(|s| s.session_handle().as_str() == path.as_str()));
    let mut closed = pin!(closed);
    let stream = UnixStream::from(fd);
    let socket = stream.try_clone()?;
    let (hs_tx, hs_rx) = channel();
    let ei = thread::Builder::new()
        .name("tetituts-wl-ei".into())
        .spawn({
            let (core, mailbox) = (core.clone(), mailbox.clone());
            move || ei_main(stream, core, mailbox, hs_tx)
        })?;
    let _sock = EiSock {
        socket,
        worker: Some(ei),
    };
    bounded(HANDSHAKE_TIMEOUT, async {
        loop {
            match hs_rx.try_recv() {
                Ok(result) => return result,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(gone()),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    async_io::Timer::after(Duration::from_millis(10)).await;
                }
            }
        }
    })
    .await?;

    // The router sends the layout after startup. Until then an armed
    // session has no valid triggers and prevents the first registration.
    let mut armed: Option<edges::Armed> = None;
    let desktop = edges::Desktop::detect(ic).await;
    let legacy = desktop == edges::Desktop::LegacyMutter;
    match ready.take() {
        Some(r) if r.send(Ok(())).is_ok() => {}
        _ => return Ok(()), // `start` sudah menyerah
    }

    loop {
        let ev = std::future::poll_fn(|cx| {
            if let Poll::Ready(v) = closed.as_mut().poll_next(cx) {
                return Poll::Ready(Ev::Closed(v.is_some()));
            }
            if let Poll::Ready(c) = mailbox.poll_recv(cx) {
                return Poll::Ready(Ev::Cmd(c));
            }
            if let Poll::Ready(v) = activated.as_mut().poll_next(cx) {
                return Poll::Ready(Ev::Activated(v));
            }
            if let Poll::Ready(v) = deactivated.as_mut().poll_next(cx) {
                return Poll::Ready(Ev::Deactivated(v));
            }
            if let Poll::Ready(v) = disabled.as_mut().poll_next(cx) {
                return Poll::Ready(Ev::Disabled(v.is_some()));
            }
            if let Poll::Ready(v) = zones_changed.as_mut().poll_next(cx) {
                return Poll::Ready(Ev::Zones(v));
            }
            Poll::Pending
        })
        .await;
        let now = Instant::now();
        match ev {
            Ev::Cmd(None) | Ev::Cmd(Some(Cmd::Stop)) => {
                return Ok(());
            }
            Ev::Cmd(Some(Cmd::SetBarriers {
                rev,
                barriers,
                reply,
            })) => {
                let r = bounded(
                    CALL_TIMEOUT,
                    update_barriers(ic, session, core, &mut armed, legacy, rev, &barriers),
                )
                .await;
                match &r {
                    Ok(()) => lock(core).commit_barriers(rev, &barriers),
                    Err(_) => lock(core).clear_barriers(),
                }
                let failed = r.is_err();
                let _ = reply.send(r);
                // A partially applied layout is unsafe. Stop the worker and
                // surface recovery instead of claiming that capture is ready.
                if failed {
                    return Err(io::Error::other(
                        "The desktop could not set up screen edges",
                    ));
                }
            }
            Ev::Cmd(Some(Cmd::Release { op, reply })) => {
                let r = bounded(CALL_TIMEOUT, do_release(ic, session, op)).await;
                if let Some(reply) = reply {
                    let _ = reply.send(r);
                } else {
                    // A failed automatic release cannot leave capture active.
                    r?;
                }
            }
            Ev::Activated(Some(a)) => {
                let pos = a
                    .cursor_position()
                    .filter(|(x, y)| x.is_finite() && y.is_finite());
                let barrier = armed
                    .as_ref()
                    .and_then(|map| map.resolve(a.barrier_id(), pos, desktop));
                let op = {
                    let mut state = lock(core);
                    let barrier = if legacy {
                        barrier.and_then(|id| armed.as_ref()?.current_id(id, state.barriers()))
                    } else {
                        barrier
                    };
                    if legacy && barrier.is_none() {
                        // A paused or removed edge must not warp the local
                        // pointer to an off-screen position.
                        Some(ReleaseOp {
                            activation: a.activation_id(),
                            at: None,
                        })
                    } else {
                        state.activated(now, a.activation_id(), pos, barrier)
                    }
                };
                if let Some(op) = op {
                    bounded(CALL_TIMEOUT, do_release(ic, session, op)).await?;
                }
            }
            Ev::Deactivated(Some(d)) => lock(core).deactivated(now, d.activation_id()),
            Ev::Disabled(true) => {
                lock(core).disabled(now);
                if legacy && armed.is_some() {
                    return Err(fresh_session_required());
                }
                if armed.is_some() {
                    bounded(CALL_TIMEOUT, async {
                        ic.enable(session, Default::default()).await.map_err(io_err)
                    })
                    .await?;
                }
            }
            Ev::Zones(Some(_)) => {
                // ZonesChanged invalidates the previous ID. Fetch fresh
                // zones even when the signal itself contains a zone_set.
                if legacy && armed.is_some() {
                    return Err(fresh_session_required());
                }
                let current = lock(core).installed();
                if let Some((_, barriers)) = current {
                    bounded(
                        CALL_TIMEOUT,
                        replace_barriers(ic, session, core, &mut armed, &barriers),
                    )
                    .await?;
                }
            }
            Ev::Closed(true) => {
                lock(core).closed(now); // T-10: dicabut pengguna/ditolak
                return Ok(());
            }
            // Aliran sinyal berakhir = koneksi D-Bus putus.
            Ev::Activated(None)
            | Ev::Deactivated(None)
            | Ev::Disabled(false)
            | Ev::Zones(None)
            | Ev::Closed(false) => {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "wayland::capture: the portal signal stream ended",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_call_times_out_instead_of_hanging() {
        let (tx, rx) = channel::<io::Result<()>>();
        let t0 = Instant::now();
        let e = wait_reply(&rx, Duration::from_millis(100)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t0.elapsed() < Duration::from_secs(2));
        tx.send(Ok(())).unwrap();
        assert!(wait_reply(&rx, Duration::from_millis(100)).is_ok());
        drop(tx);
        assert_eq!(
            wait_reply(&rx, Duration::from_secs(5)).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
