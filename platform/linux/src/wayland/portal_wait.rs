//! Portal operations must not keep a worker or a desktop session alive
//! indefinitely. User consent has no deadline, but it can be cancelled.
use ashpd::desktop::{Session, SessionPortal};
use async_io::Timer;
use futures_lite::future;
use futures_util::lock::Mutex;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zbus::zvariant::{serialized::Context, to_bytes, OwnedObjectPath, LE};

// The broker can advertise RemoteDesktop v2 even if the desktop backend
// cannot connect to EIS. Match the D-Bus error name, never localized text.
fn missing_api(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::InterfaceNotFound => true,
        zbus::Error::MethodError(name, ..) => matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.UnknownMethod"
                | "org.freedesktop.DBus.Error.UnknownInterface"
                | "org.freedesktop.DBus.Error.NotSupported"
        ),
        zbus::Error::FDO(e) => matches!(
            **e,
            zbus::fdo::Error::UnknownMethod(_)
                | zbus::fdo::Error::UnknownInterface(_)
                | zbus::fdo::Error::NotSupported(_)
        ),
        _ => false,
    }
}

/// Only an explicit cancellation or denial indicates a permission problem.
/// A failed request or expired session can be retried without changing permissions.
pub(super) fn error_kind(e: &ashpd::Error) -> io::ErrorKind {
    use ashpd::{desktop::ResponseError, Error, PortalError};
    use io::ErrorKind as Kind;
    match e {
        Error::Response(ResponseError::Cancelled)
        | Error::Portal(PortalError::NotAllowed(_) | PortalError::Cancelled(_)) => {
            Kind::PermissionDenied
        }
        Error::Portal(PortalError::InvalidArgument(_)) => Kind::InvalidInput,
        Error::PortalNotFound(_) | Error::RequiresVersion(..) => Kind::Unsupported,
        Error::Zbus(err) | Error::Portal(PortalError::ZBus(err)) if missing_api(err) => {
            Kind::Unsupported
        }
        _ => Kind::Other,
    }
}

/// A portal session belongs to the broker that created it. A replacement
/// can reuse the well-known bus name while the old EIS socket is still open.
/// Subscribe before requesting a grant, including while consent is pending.
pub(super) async fn broker_loss(
    conn: &zbus::Connection,
) -> io::Result<impl Future<Output = io::Error> + 'static> {
    use futures_lite::StreamExt;
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    let bus = zbus::fdo::DBusProxy::new(conn)
        .await
        .map_err(io::Error::other)?;
    let mut owners = bus
        .receive_name_owner_changed_with_args(&[(0, PORTAL)])
        .await
        .map_err(io::Error::other)?;
    if !bus
        .name_has_owner(PORTAL.try_into().map_err(io::Error::other)?)
        .await
        .map_err(io::Error::other)?
    {
        return Err(io::ErrorKind::BrokenPipe.into());
    }
    Ok(async move {
        let _ = owners.next().await;
        io::ErrorKind::BrokenPipe.into()
    })
}

/// Session::path is private in ashpd. Its D-Bus representation is the
/// session object path, also carried by every capture and clipboard signal.
pub(super) fn session_path<T: SessionPortal>(session: &Session<T>) -> io::Result<OwnedObjectPath> {
    let bytes = to_bytes(Context::new_dbus(LE, 0), session).map_err(io::Error::other)?;
    let (path, _) = bytes.deserialize().map_err(io::Error::other)?;
    Ok(path)
}

pub(super) const STARTUP: Duration = Duration::from_secs(10);
pub(super) const POLL: Duration = Duration::from_millis(50);
const CLEANUP: Duration = Duration::from_millis(400);
static DIALOG: Mutex<()> = Mutex::new(());
static PARENT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Hold the consent queue while the desktop maps its first window.
/// Headless adapters and sessions without a window never take this slot.
pub fn defer_input_dialogs() -> Option<impl Drop> {
    DIALOG.try_lock()
}

/// The desktop process owns a single GTK workspace and its exported handle.
/// Only GTK owns the surface; portal workers receive a copy of its identifier.
pub fn set_input_dialog_parent(handle: Option<&str>) {
    *PARENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        handle.filter(|s| !s.is_empty()).map(str::to_owned);
}

pub(super) fn parent_window() -> Option<ashpd::WindowIdentifier> {
    PARENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .map(ashpd::WindowIdentifier::from_xdg_foreign_exported)
}

pub(super) async fn cancellable<T>(
    stop: &AtomicBool,
    task: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    // Check first so that a queued, already-cancelled start never opens a dialog.
    future::or(
        async {
            while !stop.load(Ordering::Acquire) {
                Timer::after(POLL).await;
            }
            Err(io::ErrorKind::Interrupted.into())
        },
        task,
    )
    .await
}

/// InputCapture and RemoteDesktop can both start at login. Never put one
/// consent dialog on top of another, or keep the second one queued after
/// locking, turning off control, or closing the application.
pub(super) async fn consent<T>(
    stop: &AtomicBool,
    request: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    queued_consent(&DIALOG, stop, request).await
}

async fn queued_consent<T>(
    queue: &Mutex<()>,
    stop: &AtomicBool,
    request: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    cancellable(stop, async {
        let _slot = queue.lock().await;
        // Cancellation can race the previous dialog releasing its slot.
        if stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        request.await
    })
    .await
}

pub(super) async fn bounded<T>(
    timeout: Duration,
    task: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    future::or(task, async {
        Timer::after(timeout).await;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "The desktop portal did not respond",
        ))
    })
    .await
}

/// Closing a session is best effort, e.g. when the compositor has exited.
pub(super) async fn cleanup(task: impl Future) {
    future::or(
        async {
            let _ = task.await;
        },
        async {
            Timer::after(CLEANUP).await;
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;
    use std::time::Instant;

    #[test]
    #[ignore = "requires dbus-daemon for an isolated session bus"]
    fn private_broker_replacement_ends_the_old_grant() {
        use crate::wayland::test_bus::{Bus, OWNER};
        let bus = Bus::new();
        zbus::block_on(async {
            let client = bus.connect().build().await.unwrap();
            assert!(broker_loss(&client).await.is_err());
            let first = bus.connect().name(OWNER).unwrap().build().await.unwrap();
            let mut loss = std::pin::pin!(broker_loss(&client).await.unwrap());
            // A different service starting or stopping must not interrupt input.
            let unrelated = bus
                .connect()
                .name("org.example.Other")
                .unwrap()
                .build()
                .await
                .unwrap();
            assert!(unrelated.release_name("org.example.Other").await.unwrap());
            assert!(future::poll_once(loss.as_mut()).await.is_none());
            assert!(first.release_name(OWNER).await.unwrap());
            let _second = bus.connect().name(OWNER).unwrap().build().await.unwrap();
            let reason = bounded(Duration::from_secs(2), async { Ok(loss.await) })
                .await
                .unwrap();
            assert_eq!(reason.kind(), io::ErrorKind::BrokenPipe);
        });
    }

    #[test]
    fn a_stalled_call_and_close_drop_their_futures() {
        let start = Instant::now();
        zbus::block_on(async {
            let result = bounded(POLL, pending::<io::Result<()>>()).await;
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
            cleanup(pending::<()>()).await;
        });
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_waiting_prompt_can_be_cancelled_without_disturbing_the_first() {
        zbus::block_on(async {
            let queue = Mutex::new(());
            let first = queue.lock().await;
            let stop = AtomicBool::new(false);
            let (second, ()) = future::zip(
                queued_consent::<()>(&queue, &stop, async { panic!("overlapping dialog") }),
                async {
                    Timer::after(POLL).await;
                    stop.store(true, Ordering::Release);
                },
            )
            .await;
            assert_eq!(second.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert!(queue.try_lock().is_none());
            drop(first);
            // A fresh request can appear even after a previous denial.
            let active = AtomicBool::new(false);
            let denied = queued_consent::<()>(&queue, &active, async {
                Err(io::ErrorKind::PermissionDenied.into())
            })
            .await;
            assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            queued_consent(&queue, &active, async { Ok(()) })
                .await
                .unwrap();
        });
    }

    #[test]
    fn consent_is_interruptible_and_does_not_start_after_cancellation() {
        let stop = AtomicBool::new(false);
        zbus::block_on(async {
            let (r, ()) = future::zip(cancellable(&stop, pending::<io::Result<()>>()), async {
                Timer::after(POLL).await;
                stop.store(true, Ordering::Release);
            })
            .await;
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
            let r = cancellable::<()>(&stop, async { panic!("opened a cancelled dialog") }).await;
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        });
    }
}
