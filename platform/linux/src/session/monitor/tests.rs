use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};
use zbus::blocking::connection::Builder;

const PATH: &str = "/org/freedesktop/login1/session/test";

struct Bus(Child);
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Manager(bool);
#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    #[zbus(name = "GetSessionByPID")]
    fn by_pid(&self, pid: u32) -> OwnedObjectPath {
        assert_eq!(pid, std::process::id());
        PATH.try_into().unwrap()
    }
    #[zbus(property)]
    fn preparing_for_sleep(&self) -> bool {
        self.0
    }
}

#[derive(Clone)]
struct Session {
    active: Arc<AtomicBool>,
    locked: Arc<AtomicBool>,
}

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl Session {
    #[zbus(property)]
    fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    #[zbus(property)]
    fn locked_hint(&self) -> bool {
        self.locked.load(Ordering::Acquire)
    }
}

#[test]
#[ignore = "requires dbus-daemon for a private logind fixture"]
fn private_logind_reinstalls_both_watches_after_service_loss() {
    use SessionEvent::*;
    let mut bus = Bus(Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap());
    let mut address = String::new();
    BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let connect = || {
        Builder::address(address.trim())
            .unwrap()
            .method_timeout(Duration::from_secs(3))
    };
    let state = Session {
        active: Arc::new(AtomicBool::new(true)),
        locked: Arc::new(AtomicBool::new(false)),
    };
    let start = |asleep| {
        connect()
            .name(DEST)
            .unwrap()
            .serve_at(MANAGER_PATH, Manager(asleep))
            .unwrap()
            .serve_at(PATH, state.clone())
            .unwrap()
            .build()
            .unwrap()
    };
    let (tx, rx) = mpsc::channel();
    let watch = || {
        let client = connect().build().unwrap();
        let events = tx.clone();
        std::thread::spawn(move || {
            let result = monitor(&client, &events);
            let _ = events.send(Locked);
            result.unwrap();
        })
    };
    let expect = |event| assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), event);
    let service = start(false);
    let first = watch();
    expect(DidWake);
    expect(Unlocked);
    let signal = |member| {
        service
            .emit_signal(None::<&str>, PATH, SESSION, member, &())
            .unwrap()
    };
    let property_changed = |name: &str, value: bool| {
        let changed = HashMap::from([(name, OwnedValue::from(value))]);
        service
            .emit_signal(
                None::<&str>,
                PATH,
                PROPERTIES,
                "PropertiesChanged",
                &(SESSION, changed, Vec::<String>::new()),
            )
            .unwrap();
    };
    signal("Lock");
    expect(Locked);
    state.active.store(false, Ordering::Release);
    property_changed("Active", false);
    expect(Locked);
    state.active.store(true, Ordering::Release);
    property_changed("Active", true);
    expect(Locked);
    state.locked.store(true, Ordering::Release);
    signal("Unlock");
    expect(Locked);
    state.locked.store(false, Ordering::Release);
    property_changed("LockedHint", false);
    expect(Unlocked);
    state.active.store(false, Ordering::Release);
    property_changed("Active", false);
    expect(Locked);
    state.active.store(true, Ordering::Release);
    property_changed("Active", true);
    expect(Unlocked);
    // Both edges can arrive before the first property read completes.
    // A short interruption must still stop active input and clipboard work.
    property_changed("LockedHint", true);
    property_changed("LockedHint", false);
    expect(Locked);
    expect(Unlocked);
    property_changed("Active", false);
    property_changed("Active", true);
    expect(Locked);
    expect(Unlocked);
    let sleep = |server: &Connection, value: bool| {
        server
            .emit_signal(
                None::<&str>,
                MANAGER_PATH,
                MANAGER_IFACE,
                "PrepareForSleep",
                &value,
            )
            .unwrap();
    };
    sleep(&service, true);
    expect(WillSleep);
    drop(service);
    expect(Locked);
    first.join().unwrap();

    let replacement = start(true);
    let second = watch();
    expect(WillSleep);
    expect(Unlocked);
    state.locked.store(true, Ordering::Release);
    sleep(&replacement, false);
    expect(Locked);
    expect(DidWake);
    state.locked.store(false, Ordering::Release);
    replacement
        .emit_signal(None::<&str>, PATH, SESSION, "Unlock", &())
        .unwrap();
    expect(Unlocked);
    sleep(&replacement, true);
    expect(WillSleep);
    sleep(&replacement, false);
    expect(Unlocked);
    expect(DidWake);
    replacement
        .emit_signal(
            None::<&str>,
            MANAGER_PATH,
            MANAGER_IFACE,
            "SessionRemoved",
            &("test", zbus::zvariant::ObjectPath::try_from(PATH).unwrap()),
        )
        .unwrap();
    expect(Locked);
    second.join().unwrap();
}
