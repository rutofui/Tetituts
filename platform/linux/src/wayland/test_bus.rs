//! Disposable D-Bus broker for the portal integration tests. No process
//! environment changes and no contact with the user's desktop or clipboard.
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use zbus::{
    connection::Builder,
    message::Header,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

pub(super) const ROOT: &str = "/org/freedesktop/portal/desktop";
pub(super) const OWNER: &str = "org.freedesktop.portal.Desktop";
pub(super) type Options = HashMap<String, OwnedValue>;

pub(super) struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    pub(super) fn new() -> Self {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut bus = Self {
            daemon,
            address: String::new(),
        };
        BufReader::new(bus.daemon.stdout.take().unwrap())
            .read_line(&mut bus.address)
            .unwrap();
        bus
    }

    pub(super) fn connect(&self) -> Builder<'_> {
        Builder::address(self.address.trim()).unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

pub(super) fn path(header: &Header<'_>, kind: &str, token: &OwnedValue) -> OwnedObjectPath {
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

pub(super) async fn respond(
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
