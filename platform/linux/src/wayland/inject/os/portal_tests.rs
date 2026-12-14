//! Exercise real portal messages and fd passing on a disposable session bus.
//! The test never opens a real desktop portal or system clipboard.
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use tetituts::ports::{ClipCaps, ClipContent, ClipWriteError, ClipboardBackend};
use zbus::{
    connection::Builder,
    message::Header,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const ROOT: &str = "/org/freedesktop/portal/desktop";
const OWNER: &str = "org.freedesktop.portal.Desktop";
const CLIP: &str = "org.freedesktop.portal.Clipboard";
type Options = HashMap<String, OwnedValue>;

struct Bus(Child);
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Default)]
struct Mock {
    grant: AtomicBool,
    requested: AtomicBool,
    session: Mutex<Option<OwnedObjectPath>>,
    advertised: Mutex<Vec<String>>,
    output: Mutex<Option<std::io::PipeReader>>,
    written: Mutex<Option<(u32, bool)>>,
}

fn path(header: &Header<'_>, kind: &str, token: &OwnedValue) -> OwnedObjectPath {
    let sender = header
        .sender()
        .unwrap()
        .trim_start_matches(':')
        .replace('.', "_");
    let token = <&str>::try_from(token).unwrap();
    format!("{ROOT}/{kind}/{sender}/{token}")
        .try_into()
        .unwrap()
}

async fn respond(
    bus: &zbus::Connection,
    header: &Header<'_>,
    opts: &Options,
    values: HashMap<&str, Value<'_>>,
) -> OwnedObjectPath {
    let request = path(header, "request", &opts["handle_token"]);
    bus.emit_signal(
        header.sender().cloned(),
        &request,
        "org.freedesktop.portal.Request",
        "Response",
        &(0u32, values),
    )
    .await
    .unwrap();
    request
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
        let enabled =
            self.0.requested.load(Ordering::Acquire) && self.0.grant.load(Ordering::Acquire);
        respond(
            bus,
            &header,
            &options,
            HashMap::from([
                ("devices", Value::from(3u32)),
                ("clipboard_enabled", Value::from(enabled)),
            ]),
        )
        .await
    }

    #[zbus(name = "ConnectToEIS")]
    fn connect_to_eis(&self, _session: OwnedObjectPath, _options: Options) -> OwnedFd {
        let (stream, _) = UnixStream::pair().unwrap();
        std::os::fd::OwnedFd::from(stream).into()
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
        if mime == "text/plain" {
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
        let ours = client.write_text("to desktop", initial + 1).unwrap();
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
