//! Backend BLE Linux: BlueZ lewat D-Bus (crate `zbus`, API blocking, Rust murni).
//!
//! Antarmuka ke `lib.rs`: `Central` (browse/connect) dan `Peripheral`
//! (advertise). Pesan = satu nilai karakteristik <= mtu.
//!
//! Penyederhanaan (disengaja, terdokumentasi):
//! - Satu adaptor per peran. Utamakan yang menyala dan menyediakan antarmuka yang dibutuhkan.
//! - Browse = polling `GetManagedObjects` tiap detik selama `StartDiscovery` aktif (bukan sinyal
//!   `InterfacesAdded`: iterator sinyal blocking tidak bisa dihentikan). Perubahan nama dan
//!   RSSI dikirim per path. ID kandidat = object path perangkat (`/org/bluez/hci0/dev_AA_BB_..`); `connect`
//!   juga menerima alamat `AA:BB:CC:DD:EE:FF` (dicari di perangkat yang dikenal BlueZ).
//! - Peripheral: satu central sekaligus (`StartNotify` kedua saat pipa aktif ditolak, karena
//!   BlueZ tidak menyebut perangkat di `StartNotify`). mtu awal 20, diperbarui dari opsi `mtu`
//!   pada `WriteValue` (BlueZ >= 5.5x). Iklan memuat UUID 128-bit + nama lokal `Tetituts`
//!   (31 byte, persis muat).
//! - Pipa peripheral yang di-drop memutus central lewat `Device1.Disconnect` pada perangkat yang
//!   terakhir menulis.
//! - Tidak diimplementasikan: pairing/bonding, beberapa adaptor, `AcquireWrite/AcquireNotify`
//!   (L2CAP/fd). Galat adaptor/izin dipetakan: Bluetooth mati -> galat jelas, tanpa BlueZ ->
//!   `Unsupported`, ditolak polkit/D-Bus -> `PermissionDenied`.
//!
//! Benang: setiap koneksi memakai satu benang penguras (pipa -> radio) dan satu benang sinyal
//! (radio -> pipa). Waker pipa tidak dipanggil sambil memegang `Mutex`. Tes unit tidak menyentuh
//! radio maupun bus.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use tetituts::ports::{BleCandidate, MessagePipe};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::fdo;
use zbus::message::Type as MsgType;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{DBusError, MatchRule};

use crate::pipe::{pipe, spawn_drain, PipeDriver};
use crate::{CHAR_RX_UUID, CHAR_TX_UUID, SERVICE_UUID};

/// Batas `connect` (hubung + resolusi layanan + subscribe).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Kedalaman antrean pipa per arah (pesan).
const PIPE_DEPTH: usize = 256;
/// mtu cadangan (payload ATT default 23 - 3).
const FALLBACK_MTU: usize = 20;
/// Nama lokal di iklan.
const LOCAL_NAME: &str = "Tetituts";
/// Selang polling browse.
const POLL: Duration = Duration::from_secs(1);

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const CHAR: &str = "org.bluez.GattCharacteristic1";
const GATT_MGR: &str = "org.bluez.GattManager1";
const ADV_MGR: &str = "org.bluez.LEAdvertisingManager1";

const APP: &str = "/org/tetituts/ble";
const SVC_PATH: &str = "/org/tetituts/ble/service0";
const TX_PATH: &str = "/org/tetituts/ble/service0/char0";
const RX_PATH: &str = "/org/tetituts/ble/service0/char1";
const ADV_PATH: &str = "/org/tetituts/ble/advertisement0";

type Props = HashMap<String, OwnedValue>;
type Managed = HashMap<OwnedObjectPath, HashMap<String, Props>>;

// ---------------------------------------------------------------- utilitas

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn other(msg: impl Into<String>) -> io::Error {
    io::Error::other(format!("ble: {}", msg.into()))
}

/// Petakan nama galat D-Bus (+ rincian) ke `io::Error` yang jelas. Murni.
fn classify(name: &str, detail: &str) -> io::Error {
    use io::ErrorKind::*;
    let (kind, text) = match name {
        "org.bluez.Error.NotReady" => (
            NotConnected,
            "Bluetooth is off or the adapter is not ready. Turn on Bluetooth.".to_string(),
        ),
        "org.bluez.Error.NotAuthorized"
        | "org.bluez.Error.NotPermitted"
        | "org.freedesktop.DBus.Error.AccessDenied" => (
            PermissionDenied,
            "Bluetooth access was denied (polkit/D-Bus). Check that this user can access BlueZ."
                .to_string(),
        ),
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner" => (
            Unsupported,
            "The BlueZ service (bluetoothd) is not running".to_string(),
        ),
        "org.bluez.Error.NotSupported" => (
            Unsupported,
            "The adapter does not support this operation".to_string(),
        ),
        "org.bluez.Error.Failed" | "org.bluez.Error.ConnectionAttemptFailed" => {
            (ConnectionRefused, format!("Connection failed: {detail}"))
        }
        "org.bluez.Error.InProgress" | "org.bluez.Error.AlreadyExists" => {
            (Other, format!("sedang berjalan: {detail}"))
        }
        _ => (Other, format!("{name} {detail}").trim().to_string()),
    };
    io::Error::new(kind, format!("ble: {text}"))
}

fn zb(e: zbus::Error) -> io::Error {
    match &e {
        zbus::Error::MethodError(n, d, _) => classify(n.as_str(), d.as_deref().unwrap_or("")),
        zbus::Error::FDO(f) => classify(f.name().as_str(), &f.to_string()),
        zbus::Error::InputOutput(_) | zbus::Error::Address(_) => io::Error::new(
            io::ErrorKind::Unsupported,
            format!("BLE: the D-Bus system bus is unavailable ({e})"),
        ),
        _ => other(e.to_string()),
    }
}

/// Id kandidat yang diterima `connect`.
#[derive(Debug, PartialEq, Eq)]
enum Id {
    Path(String),
    Address(String),
}

/// `/org/bluez/.../dev_XX` -> `Path`; `AA:BB:CC:DD:EE:FF` -> `Address` (huruf besar); lainnya galat.
fn parse_id(id: &str) -> io::Result<Id> {
    if let Some(rest) = id.strip_prefix("/org/bluez/") {
        if !rest.is_empty() && ObjectPath::try_from(id).is_ok() {
            return Ok(Id::Path(id.to_string()));
        }
    }
    let parts: Vec<&str> = id.split(':').collect();
    if parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Ok(Id::Address(id.to_ascii_uppercase()));
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("BLE: unknown candidate ID {id:?}"),
    ))
}

fn s(props: &Props, k: &str) -> Option<String> {
    props
        .get(k)
        .and_then(|v| <&str>::try_from(&**v).ok())
        .map(str::to_string)
}
fn b(props: &Props, k: &str) -> Option<bool> {
    props.get(k).and_then(|v| bool::try_from(&**v).ok())
}
fn strs(props: &Props, k: &str) -> Vec<String> {
    props
        .get(k)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .unwrap_or_default()
}
fn bytes(v: &OwnedValue) -> Option<Vec<u8>> {
    Vec::<u8>::try_from(v.try_clone().ok()?).ok()
}

/// Kandidat dari satu objek terkelola: `Device1` yang UUID-nya memuat `SERVICE_UUID`. Murni.
fn candidate(path: &str, ifaces: &HashMap<String, Props>) -> Option<BleCandidate> {
    let d = ifaces.get(DEVICE)?;
    if !strs(d, "UUIDs")
        .iter()
        .any(|u| u.eq_ignore_ascii_case(SERVICE_UUID))
    {
        return None;
    }
    let name = s(d, "Alias")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| s(d, "Name").filter(|s| !s.trim().is_empty()))
        .or_else(|| s(d, "Address"))
        .unwrap_or_else(|| path.to_string());
    let rssi = d.get("RSSI").and_then(|v| i16::try_from(&**v).ok());
    Some(BleCandidate {
        id: path.to_string(),
        name,
        rssi,
    })
}

/// Keep an unpowered match only to distinguish a radio that can be turned on
/// from a missing role. Resolve ties by object path, independent of map order.
fn pick_adapter<'m>(m: &'m Managed, need: &[&str]) -> Option<(&'m str, &'m Props)> {
    m.iter()
        .filter(|(_, i)| i.contains_key(ADAPTER) && need.iter().all(|n| i.contains_key(*n)))
        .map(|(p, i)| (p.as_str(), &i[ADAPTER]))
        .min_by_key(|(path, p)| (b(p, "Powered") != Some(true), *path))
}

fn proxy<'a>(conn: &Connection, path: &'a str, iface: &'a str) -> io::Result<Proxy<'a>> {
    Proxy::new(conn, BLUEZ, path, iface).map_err(zb)
}

fn managed(conn: &Connection) -> io::Result<Managed> {
    Proxy::new(conn, BLUEZ, "/", "org.freedesktop.DBus.ObjectManager")
        .and_then(|p| p.call("GetManagedObjects", &()))
        .map_err(zb)
}

/// Adaptor siap pakai (ada + Powered) beserta path-nya.
fn ready_adapter(conn: &Connection, need: &[&str]) -> io::Result<String> {
    let m = managed(conn)?;
    let (path, props) = pick_adapter(&m, need).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "BLE: BlueZ found no Bluetooth adapters that support BLE",
        )
    })?;
    if b(props, "Powered") != Some(true) {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "Bluetooth is off. Turn it on and try again.",
        ));
    }
    Ok(path.to_string())
}

fn system_bus() -> io::Result<Connection> {
    Connection::system().map_err(zb)
}

// ---------------------------------------------------------------- central

/// Sisi central: `StartDiscovery` + polling kandidat; `connect` = `Device1.Connect` + GATT.
pub(crate) struct Central {
    conn: Connection,
    scan: Mutex<Option<Arc<AtomicBool>>>,
}

impl Central {
    pub(crate) fn new() -> io::Result<Central> {
        Ok(Central {
            conn: system_bus()?,
            scan: Mutex::new(None),
        })
    }

    pub(crate) fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        if let Some(stop) = lock(&self.scan).take() {
            stop.store(true, Ordering::SeqCst);
        }
        if !on {
            return Ok(());
        }
        // BlueZ owns discovery per D-Bus client. A previous worker's
        // StopDiscovery must never cancel the next scan on a quick restart.
        self.start_scan(system_bus()?, found)
    }

    fn start_scan(&self, conn: Connection, found: Sender<BleCandidate>) -> io::Result<()> {
        let adapter = ready_adapter(&conn, &[])?;
        {
            let p = proxy(&conn, &adapter, ADAPTER)?;
            let mut filter: HashMap<&str, Value> = HashMap::new();
            filter.insert("UUIDs", Value::new(vec![SERVICE_UUID.to_string()]));
            filter.insert("Transport", Value::new("le"));
            p.call::<_, _, ()>("SetDiscoveryFilter", &(filter,))
                .map_err(zb)?;
            match p.call::<_, _, ()>("StartDiscovery", &()) {
                Ok(()) => {}
                // Sudah berjalan (mis. aplikasi lain): lanjut mengamati.
                Err(zbus::Error::MethodError(n, _, _))
                    if n.as_str() == "org.bluez.Error.InProgress" => {}
                Err(e) => return Err(zb(e)),
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        *lock(&self.scan) = Some(stop.clone());
        thread::Builder::new()
            .name("tetituts-bluez-scan".into())
            .spawn(move || {
                let mut seen = HashMap::new();
                'outer: while !stop.load(Ordering::SeqCst) {
                    let Ok(m) = managed(&conn) else {
                        break;
                    };
                    if !m.iter().any(|(path, ifaces)| {
                        path.as_str() == adapter
                            && ifaces.get(ADAPTER).and_then(|p| b(p, "Powered")) == Some(true)
                    }) {
                        break;
                    }
                    let mut current = HashMap::new();
                    for (path, ifaces) in &m {
                        if !path
                            .as_str()
                            .strip_prefix(&adapter)
                            .is_some_and(|rest| rest.starts_with('/'))
                        {
                            continue;
                        }
                        if let Some(c) = candidate(path.as_str(), ifaces) {
                            if seen.get(&c.id) != Some(&c) && found.send(c.clone()).is_err() {
                                break 'outer;
                            }
                            current.insert(c.id.clone(), c);
                        }
                    }
                    seen = current;
                    let t = Instant::now();
                    while t.elapsed() < POLL && !stop.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                if let Ok(p) = proxy(&conn, &adapter, ADAPTER) {
                    let _ = p.call::<_, _, ()>("StopDiscovery", &());
                }
            })?;
        Ok(())
    }

    pub(crate) fn connect(&self, id: &str) -> io::Result<Box<dyn MessagePipe>> {
        let id = parse_id(id)?;
        let conn = self.conn.clone();
        let (tx, rx) = channel();
        thread::spawn(move || {
            let _ = tx.send(do_connect(&conn, id));
        });
        match rx.recv_timeout(CONNECT_TIMEOUT) {
            Ok(r) => r,
            // Pipa yang terlambat jadi di-drop oleh pengirim hasil => penguras memutus tautan.
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "ble: connect melewati tenggat",
            )),
        }
    }
}

impl Drop for Central {
    fn drop(&mut self) {
        if let Some(stop) = lock(&self.scan).take() {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

fn do_connect(conn: &Connection, id: Id) -> io::Result<Box<dyn MessagePipe>> {
    let m = managed(conn)?;
    let dev = match id {
        Id::Path(p) => p,
        Id::Address(a) => m
            .iter()
            .find(|(_, i)| {
                i.get(DEVICE)
                    .and_then(|d| s(d, "Address"))
                    .is_some_and(|x| x.eq_ignore_ascii_case(&a))
            })
            .map(|(p, _)| p.to_string())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("BLE: BlueZ has not discovered device {a}"),
                )
            })?,
    };
    let dp = proxy(conn, &dev, DEVICE)?;
    dp.call::<_, _, ()>("Connect", &()).map_err(zb)?;
    let disconnect = |conn: &Connection, dev: &str| {
        if let Ok(p) = proxy(conn, dev, DEVICE) {
            let _ = p.call::<_, _, ()>("Disconnect", &());
        }
    };
    let result = (|| {
        // Tunggu resolusi layanan GATT.
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        while !dp.get_property::<bool>("ServicesResolved").map_err(zb)? {
            if Instant::now() > deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "BLE: GATT service discovery timed out",
                ));
            }
            thread::sleep(Duration::from_millis(100));
        }
        // Cari karakteristik TX/RX di bawah path perangkat.
        let m = managed(conn)?;
        let prefix = format!("{dev}/");
        let find = |uuid: &str| {
            m.iter()
                .filter(|(p, _)| p.as_str().starts_with(&prefix))
                .find_map(|(p, i)| {
                    let c = i.get(CHAR)?;
                    s(c, "UUID")?
                        .eq_ignore_ascii_case(uuid)
                        .then(|| (p.to_string(), c.clone()))
                })
        };
        let (tx_path, tx_props) = find(CHAR_TX_UUID).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "BLE: the Tetituts TX characteristic was not found",
            )
        })?;
        let (rx_path, rx_props) = find(CHAR_RX_UUID).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "BLE: the Tetituts RX characteristic was not found",
            )
        })?;
        let att = [&rx_props, &tx_props]
            .iter()
            .find_map(|p| p.get("MTU").and_then(|v| u16::try_from(&**v).ok()))
            .map(usize::from);
        let mtu = payload_mtu(att);
        let (end, drv) = pipe(mtu, PIPE_DEPTH);
        spawn_signals(conn, &dev, tx_path.clone(), drv.clone())?;
        proxy(conn, &tx_path, CHAR)?
            .call::<_, _, ()>("StartNotify", &())
            .map_err(zb)?;
        let (c2, d2) = (conn.clone(), dev.clone());
        spawn_drain(
            drv,
            {
                let conn = conn.clone();
                move |msg| {
                    let p = proxy(&conn, &rx_path, CHAR)?;
                    let mut o: HashMap<&str, Value> = HashMap::new();
                    o.insert("type", Value::new("command"));
                    p.call::<_, _, ()>("WriteValue", &(msg.as_slice(), o))
                        .map_err(zb)
                }
            },
            move || {
                if let Ok(p) = proxy(&c2, &d2, DEVICE) {
                    let _ = p.call::<_, _, ()>("Disconnect", &());
                }
            },
        );
        Ok(Box::new(end) as Box<dyn MessagePipe>)
    })();
    if result.is_err() {
        disconnect(conn, &dev);
    }
    result
}

/// mtu payload dari MTU ATT (`MTU - 3`); tanpa nilai atau terlalu kecil -> `FALLBACK_MTU`.
fn payload_mtu(att: Option<usize>) -> usize {
    match att {
        Some(m) if m > 3 => m - 3,
        _ => FALLBACK_MTU,
    }
}

/// Benang sinyal: `PropertiesChanged` di bawah path perangkat. `Value` TX -> pipa; `Connected`
/// false -> tutup. Berakhir (dan menutup pipa) saat perangkat putus.
fn spawn_signals(conn: &Connection, dev: &str, tx_path: String, drv: PipeDriver) -> io::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(MsgType::Signal)
        .sender(BLUEZ)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path_namespace(dev.to_string()))
        .map_err(zb)?
        .build();
    let it = MessageIterator::for_match_rule(rule, conn, None).map_err(zb)?;
    let dev = dev.to_string();
    thread::spawn(move || {
        for msg in it {
            let Ok(msg) = msg else { break };
            let Some(path) = msg.header().path().map(|p| p.to_string()) else {
                continue;
            };
            let Ok((iface, changed, _)) = msg.body().deserialize::<(String, Props, Vec<String>)>()
            else {
                continue;
            };
            if iface == CHAR && path == tx_path {
                if let Some(v) = changed.get("Value").and_then(bytes) {
                    if !drv.deliver(v) {
                        break;
                    }
                }
            } else if iface == DEVICE
                && path == dev
                && changed
                    .get("Connected")
                    .and_then(|v| bool::try_from(&**v).ok())
                    == Some(false)
            {
                break;
            }
            if drv.is_closed() {
                break;
            }
        }
        drv.close();
    });
    Ok(())
}

// ---------------------------------------------------------------- peripheral

#[derive(Default)]
struct PState {
    incoming: Option<Sender<Box<dyn MessagePipe>>>,
    pipe: Option<PipeDriver>,
    /// First writer on this subscription. Reject writes from other devices.
    device: Option<String>,
}

type Shared = Arc<Mutex<PState>>;

impl PState {
    fn retire(&mut self, owner: &PipeDriver) -> Option<String> {
        if !self.pipe.as_ref().is_some_and(|d| d.same_pipe(owner)) {
            return None;
        }
        self.pipe = None;
        self.device.take()
    }
}

fn stop_advertising(state: &Shared) {
    let pipe = {
        let mut st = lock(state);
        st.incoming = None;
        st.pipe.clone()
    };
    if let Some(d) = pipe {
        d.close();
    }
}

struct Service;

#[zbus::interface(name = "org.bluez.GattService1")]
impl Service {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        SERVICE_UUID.to_string()
    }
    #[zbus(property)]
    fn primary(&self) -> bool {
        true
    }
}

/// TX: notify ke central.
struct TxChar {
    st: Shared,
    conn: Connection,
}

#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl TxChar {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        CHAR_TX_UUID.to_string()
    }
    #[zbus(property)]
    fn service(&self) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(SVC_PATH).into()
    }
    #[zbus(property)]
    fn flags(&self) -> Vec<String> {
        vec!["notify".to_string()]
    }

    fn start_notify(&self) -> fdo::Result<()> {
        let (end, drv, incoming) = {
            let mut st = lock(&self.st);
            if st.pipe.as_ref().is_some_and(|d| !d.is_closed()) {
                return Err(fdo::Error::Failed("A central is already connected".into()));
            }
            let Some(incoming) = st.incoming.clone() else {
                return Err(fdo::Error::Failed("Advertising is not active".into()));
            };
            let (end, drv) = pipe(FALLBACK_MTU, PIPE_DEPTH);
            st.pipe = Some(drv.clone());
            st.device = None;
            (end, drv, incoming)
        };
        let (conn, st) = (self.conn.clone(), self.st.clone());
        let writer = drv.clone();
        let target = self.st.clone();
        spawn_drain(
            drv.clone(),
            move |msg| {
                if !lock(&target)
                    .pipe
                    .as_ref()
                    .is_some_and(|active| active.same_pipe(&writer))
                {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                let mut changed: HashMap<&str, Value> = HashMap::new();
                changed.insert("Value", Value::new(msg));
                conn.emit_signal(
                    None::<&str>,
                    TX_PATH,
                    "org.freedesktop.DBus.Properties",
                    "PropertiesChanged",
                    &(CHAR, changed, Vec::<String>::new()),
                )
                .map_err(zb)
            },
            {
                let conn = self.conn.clone();
                let owner = drv.clone();
                move || {
                    // A reconnect may already own the characteristic. Do not
                    // disconnect it or hold the state lock across a bus call.
                    let dev = lock(&st).retire(&owner);
                    if let Some(dev) = dev {
                        if let Ok(p) = proxy(&conn, &dev, DEVICE) {
                            let _ = p.call::<_, _, ()>("Disconnect", &());
                        }
                    }
                }
            },
        );
        if incoming.send(Box::new(end)).is_err() {
            drv.close();
        }
        Ok(())
    }

    fn stop_notify(&self) {
        let pipe = {
            let mut st = lock(&self.st);
            st.device = None;
            st.pipe.take()
        };
        if let Some(d) = pipe {
            d.close();
        }
    }
}

/// RX: central menulis (write-without-response).
struct RxChar {
    st: Shared,
}

#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl RxChar {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> String {
        CHAR_RX_UUID.to_string()
    }
    #[zbus(property)]
    fn service(&self) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(SVC_PATH).into()
    }
    #[zbus(property)]
    fn flags(&self) -> Vec<String> {
        vec!["write-without-response".to_string()]
    }

    fn write_value(&self, value: Vec<u8>, options: HashMap<String, OwnedValue>) -> fdo::Result<()> {
        let drv = {
            let mut st = lock(&self.st);
            let pipe = st
                .pipe
                .clone()
                .filter(|d| !d.is_closed())
                .ok_or_else(|| fdo::Error::Failed("TX subscription required".into()))?;
            {
                let value = options
                    .get("device")
                    .ok_or_else(|| fdo::Error::AccessDenied("Central identity required".into()))?;
                let path = <&ObjectPath<'_>>::try_from(&**value)
                    .map_err(|_| fdo::Error::InvalidArgs("Invalid central path".into()))?;
                if st.device.as_deref().is_some_and(|id| id != path.as_str()) {
                    return Err(fdo::Error::AccessDenied(
                        "Another central owns this subscription".into(),
                    ));
                }
                st.device.get_or_insert_with(|| path.to_string());
            }
            pipe
        };
        if let Some(att) = options.get("mtu").and_then(|v| u16::try_from(&**v).ok()) {
            drv.set_mtu(payload_mtu(Some(usize::from(att))));
        }
        if !drv.deliver(value) {
            // Aliran rusak bila pesan dibuang: tutup tautan.
            drv.close();
            return Err(fdo::Error::Failed(
                "The inbound queue is full or the pipe is closed".into(),
            ));
        }
        Ok(())
    }
}

/// Iklan BlueZ (`LEAdvertisement1`).
struct Advert(Shared);

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl Advert {
    #[zbus(property, name = "Type")]
    fn kind(&self) -> String {
        "peripheral".to_string()
    }
    #[zbus(property, name = "ServiceUUIDs")]
    fn service_uuids(&self) -> Vec<String> {
        vec![SERVICE_UUID.to_string()]
    }
    #[zbus(property)]
    fn local_name(&self) -> String {
        LOCAL_NAME.to_string()
    }
    fn release(&self) {
        stop_advertising(&self.0);
    }
}

/// Aplikasi GATT yang sedang terdaftar.
struct Active {
    adapter: String,
    st: Shared,
}

/// Sisi peripheral: mengekspor aplikasi GATT + iklan ke BlueZ.
pub(crate) struct Peripheral {
    conn: Connection,
    active: Mutex<Option<Active>>,
}

impl Peripheral {
    pub(crate) fn new() -> io::Result<Peripheral> {
        Ok(Peripheral {
            conn: system_bus()?,
            active: Mutex::new(None),
        })
    }

    pub(crate) fn advertise(
        &self,
        on: bool,
        incoming: Sender<Box<dyn MessagePipe>>,
    ) -> io::Result<()> {
        let mut active = lock(&self.active);
        if let Some(a) = active.take() {
            self.teardown(&a);
        }
        if !on {
            return Ok(());
        }
        let adapter = ready_adapter(&self.conn, &[GATT_MGR, ADV_MGR])?;
        let st: Shared = Arc::new(Mutex::new(PState {
            incoming: Some(incoming),
            ..Default::default()
        }));
        let a = Active { adapter, st };
        match self.register(&a) {
            Ok(()) => {
                *active = Some(a);
                Ok(())
            }
            Err(e) => {
                self.teardown(&a);
                Err(e)
            }
        }
    }

    fn register(&self, a: &Active) -> io::Result<()> {
        let os = self.conn.object_server();
        os.at(APP, fdo::ObjectManager).map_err(zb)?;
        os.at(SVC_PATH, Service).map_err(zb)?;
        os.at(
            TX_PATH,
            TxChar {
                st: a.st.clone(),
                conn: self.conn.clone(),
            },
        )
        .map_err(zb)?;
        os.at(RX_PATH, RxChar { st: a.st.clone() }).map_err(zb)?;
        os.at(ADV_PATH, Advert(a.st.clone())).map_err(zb)?;
        let opts: HashMap<&str, Value> = HashMap::new();
        let app = ObjectPath::from_static_str_unchecked(APP);
        proxy(&self.conn, &a.adapter, GATT_MGR)?
            .call::<_, _, ()>("RegisterApplication", &(app, &opts))
            .map_err(zb)?;
        let adv = ObjectPath::from_static_str_unchecked(ADV_PATH);
        proxy(&self.conn, &a.adapter, ADV_MGR)?
            .call::<_, _, ()>("RegisterAdvertisement", &(adv, &opts))
            .map_err(zb)?;
        Ok(())
    }

    /// Lepas semuanya; galat diabaikan (dipakai juga untuk rollback).
    fn teardown(&self, a: &Active) {
        stop_advertising(&a.st);
        if let Ok(p) = proxy(&self.conn, &a.adapter, ADV_MGR) {
            let _ = p.call::<_, _, ()>(
                "UnregisterAdvertisement",
                &(ObjectPath::from_static_str_unchecked(ADV_PATH),),
            );
        }
        if let Ok(p) = proxy(&self.conn, &a.adapter, GATT_MGR) {
            let _ = p.call::<_, _, ()>(
                "UnregisterApplication",
                &(ObjectPath::from_static_str_unchecked(APP),),
            );
        }
        let os = self.conn.object_server();
        let _ = os.remove::<Advert, _>(ADV_PATH);
        let _ = os.remove::<RxChar, _>(RX_PATH);
        let _ = os.remove::<TxChar, _>(TX_PATH);
        let _ = os.remove::<Service, _>(SVC_PATH);
        let _ = os.remove::<fdo::ObjectManager, _>(APP);
    }
}

impl Drop for Peripheral {
    fn drop(&mut self) {
        if let Some(a) = lock(&self.active).take() {
            self.teardown(&a);
        }
    }
}

#[cfg(test)]
mod bluez_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn ov<'a, T: Into<Value<'a>>>(v: T) -> OwnedValue {
        OwnedValue::try_from(v.into()).unwrap()
    }

    #[test]
    fn parse_id_accepts_path_and_address_only() {
        assert_eq!(
            parse_id("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF").unwrap(),
            Id::Path("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF".into())
        );
        assert_eq!(
            parse_id("aa:bb:cc:dd:ee:0f").unwrap(),
            Id::Address("AA:BB:CC:DD:EE:0F".into())
        );
        for bad in [
            "",
            "x",
            "/etc/passwd",
            "/org/bluez/",
            "AA:BB:CC:DD:EE",
            "GG:BB:CC:DD:EE:FF",
            "/org/bluez/a b",
        ] {
            assert_eq!(
                parse_id(bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{bad}"
            );
        }
    }

    #[test]
    fn classify_maps_status_to_clear_errors() {
        use io::ErrorKind::*;
        assert_eq!(
            classify("org.bluez.Error.NotReady", "").kind(),
            NotConnected
        );
        assert!(classify("org.bluez.Error.NotReady", "")
            .to_string()
            .contains("Bluetooth is off"));
        assert_eq!(
            classify("org.freedesktop.DBus.Error.AccessDenied", "").kind(),
            PermissionDenied
        );
        assert_eq!(
            classify("org.freedesktop.DBus.Error.ServiceUnknown", "").kind(),
            Unsupported
        );
        assert_eq!(
            classify("org.bluez.Error.Failed", "x").kind(),
            ConnectionRefused
        );
        assert_eq!(classify("org.x.Unknown", "d").kind(), Other);
    }

    #[test]
    fn payload_mtu_subtracts_att_header() {
        assert_eq!(payload_mtu(Some(247)), 244);
        assert_eq!(payload_mtu(Some(23)), 20);
        assert_eq!(payload_mtu(Some(3)), FALLBACK_MTU);
        assert_eq!(payload_mtu(None), FALLBACK_MTU);
    }

    fn device(uuids: &[&str], alias: Option<&str>, rssi: Option<i16>) -> HashMap<String, Props> {
        let mut d = Props::new();
        d.insert(
            "UUIDs".into(),
            ov(uuids.iter().map(|u| u.to_string()).collect::<Vec<_>>()),
        );
        d.insert("Address".into(), ov("AA:BB:CC:DD:EE:FF"));
        if let Some(a) = alias {
            d.insert("Alias".into(), ov(a));
        }
        if let Some(r) = rssi {
            d.insert("RSSI".into(), ov(r));
        }
        HashMap::from([(DEVICE.to_string(), d)])
    }

    #[test]
    fn candidate_requires_service_uuid_and_names_it() {
        let p = "/org/bluez/hci0/dev_AA";
        let c = candidate(
            p,
            &device(&[&SERVICE_UUID.to_uppercase()], Some("Laptop"), Some(-60)),
        )
        .unwrap();
        assert_eq!(
            c,
            BleCandidate {
                id: p.into(),
                name: "Laptop".into(),
                rssi: Some(-60)
            }
        );
        let c = candidate(p, &device(&[SERVICE_UUID], None, None)).unwrap();
        assert_eq!((c.name.as_str(), c.rssi), ("AA:BB:CC:DD:EE:FF", None));
        assert!(candidate(
            p,
            &device(&["0000180f-0000-1000-8000-00805f9b34fb"], Some("x"), None)
        )
        .is_none());
        assert!(candidate(p, &HashMap::new()).is_none());
    }

    #[test]
    fn pick_adapter_needs_interfaces_and_is_deterministic() {
        let mk = |ifs: &[&str]| -> HashMap<String, Props> {
            let mut m: HashMap<String, Props> =
                ifs.iter().map(|i| (i.to_string(), Props::new())).collect();
            m.insert(
                ADAPTER.into(),
                Props::from([("Powered".to_string(), ov(true))]),
            );
            m
        };
        let mut m = Managed::new();
        m.insert(
            OwnedObjectPath::try_from("/org/bluez/hci1").unwrap(),
            mk(&[GATT_MGR, ADV_MGR]),
        );
        m.insert(
            OwnedObjectPath::try_from("/org/bluez/hci0").unwrap(),
            mk(&[GATT_MGR]),
        );
        assert_eq!(pick_adapter(&m, &[]).unwrap().0, "/org/bluez/hci0");
        assert_eq!(
            pick_adapter(&m, &[GATT_MGR, ADV_MGR]).unwrap().0,
            "/org/bluez/hci1"
        );
        assert!(pick_adapter(&m, &["org.bluez.Nope"]).is_none());
        assert_eq!(b(pick_adapter(&m, &[]).unwrap().1, "Powered"), Some(true));
        let first = OwnedObjectPath::try_from("/org/bluez/hci0").unwrap();
        m.get_mut(&first)
            .unwrap()
            .get_mut(ADAPTER)
            .unwrap()
            .insert("Powered".into(), ov(false));
        assert_eq!(pick_adapter(&m, &[]).unwrap().0, "/org/bluez/hci1");
        m.remove(&OwnedObjectPath::try_from("/org/bluez/hci1").unwrap());
        assert_eq!(b(pick_adapter(&m, &[]).unwrap().1, "Powered"), Some(false));
    }

    #[test]
    fn peripheral_binds_the_first_writer_and_a_late_drain_cannot_retire_a_new_pipe() {
        let (mut end, first) = pipe(FALLBACK_MTU, 2);
        let st = Shared::default();
        lock(&st).pipe = Some(first.clone());
        let rx = RxChar { st: st.clone() };
        let a = "/org/bluez/hci0/dev_01_02_03_04_05_06";
        let b = "/org/bluez/hci0/dev_11_12_13_14_15_16";
        let options = |device| {
            Props::from([
                (
                    "device".into(),
                    ov(ObjectPath::from_static_str_unchecked(device)),
                ),
                ("mtu".into(), ov(188u16)),
            ])
        };
        assert!(rx.write_value(vec![8], HashMap::new()).is_err());
        rx.write_value(vec![7], options(a)).unwrap();
        assert_eq!(end.mtu(), 185);
        assert!(rx.write_value(vec![8], options(b)).is_err());
        assert_eq!(end.try_recv().unwrap(), Some(vec![7]));
        assert_eq!(end.try_recv().unwrap(), None);
        assert_eq!(lock(&st).retire(&first).as_deref(), Some(a));
        let (mut new, next) = pipe(FALLBACK_MTU, 2);
        lock(&st).pipe = Some(next.clone());
        rx.write_value(vec![9], options(b)).unwrap();
        assert!(lock(&st).retire(&first).is_none());
        assert_eq!(new.try_recv().unwrap(), Some(vec![9]));
        assert_eq!(lock(&st).device.as_deref(), Some(b));
        Advert(st).release();
        assert!(next.is_closed());
        assert!(rx.write_value(vec![1], options(b)).is_err());
    }
}
