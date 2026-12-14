//! Put a deadline on the Wayland registry and initial round trips. A separate
//! wake socket lets the adapter stop its event loop on drop, even when the
//! compositor is idle or no longer responding.

use rustix::event::{poll, PollFd, PollFlags};
use std::io;
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use wayland_client::{backend::WaylandError, Connection, EventQueue};

pub(super) struct Listener {
    _wake: UnixStream,
}

pub(super) fn listen<S: Send + 'static>(
    name: &str,
    mut queue: EventQueue<S>,
    mut state: S,
    closed: impl FnOnce(&mut S) + Send + 'static,
) -> io::Result<Listener> {
    let (wake, stop) = UnixStream::pair()?;
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            dispatch(&mut queue, &mut state, stop);
            closed(&mut state);
        })?;
    Ok(Listener { _wake: wake })
}

fn dispatch<S>(queue: &mut EventQueue<S>, state: &mut S, stop: UnixStream) {
    while queue.dispatch_pending(state).is_ok() {
        let events = match queue.flush() {
            Ok(()) => PollFlags::IN,
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                PollFlags::IN | PollFlags::OUT
            }
            Err(_) => return,
        };
        let Some(read) = queue.prepare_read() else {
            continue;
        };
        let display = read.connection_fd();
        let mut fds = [
            PollFd::new(&display, events),
            PollFd::new(&stop, PollFlags::IN),
        ];
        if rustix::io::retry_on_intr(|| poll(&mut fds, -1)).is_err() || !fds[1].revents().is_empty()
        {
            return;
        }
        let ready = fds[0].revents();
        if ready.intersects(PollFlags::ERR | PollFlags::HUP | PollFlags::NVAL) {
            return;
        }
        if ready.contains(PollFlags::IN) {
            match read.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return,
            }
        }
    }
}

pub(super) fn connect<T: Send + 'static>(
    init: impl FnOnce(Connection) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    initialize(
        Duration::from_secs(1),
        || Connection::connect_to_env().map_err(|e| io::Error::new(io::ErrorKind::NotConnected, e)),
        init,
    )
}

fn initialize<T: Send + 'static>(
    timeout: Duration,
    open: impl FnOnce() -> io::Result<Connection> + Send + 'static,
    init: impl FnOnce(Connection) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    enum Progress<T> {
        Connected(UnixStream),
        Ready(io::Result<T>),
    }
    let deadline = Instant::now() + timeout;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("tetituts-wayland-init".into())
        .spawn(move || {
            let start = || {
                let conn = open()?;
                let socket = UnixStream::from(conn.as_fd().try_clone_to_owned()?);
                tx.send(Progress::Connected(socket))
                    .map_err(|_| io::ErrorKind::Interrupted)?;
                init(conn)
            };
            let _ = tx.send(Progress::Ready(start()));
        })?;
    let mut socket = None;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Progress::Connected(handle)) => socket = Some(handle),
            Ok(Progress::Ready(result)) => return result,
            Err(e) => {
                if let Some(handle) = socket {
                    let _ = handle.shutdown(Shutdown::Both);
                }
                return Err(match e {
                    mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                    mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
                }
                .into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn stalled_registry_times_out_and_wakes_the_worker() {
        let (client, mut compositor) = UnixStream::pair().unwrap();
        let (notify, returned) = mpsc::channel();
        let result = initialize(
            Duration::from_millis(250),
            move || Connection::from_socket(client).map_err(io::Error::other),
            move |conn| {
                let result = conn.roundtrip();
                let _ = notify.send(result.is_err());
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(returned.recv_timeout(Duration::from_secs(2)).unwrap());
        compositor
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut calls = Vec::new();
        compositor.read_to_end(&mut calls).unwrap();
        assert!(!calls.is_empty());
    }

    #[test]
    fn dropping_adapter_releases_its_dispatch_socket() {
        let (client, mut compositor) = UnixStream::pair().unwrap();
        compositor
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let listener = initialize(
            Duration::from_secs(1),
            move || Connection::from_socket(client).map_err(io::Error::other),
            move |conn| {
                listen("test", conn.new_event_queue::<()>(), (), move |_| {
                    let _ = tx.send(());
                })
            },
        )
        .unwrap();
        drop(listener);
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(compositor.read(&mut [0]).unwrap(), 0);
    }
}
