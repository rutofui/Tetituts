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
//! Penghentian: `Cmd::Stop` -> portal `Disable` + `Close`; soket ei di-shutdown agar pompa libei
//! berakhir. Utas tick dan ei di-join; utas portal ditunggu paling lama [`CALL_TIMEOUT`] lalu
//! dilepas (portal/compositor macet tidak boleh menahan engine).

use super::machine::{self, Core, Mailbox, ReleaseOp};
use crate::wayland::ei_io;
use ashpd::desktop::input_capture::{
    ActivatedBarrier, Barrier as PBarrier, Capabilities, CreateSessionOptions, InputCapture,
    ReleaseOptions, StartOptions,
};
use ashpd::desktop::Session;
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

const TICK: Duration = Duration::from_millis(25);
/// Handshake libei yang tak dijawab compositor selama ini -> `start` gagal (dialog portal sudah
/// selesai saat itu, jadi ini bukan menunggu pengguna).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Batas tunggu engine atas satu panggilan portal (SetPointerBarriers/Release) dan atas utas portal
/// saat berhenti. zbus tak memberi tenggat bawaan; tanpa ini portal macet = utas engine macet.
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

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
    ei: JoinHandle<()>,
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
        wait_reply(&rx, CALL_TIMEOUT)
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
        let _ = self.mailbox.send(Cmd::Stop);
        self.tick_stop.store(true, Ordering::SeqCst);
        self.tick.thread().unpark();
        let _ = self.tick.join();
        // Utas portal yang macet (D-Bus tak menjawab Disable/Close) dilepas, bukan ditunggu. Utas
        // ei berakhir saat portal melepas soket (`EiSock`), jadi ikut dilepas bila portal macet.
        // ponytail: utas + sesi yang macet bocor sampai proses keluar; cukup untuk eksperimental.
        let deadline = Instant::now() + CALL_TIMEOUT;
        while !self.portal.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if self.portal.is_finished() {
            let _ = self.portal.join();
            let _ = self.ei.join();
        }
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

fn zbus_unsupported(e: &zbus::Error) -> bool {
    use zbus::fdo::Error as F;
    match e {
        zbus::Error::InterfaceNotFound => true,
        zbus::Error::FDO(f) => matches!(
            **f,
            F::ServiceUnknown(_)
                | F::UnknownMethod(_)
                | F::UnknownInterface(_)
                | F::UnknownObject(_)
                | F::UnknownProperty(_)
                | F::NotSupported(_)
        ),
        zbus::Error::MethodError(name, ..) => {
            let n = name.as_str();
            n.ends_with("ServiceUnknown")
                || n.ends_with("UnknownMethod")
                || n.ends_with("UnknownInterface")
                || n.ends_with("UnknownObject")
                || n.ends_with("UnknownProperty")
                || n.ends_with("NotSupported")
        }
        _ => false,
    }
}

/// Pemetaan galat ashpd -> konvensi galat port.
fn io_err(e: ashpd::Error) -> io::Error {
    use io::ErrorKind as K;
    let kind = match &e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => K::PermissionDenied,
        ashpd::Error::Portal(
            ashpd::PortalError::NotAllowed(_) | ashpd::PortalError::Cancelled(_),
        ) => K::PermissionDenied,
        ashpd::Error::Portal(ashpd::PortalError::InvalidArgument(_)) => K::InvalidInput,
        ashpd::Error::PortalNotFound(_) | ashpd::Error::RequiresVersion(..) => K::Unsupported,
        ashpd::Error::Zbus(z) if zbus_unsupported(z) => K::Unsupported,
        _ => K::Other,
    };
    io::Error::new(kind, format!("wayland::capture: {e}"))
}

// ---------------------------------------------------------------- probe

/// Probe murah: antarmuka ada dan mengiklankan Keyboard+Pointer. Hasil dikirim lewat kanal;
/// `Source::caps` menunggu paling lama `PROBE_TIMEOUT`.
pub(super) fn spawn_probe() -> Option<Receiver<bool>> {
    let (tx, rx) = channel();
    thread::Builder::new()
        .name("tetituts-wl-probe".into())
        .spawn(move || {
            let ok = zbus::block_on(async {
                let Ok(ic) = InputCapture::new().await else {
                    return false;
                };
                ic.supported_capabilities()
                    .await
                    .is_ok_and(|c| c.contains(Capabilities::Keyboard | Capabilities::Pointer))
            });
            let _ = tx.send(ok);
        })
        .ok()?;
    Some(rx)
}

// ---------------------------------------------------------------- start

pub(super) fn start(events: SyncSender<Captured>) -> io::Result<(Arc<Mutex<Core>>, Link)> {
    let core = Arc::new(Mutex::new(Core::new(events)));
    let mailbox = Arc::new(Mailbox::new());
    let (ready_tx, ready_rx) = channel();
    let portal = thread::Builder::new()
        .name("tetituts-wl-portal".into())
        .spawn({
            let (core, mailbox) = (core.clone(), mailbox.clone());
            move || {
                zbus::block_on(run(core, mailbox.clone(), ready_tx));
                mailbox.close();
            }
        })?;
    // Dialog izin portal dapat memakan waktu pengguna: tanpa tenggat (U-3(h)).
    let ei = match ready_rx.recv() {
        Ok(Ok(h)) => h,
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
        })?;
    let link = Link {
        core: core.clone(),
        mailbox,
        portal,
        ei,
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
struct EiSock(UnixStream);

impl Drop for EiSock {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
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
    ready: Sender<io::Result<JoinHandle<()>>>,
) {
    let mut ready = Some(ready);
    let res = async {
        let ic = InputCapture::new().await.map_err(io_err)?;
        let wanted = Capabilities::Keyboard | Capabilities::Pointer;
        let (session, caps) = if ic.version() >= 2 {
            let session = ic
                .create_session2(Default::default())
                .await
                .map_err(io_err)?;
            let started = ic
                .start(
                    &session,
                    None,
                    StartOptions::default().set_capabilities(wanted),
                )
                .await
                .and_then(|r| r.response());
            match started {
                Ok(response) => (session, response.capabilities()),
                Err(error) => {
                    let _ = session.close().await;
                    return Err(io_err(error));
                }
            }
        } else {
            ic.create_session(
                None,
                CreateSessionOptions::default().set_capabilities(wanted),
            )
            .await
            .map_err(io_err)?
        };
        let r = serve(
            &ic,
            &session,
            caps.contains(wanted),
            &core,
            &mailbox,
            &mut ready,
        )
        .await;
        let _ = session.close().await; // upaya terbaik; aman bila sudah ditutup
        r
    }
    .await;
    match (res, ready.take()) {
        (Err(e), Some(r)) => {
            let _ = r.send(Err(e)); // gagal sebelum siap: `start` yang melapor
        }
        (Err(_), None) => lock(&core).fatal(Instant::now()),
        (Ok(()), _) => {}
    }
    lock(&core).begin_stop();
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

async fn fetch_zone_set(ic: &InputCapture, session: &Session<InputCapture>) -> io::Result<u32> {
    let zones = ic
        .zones(session, Default::default())
        .await
        .map_err(io_err)?
        .response()
        .map_err(io_err)?;
    Ok(zones.zone_set())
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
    ready: &mut Option<Sender<io::Result<JoinHandle<()>>>>,
) -> io::Result<()> {
    if !caps_ok {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "wayland::capture: the compositor did not grant keyboard and pointer access to InputCapture",
        ));
    }
    // Langganan sinyal SEBELUM enable agar tak ada yang terlewat.
    let mut activated = pin!(ic.receive_activated().await.map_err(io_err)?);
    let mut deactivated = pin!(ic.receive_deactivated().await.map_err(io_err)?);
    let mut disabled = pin!(ic.receive_disabled().await.map_err(io_err)?);
    let mut zones_changed = pin!(ic.receive_zones_changed().await.map_err(io_err)?);
    let mut closed = pin!(session.receive_closed().await.map_err(io_err)?);

    let fd = ic
        .connect_to_eis(session, Default::default())
        .await
        .map_err(io_err)?;
    let stream = UnixStream::from(fd);
    let _sock = EiSock(stream.try_clone()?);
    let (hs_tx, hs_rx) = channel();
    let ei = thread::Builder::new()
        .name("tetituts-wl-ei".into())
        .spawn({
            let (core, mailbox) = (core.clone(), mailbox.clone());
            move || ei_main(stream, core, mailbox, hs_tx)
        })?;
    match hs_rx.recv_timeout(HANDSHAKE_TIMEOUT) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "wayland::capture: the compositor did not respond to the libei handshake",
            ))
        }
    }

    let mut zone_set = fetch_zone_set(ic, session).await?;
    ic.enable(session, Default::default())
        .await
        .map_err(io_err)?;
    match ready.take() {
        Some(r) if r.send(Ok(ei)).is_ok() => {}
        _ => return Ok(()), // `start` sudah menyerah
    }

    loop {
        let ev = std::future::poll_fn(|cx| {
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
            if let Poll::Ready(v) = closed.as_mut().poll_next(cx) {
                return Poll::Ready(Ev::Closed(v.is_some()));
            }
            Poll::Pending
        })
        .await;
        let now = Instant::now();
        match ev {
            Ev::Cmd(None) | Ev::Cmd(Some(Cmd::Stop)) => {
                let _ = ic.disable(session, Default::default()).await;
                return Ok(());
            }
            Ev::Cmd(Some(Cmd::SetBarriers {
                rev,
                barriers,
                reply,
            })) => {
                let r = apply_barriers(ic, session, zone_set, &barriers).await;
                match &r {
                    Ok(()) => lock(core).commit_barriers(rev, &barriers),
                    Err(_) => lock(core).clear_barriers(),
                }
                let _ = reply.send(r);
            }
            Ev::Cmd(Some(Cmd::Release { op, reply })) => {
                let r = do_release(ic, session, op).await;
                if let Some(reply) = reply {
                    let _ = reply.send(r);
                }
            }
            Ev::Activated(Some(a)) => {
                let barrier = match a.barrier_id() {
                    Some(ActivatedBarrier::Barrier(id)) => Some(id.get()),
                    _ => None,
                };
                let op = lock(core).activated(now, a.activation_id(), a.cursor_position(), barrier);
                if let Some(op) = op {
                    let _ = do_release(ic, session, op).await; // aktivasi tak dikenal: lepas
                }
            }
            Ev::Deactivated(Some(d)) => lock(core).deactivated(now, d.activation_id()),
            Ev::Disabled(true) => {
                lock(core).disabled(now);
                ic.enable(session, Default::default())
                    .await
                    .map_err(io_err)?; // I4: Enable ulang
            }
            Ev::Zones(Some(z)) => {
                zone_set = match z.zone_set() {
                    Some(v) => v,
                    None => fetch_zone_set(ic, session).await?,
                };
                // Pasang ulang himpunan terkini (rev sama) ke zona baru; gagal -> batal.
                let current = lock(core).installed();
                if let Some((_, barriers)) = current {
                    if apply_barriers(ic, session, zone_set, &barriers)
                        .await
                        .is_err()
                    {
                        lock(core).clear_barriers();
                    }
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
