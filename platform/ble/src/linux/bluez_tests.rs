//! Exercise our actual D-Bus discovery and GATT objects. All connections
//! use the address of a fresh private bus, never the system Bluetooth bus.
use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{atomic::AtomicI16, mpsc::RecvTimeoutError},
};
use zbus::blocking::connection::Builder;

const HCI: &str = "/org/bluez/hci1";
const DEVICE_PATH: &str = "/org/bluez/hci1/dev_11_22_33_44_55_66";
const WAIT: Duration = Duration::from_secs(5);

struct Bus(Child);
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Default)]
struct Radio {
    powered: AtomicBool,
    discovering: AtomicBool,
    signal: AtomicI16,
    registered: AtomicBool,
    advertising: AtomicBool,
}

struct Adapter(Arc<Radio>);

#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn powered(&self) -> bool {
        self.0.powered.load(Ordering::SeqCst)
    }

    fn set_discovery_filter(&self, filter: Props) -> fdo::Result<()> {
        if strs(&filter, "UUIDs") == [SERVICE_UUID]
            && s(&filter, "Transport").as_deref() == Some("le")
        {
            Ok(())
        } else {
            Err(fdo::Error::InvalidArgs("Incorrect service filter".into()))
        }
    }
    fn start_discovery(&self) {
        self.0.discovering.store(true, Ordering::SeqCst);
    }
    fn stop_discovery(&self) {
        self.0.discovering.store(false, Ordering::SeqCst);
    }
}

struct Device(Arc<Radio>);
#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    #[zbus(property, name = "UUIDs")]
    fn uuids(&self) -> Vec<String> {
        vec![SERVICE_UUID.to_owned()]
    }
    #[zbus(property, name = "RSSI")]
    fn rssi(&self) -> i16 {
        self.0.signal.load(Ordering::SeqCst)
    }
    #[zbus(property)]
    fn alias(&self) -> String {
        "Uji 🌱".into()
    }
    fn disconnect(&self) {}
}

struct Applications(Arc<Radio>);
#[zbus::interface(name = "org.bluez.GattManager1")]
impl Applications {
    fn register_application(&self, path: OwnedObjectPath, _opts: Props) {
        self.0
            .registered
            .store(path.as_str() == APP, Ordering::SeqCst);
    }
    fn unregister_application(&self, _path: OwnedObjectPath) {
        self.0.registered.store(false, Ordering::SeqCst);
    }
}

struct Ads(Arc<Radio>);
#[zbus::interface(name = "org.bluez.LEAdvertisingManager1")]
impl Ads {
    fn register_advertisement(&self, path: OwnedObjectPath, _opts: Props) {
        self.0
            .advertising
            .store(path.as_str() == ADV_PATH, Ordering::SeqCst);
    }
    fn unregister_advertisement(&self, _path: OwnedObjectPath) {
        self.0.advertising.store(false, Ordering::SeqCst);
    }
}

#[test]
#[ignore = "requires dbus-daemon for a private BlueZ test bus"]
fn private_bluez_discovers_updates_and_restarts_gatt() {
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
    let radio = Arc::new(Radio::default());
    let service = connect()
        .name(BLUEZ)
        .unwrap()
        .serve_at("/", fdo::ObjectManager)
        .unwrap()
        .serve_at(HCI, Adapter(radio.clone()))
        .unwrap()
        .serve_at(HCI, Applications(radio.clone()))
        .unwrap()
        .serve_at(HCI, Ads(radio.clone()))
        .unwrap()
        .serve_at(DEVICE_PATH, Device(radio.clone()))
        .unwrap()
        .build()
        .unwrap();
    let central = Central {
        conn: connect().build().unwrap(),
        scan: Mutex::new(None),
    };
    let scan = |tx| central.start_scan(connect().build().unwrap(), tx);
    assert_eq!(
        scan(channel().0).unwrap_err().kind(),
        io::ErrorKind::NotConnected
    );
    radio.powered.store(true, Ordering::SeqCst);
    radio.signal.store(-76, Ordering::SeqCst);
    let (tx, rx) = channel();
    scan(tx).unwrap();
    let c = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(c.id, DEVICE_PATH);
    assert_eq!(c.name, "Uji 🌱");
    assert_eq!(c.rssi, Some(-76));
    assert!(radio.discovering.load(Ordering::SeqCst));
    radio.signal.store(-45, Ordering::SeqCst);
    assert_eq!(rx.recv_timeout(WAIT).unwrap().rssi, Some(-45));
    radio.powered.store(false, Ordering::SeqCst);
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    ));
    assert!(!radio.discovering.load(Ordering::SeqCst));
    radio.powered.store(true, Ordering::SeqCst);
    let (tx, rx) = channel();
    scan(tx).unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap().id, DEVICE_PATH);
    central.browse(false, channel().0).unwrap();
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    ));

    let peripheral = Peripheral {
        conn: connect().build().unwrap(),
        active: Mutex::new(None),
    };
    let dest = peripheral.conn.unique_name().unwrap().as_str();
    // A powered-off adapter or a vanished daemon does not have to call
    // Release. All three interruptions must still allow immediate reuse.
    for seq in 1..=5u8 {
        radio.powered.store(true, Ordering::SeqCst);
        let (tx, incoming) = channel();
        peripheral.advertise(true, tx).unwrap();
        assert!(radio.registered.load(Ordering::SeqCst));
        assert!(radio.advertising.load(Ordering::SeqCst));
        let ad = Proxy::new(&service, dest, ADV_PATH, "org.bluez.LEAdvertisement1").unwrap();
        assert_eq!(
            ad.get_property::<Vec<String>>("ServiceUUIDs").unwrap(),
            [SERVICE_UUID]
        );
        let tx = Proxy::new(&service, dest, TX_PATH, CHAR).unwrap();
        let rx = Proxy::new(&service, dest, RX_PATH, CHAR).unwrap();
        assert_eq!(tx.get_property::<String>("UUID").unwrap(), CHAR_TX_UUID);
        assert_eq!(rx.get_property::<String>("UUID").unwrap(), CHAR_RX_UUID);
        tx.call::<_, _, ()>("StartNotify", &()).unwrap();
        let mut end = incoming.recv_timeout(WAIT).unwrap();
        assert!(tx.call::<_, _, ()>("StartNotify", &()).is_err());
        let options = HashMap::from([
            (
                "device",
                Value::new(ObjectPath::from_static_str_unchecked(DEVICE_PATH)),
            ),
            ("mtu", Value::new(188u16)),
        ]);
        rx.call::<_, _, ()>("WriteValue", &(vec![seq; 160], options))
            .unwrap();
        assert_eq!(end.mtu(), 185);
        assert_eq!(end.try_recv().unwrap(), Some(vec![seq; 160]));
        // Observe the actual TX PropertiesChanged event on the bus as a
        // subscribed peer would, including the ATT payload boundary.
        let rule = MatchRule::builder()
            .msg_type(MsgType::Signal)
            .sender(dest)
            .unwrap()
            .interface("org.freedesktop.DBus.Properties")
            .unwrap()
            .member("PropertiesChanged")
            .unwrap()
            .path(TX_PATH)
            .unwrap()
            .build();
        let mut signals = MessageIterator::for_match_rule(rule, &service, None).unwrap();
        let (sent, received) = channel();
        thread::spawn(move || {
            if let Some(Ok(msg)) = signals.next() {
                let (iface, changed, _) = msg
                    .body()
                    .deserialize::<(String, Props, Vec<String>)>()
                    .unwrap();
                let _ = sent.send((iface, bytes(&changed["Value"]).unwrap()));
            }
        });
        end.try_send(&[seq; 185]).unwrap();
        assert_eq!(
            received.recv_timeout(WAIT).unwrap(),
            (CHAR.to_owned(), vec![seq; 185])
        );
        match seq {
            2 => {
                radio.powered.store(false, Ordering::SeqCst);
                service
                    .emit_signal(
                        None::<&str>,
                        HCI,
                        "org.freedesktop.DBus.Properties",
                        "PropertiesChanged",
                        &(
                            ADAPTER,
                            HashMap::from([("Powered", Value::new(false))]),
                            Vec::<String>::new(),
                        ),
                    )
                    .unwrap();
            }
            3 => service
                .emit_signal(
                    None::<&str>,
                    "/",
                    "org.freedesktop.DBus.ObjectManager",
                    "InterfacesRemoved",
                    &(ObjectPath::from_static_str_unchecked(HCI), vec![ADAPTER]),
                )
                .unwrap(),
            4 => assert!(service.release_name(BLUEZ).unwrap()),
            _ => ad.call::<_, _, ()>("Release", &()).unwrap(),
        }
        assert!(
            matches!(
                incoming.recv_timeout(WAIT),
                Err(RecvTimeoutError::Disconnected)
            ),
            "incoming subscription survived interruption {seq}"
        );
        assert!(end.try_recv().is_err());
        if seq == 4 {
            service.request_name(BLUEZ).unwrap();
        }
        peripheral.advertise(false, channel().0).unwrap();
        assert!(!radio.registered.load(Ordering::SeqCst));
        assert!(!radio.advertising.load(Ordering::SeqCst));
    }
}
