//! Exercise real portal messages and fd passing on a disposable session bus.
//! The test never opens a real desktop portal or system clipboard.
use super::*;
use crate::wayland::test_bus::{path, respond, Bus, Options, OWNER, ROOT};
use std::collections::HashMap;
use std::io::{Read, Write};
use tetituts::ports::{ClipCaps, ClipContent, ClipWriteError, ClipboardBackend};
use zbus::{
    message::Header,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const CLIP: &str = "org.freedesktop.portal.Clipboard";

#[test]
fn desktop_error_is_not_reported_as_declined_consent() {
    use ashpd::desktop::ResponseError;
    let kind = |response| portal_err(ashpd::Error::Response(response)).kind();
    assert_eq!(
        kind(ResponseError::Cancelled),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(kind(ResponseError::Other), io::ErrorKind::Other);
    let stale = zbus::fdo::Error::UnknownObject("session ended".into());
    assert_eq!(
        portal_err(ashpd::Error::Zbus(zbus::Error::FDO(Box::new(stale)))).kind(),
        io::ErrorKind::Other
    );
}

#[derive(Default)]
struct Mock {
    grant: AtomicBool,
    missing_eis: AtomicBool,
    keyboard_only: AtomicBool,
    hold_consent: AtomicBool,
    awaiting_response: AtomicBool,
    requested: AtomicBool,
    session: Mutex<Option<OwnedObjectPath>>,
    advertised: Mutex<Vec<String>>,
    output: Mutex<Option<std::io::PipeReader>>,
    eis: Mutex<Option<UnixStream>>,
    written: Mutex<Option<(u32, bool)>>,
}

struct Desktop(Arc<Mock>);
#[zbus::interface(name = "org.freedesktop.portal.RemoteDesktop")]
impl Desktop {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    async fn create_session(
        &self,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        let session = path(&header, "session", &options["session_handle_token"]);
        *self.0.session.lock().unwrap() = Some(session.clone());
        respond(
            bus,
            &header,
            &options,
            HashMap::from([("session_handle", Value::from(session.as_str()))]),
        )
        .await
    }

    async fn select_devices(
        &self,
        _session: OwnedObjectPath,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        respond(bus, &header, &options, HashMap::new()).await
    }

    async fn start(
        &self,
        _session: OwnedObjectPath,
        _parent: String,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        if self.0.hold_consent.load(Ordering::Acquire) {
            // Return the request path without sending the Response signal.
            self.0.awaiting_response.store(true, Ordering::Release);
            return path(&header, "request", &options["handle_token"]);
        }
        let enabled =
            self.0.requested.load(Ordering::Acquire) && self.0.grant.load(Ordering::Acquire);
        respond(
            bus,
            &header,
            &options,
            HashMap::from([
                (
                    "devices",
                    Value::from(if self.0.keyboard_only.load(Ordering::Acquire) {
                        1u32
                    } else {
                        3u32
                    }),
                ),
                ("clipboard_enabled", Value::from(enabled)),
            ]),
        )
        .await
    }

    #[zbus(name = "ConnectToEIS")]
    fn connect_to_eis(
        &self,
        _session: OwnedObjectPath,
        _options: Options,
    ) -> zbus::fdo::Result<OwnedFd> {
        if self.0.missing_eis.load(Ordering::Acquire) {
            return Err(zbus::fdo::Error::UnknownMethod("ConnectToEIS".into()));
        }
        let (stream, peer) = UnixStream::pair().unwrap();
        *self.0.eis.lock().unwrap() = Some(peer);
        Ok(std::os::fd::OwnedFd::from(stream).into())
    }
}

struct Clip(Arc<Mock>);
#[zbus::interface(name = "org.freedesktop.portal.Clipboard")]
impl Clip {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    fn request_clipboard(&self, session: OwnedObjectPath, _options: Options) {
        self.0.requested.store(
            self.0.session.lock().unwrap().as_ref() == Some(&session),
            Ordering::Release,
        );
    }

    fn set_selection(&self, _session: OwnedObjectPath, mut options: Options) {
        *self.0.advertised.lock().unwrap() = options
            .remove("mime_types")
            .map(|v| Vec::<String>::try_from(v).unwrap())
            .unwrap_or_default();
    }

    fn selection_read(&self, _session: OwnedObjectPath, mime: &str) -> OwnedFd {
        let (reader, mut writer) = std::io::pipe().unwrap();
        if matches!(mime, "text/plain" | "UTF8_STRING") {
            writer.write_all(b"from desktop").unwrap();
        }
        std::os::fd::OwnedFd::from(reader).into()
    }

    fn selection_write(&self, _session: OwnedObjectPath, _serial: u32) -> OwnedFd {
        let (reader, writer) = std::io::pipe().unwrap();
        *self.0.output.lock().unwrap() = Some(reader);
        std::os::fd::OwnedFd::from(writer).into()
    }

    fn selection_write_done(&self, _session: OwnedObjectPath, serial: u32, success: bool) {
        *self.0.written.lock().unwrap() = Some((serial, success));
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready() {
        assert!(Instant::now() < deadline, "private portal signal timeout");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "requires dbus-daemon for an isolated session bus"]
fn private_portal_clipboard_grant_read_write_and_revoke() {
    let bus = Bus::new();
    let connect = || bus.connect();
    let state = Arc::new(Mock::default());
    let service = zbus::block_on(
        connect()
            .name(OWNER)
            .unwrap()
            .serve_at(ROOT, Desktop(state.clone()))
            .unwrap()
            .serve_at(ROOT, Clip(state.clone()))
            .unwrap()
            .build(),
    )
    .unwrap();
    let conn = zbus::block_on(connect().build()).unwrap();
    let rd = zbus::block_on(RemoteDesktop::with_connection(conn)).unwrap();
    // Simulate shutting down with the dialog still visible. A fresh
    // attempt on the same bus must be able to complete afterwards.
    state.hold_consent.store(true, Ordering::Release);
    let pending = Arc::new(zbus::block_on(rd.create_session(Default::default())).unwrap());
    let stop = AtomicBool::new(false);
    let client = portal::Client::new("cancelled");
    let (result, ()) = zbus::block_on(futures_lite::future::zip(
        open_portal(&rd, &pending, Some(client.clone()), &stop),
        async {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !state.awaiting_response.load(Ordering::Acquire) {
                assert!(Instant::now() < deadline);
                async_io::Timer::after(Duration::from_millis(5)).await;
            }
            stop.store(true, Ordering::Release);
        },
    ));
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Interrupted);
    assert_eq!(client.caps(), ClipCaps::default());
    state.hold_consent.store(false, Ordering::Release);
    // A partial grant cannot drive the pointer. Do not claim readiness or
    // activate a clipboard session while input permission is incomplete.
    state.keyboard_only.store(true, Ordering::Release);
    state.grant.store(true, Ordering::Release);
    let partial = Arc::new(zbus::block_on(rd.create_session(Default::default())).unwrap());
    let result = zbus::block_on(open_portal(
        &rd,
        &partial,
        Some(client.clone()),
        &AtomicBool::new(false),
    ));
    assert_eq!(
        result.err().unwrap().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(client.caps(), ClipCaps::default());
    state.keyboard_only.store(false, Ordering::Release);
    // A v2 broker can front an older implementation with no ConnectToEIS.
    // Another consent prompt cannot fix an absent method.
    state.missing_eis.store(true, Ordering::Release);
    state.grant.store(true, Ordering::Release);
    let session = Arc::new(zbus::block_on(rd.create_session(Default::default())).unwrap());
    let result = zbus::block_on(open_portal(
        &rd,
        &session,
        Some(client.clone()),
        &AtomicBool::new(false),
    ));
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Unsupported);
    assert_eq!(client.caps(), ClipCaps::default());
    state.missing_eis.store(false, Ordering::Release);
    for granted in [false, true] {
        state.requested.store(false, Ordering::Release);
        state.grant.store(granted, Ordering::Release);
        let session = Arc::new(zbus::block_on(rd.create_session(Default::default())).unwrap());
        let mut client = portal::Client::new("test");
        let (_stream, guard) = zbus::block_on(open_portal(
            &rd,
            &session,
            Some(client.clone()),
            &AtomicBool::new(false),
        ))
        .unwrap();
        assert!(state.requested.load(Ordering::Acquire));
        assert_eq!(guard.is_some(), granted);
        assert_eq!(
            client.caps(),
            ClipCaps {
                text: granted,
                files: granted
            }
        );
        if !granted {
            assert_eq!(client.change_token(), 0);
            continue;
        }
        let path = state.session.lock().unwrap().clone().unwrap();
        let initial = client.change_token();
        let changed = |session: &OwnedObjectPath| {
            let options = HashMap::from([("mime_types", Value::from(vec!["text/plain"]))]);
            zbus::block_on(service.emit_signal(
                None::<&str>,
                ROOT,
                CLIP,
                "SelectionOwnerChanged",
                &(session, options),
            ))
            .unwrap();
        };
        changed(&OwnedObjectPath::try_from("/unrelated").unwrap());
        changed(&path);
        until(|| client.change_token() > initial);
        assert_eq!(client.change_token(), initial + 1);
        assert_eq!(
            client.read().unwrap().content,
            ClipContent::Text("from desktop".into())
        );
        assert!(matches!(
            client.write_text("obsolete", initial),
            Err(ClipWriteError::Changed)
        ));
        // Some GNOME sessions wrap the array in a single-field D-Bus
        // structure. A local copy must still invalidate the preceding token.
        let gnome = |ours, mimes| {
            let options = HashMap::from([
                ("session_is_owner", Value::from(ours)),
                ("mime_types", Value::from((mimes,))),
            ]);
            zbus::block_on(service.emit_signal(
                None::<&str>,
                ROOT,
                CLIP,
                "SelectionOwnerChanged",
                &(&path, options),
            ))
            .unwrap();
        };
        gnome(true, vec!["text/plain"]);
        gnome(false, vec!["UTF8_STRING", "text/plain"]);
        until(|| client.change_token() > initial + 1);
        assert_eq!(client.change_token(), initial + 2);
        assert_eq!(
            client.read().unwrap().content,
            ClipContent::Text("from desktop".into())
        );
        let ours = client.write_text("to desktop", initial + 2).unwrap();
        assert!(client.peek().unwrap().ours);
        assert!(state
            .advertised
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == "text/plain"));
        zbus::block_on(service.emit_signal(
            None::<&str>,
            ROOT,
            CLIP,
            "SelectionTransfer",
            &(&path, "text/plain", 17u32),
        ))
        .unwrap();
        until(|| state.written.lock().unwrap().is_some());
        assert_eq!(*state.written.lock().unwrap(), Some((17, true)));
        let mut bytes = Vec::new();
        state
            .output
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"to desktop");
        assert!(!client.clear_if_token(initial).unwrap());
        assert!(client.clear_if_token(ours).unwrap());
        // Hold a pipe open without reading. Changing ownership must discard
        // the old payload promptly, even before the five-second I/O timeout.
        let large = "x".repeat(tetituts::clipboard::MAX_TEXT_BYTES);
        let start_stalled = |serial: u32| {
            *state.written.lock().unwrap() = None;
            zbus::block_on(service.emit_signal(
                None::<&str>,
                ROOT,
                CLIP,
                "SelectionTransfer",
                &(&path, "text/plain", serial),
            ))
            .unwrap();
            until(|| state.output.lock().unwrap().is_some());
        };
        let token = client.write_text(&large, client.change_token()).unwrap();
        start_stalled(18);
        changed(&path);
        until(|| client.change_token() != token);
        until(|| *state.written.lock().unwrap() == Some((18, false)));
        drop(state.output.lock().unwrap().take());
        client.write_text(&large, client.change_token()).unwrap();
        start_stalled(19);
        let info = HashMap::<String, OwnedValue>::new();
        zbus::block_on(service.emit_signal(
            None::<&str>,
            &path,
            "org.freedesktop.portal.Session",
            "Closed",
            &info,
        ))
        .unwrap();
        until(|| client.change_token() == 0);
        assert_eq!(client.caps(), ClipCaps::default());
        assert!(client.read().is_err());
        let mut partial = Vec::new();
        state
            .output
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .read_to_end(&mut partial)
            .unwrap();
        assert!(partial.len() < large.len());
        drop(guard);
    }
}

#[test]
fn absolute_motion_uses_the_device_owning_the_destination() {
    let display = |x| DeviceDesc {
        resumed: true,
        pointer_absolute: true,
        regions: vec![Rect {
            x,
            y: -10,
            w: 1440,
            h: 900,
        }],
        ..Default::default()
    };
    let devices = [display(0), display(1440)];
    let select = |x, y| {
        devices
            .iter()
            .position(|d| wants(d, &Cmd::Absolute { x, y }))
    };
    assert_eq!(select(0.0, -10.0), Some(0));
    assert_eq!(select(1439.0, 889.0), Some(0));
    assert_eq!(select(1440.0, 0.0), Some(1));
    assert_eq!(select(2879.0, 889.0), Some(1));
    assert_eq!(select(2880.0, 889.0), None);
    assert_eq!(select(0.0, 890.0), None);
    assert_eq!(select(f32::NAN, 0.0), None);
}

#[test]
fn readiness_follows_the_combined_live_seat() {
    let mut state = State::default();
    let keyboard = DeviceDesc {
        resumed: true,
        keyboard: true,
        ..Default::default()
    };
    let pointer = DeviceDesc {
        resumed: true,
        pointer: true,
        button: true,
        scroll: true,
        ..Default::default()
    };
    state.descs.push(keyboard);
    state.update_devices();
    assert!(matches!(state.phase(), Phase::Pending));
    state.descs.push(pointer);
    state.update_devices();
    assert!(matches!(state.phase(), Phase::Ready));
    state.descs[0].resumed = false;
    state.update_devices();
    assert!(matches!(state.phase(), Phase::Paused));
    state.descs[0].resumed = true;
    state.update_devices();
    assert!(matches!(state.phase(), Phase::Ready));
    state.descs.pop();
    state.update_devices();
    assert!(matches!(state.phase(), Phase::Paused));
    state.closed = Some(io::ErrorKind::BrokenPipe);
    assert!(matches!(
        state.phase(),
        Phase::Closed {
            established: true,
            ..
        }
    ));
}

#[test]
fn fractional_scroll_survives_on_mutter_and_native_v120_desktops() {
    assert_eq!(wheel_event(true, 30, -60), WheelEvent::Pixels(2.5, -5.0));
    assert_eq!(wheel_event(true, -120, 240), WheelEvent::Steps(-120, 240));
    assert_eq!(wheel_event(false, 30, -60), WheelEvent::Steps(30, -60));
    assert_eq!(
        wheel_event(true, i32::MAX, i32::MIN),
        WheelEvent::Steps(960, -960)
    );
}

#[test]
#[ignore = "requires dbus-daemon for an isolated session bus"]
fn private_revocation_stops_a_stalled_handshake_without_clipboard() {
    for owner_lost in [false, true] {
        let bus = Bus::new();
        let mock = Arc::new(Mock::default());
        let service = zbus::block_on(
            bus.connect()
                .name(OWNER)
                .unwrap()
                .serve_at(ROOT, Desktop(mock.clone()))
                .unwrap()
                .build(),
        )
        .unwrap();
        let conn = zbus::block_on(bus.connect().build()).unwrap();
        let state = Mutex::new(State::default());
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let worker = scope.spawn(|| run_with_connection(conn, &state, &stop, None));
            until(|| mock.eis.lock().unwrap().is_some());
            // Keep the EIS server end open and silent. Revocation must be
            // noticed on D-Bus, not delayed until socket EOF or timeout.
            let start = Instant::now();
            let expected = if owner_lost {
                assert!(zbus::block_on(service.release_name(OWNER)).unwrap());
                io::ErrorKind::BrokenPipe
            } else {
                let path = mock.session.lock().unwrap().clone().unwrap();
                let info = HashMap::<String, OwnedValue>::new();
                zbus::block_on(service.emit_signal(
                    None::<&str>,
                    &path,
                    "org.freedesktop.portal.Session",
                    "Closed",
                    &info,
                ))
                .unwrap();
                io::ErrorKind::PermissionDenied
            };
            assert_eq!(worker.join().unwrap().unwrap_err().kind(), expected);
            assert!(start.elapsed() < Duration::from_secs(2));
            assert_eq!(lock(&state).closed, Some(expected));
        });
    }
}
