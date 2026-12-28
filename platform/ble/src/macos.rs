//! Backend BLE macOS: CoreBluetooth lewat objc2.
//!
//! Antarmuka ke `lib.rs`: `Central` (browse/connect) dan `Peripheral`
//! (advertise). Pesan = satu nilai karakteristik <= mtu; arus byte/fragmen di atasnya.
//!
//! Model benang: setiap manager memakai dispatch queue serial sendiri. Semua panggilan CoreBluetooth
//! dan semua callback delegate berjalan di queue itu; benang pemanggil hanya mengantre kerja
//! (`exec_async`) lalu menunggu hasil lewat channel/Condvar bertenggat. Keadaan bersama dijaga
//! `Mutex`; waker pipa tidak pernah dipanggil sambil memegang `Mutex` keadaan.
//!
//! Izin dan status adaptor: konstruktor hanya membuat manager (macOS menampilkan dialog izin
//! Bluetooth saat itu). Operasi (`browse(true)`, `advertise(true)`, `connect`) menunggu status awal
//! (<= `STATE_TIMEOUT`): `Unauthorized` -> `PermissionDenied`, `PoweredOff` -> `NotConnected`,
//! `Unsupported` -> `Unsupported`, tak kunjung jelas -> `TimedOut`.
//!
//! Biner yang memakai backend ini WAJIB punya Info.plist dengan `NSBluetoothAlwaysUsageDescription`
//! (lihat `examples/ble_smoke.rs`); tanpa itu TCC mematikan proses. Tes unit TIDAK membuat manager.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchRetained, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::Message;
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_core_bluetooth::{
    CBATTError, CBATTRequest, CBAdvertisementDataLocalNameKey, CBAdvertisementDataServiceUUIDsKey,
    CBAttributePermissions, CBCentral, CBCentralManager, CBCentralManagerDelegate,
    CBCharacteristic, CBCharacteristicProperties, CBCharacteristicWriteType,
    CBMutableCharacteristic, CBMutableService, CBPeripheral, CBPeripheralDelegate,
    CBPeripheralManager, CBPeripheralManagerDelegate, CBService, CBUUID,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString, NSUUID,
};
use tetituts::ports::{BleCandidate, MessagePipe};

use crate::pipe::{radio_pipe, PipeDriver};
use crate::{CHAR_RX_UUID, CHAR_TX_UUID, SERVICE_UUID};

/// Batas menunggu status adaptor awal (termasuk dialog izin yang sedang dijawab pengguna).
const STATE_TIMEOUT: Duration = Duration::from_secs(20);
/// Batas `connect` (hubung + discover + subscribe).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Kanal pairing boleh menguras pesan selama 3 s. Sisakan waktu untuk
/// didDisconnect tanpa memperpanjang tenggat connect atau memutus sesi hidup.
const HANDOFF_TIMEOUT: Duration = Duration::from_secs(4);
const UNSUBSCRIBE_TIMEOUT: Duration = Duration::from_millis(750);
/// Batas menunggu `addService` / `startAdvertising`.
const ADV_TIMEOUT: Duration = Duration::from_secs(5);
/// mtu cadangan bila OS melaporkan 0.
const FALLBACK_MTU: usize = 20;
/// Nama lokal di iklan.
const LOCAL_NAME: &str = "Tetituts";

// ---------------------------------------------------------------- utilitas

/// Bungkus objek CoreBluetooth agar boleh berpindah benang; hanya disentuh di queue manager.
struct Sendable<T>(T);
// SAFETY: objek CoreBluetooth aman dipegang lintas benang; pemakaian aktif dilakukan di queue.
unsafe impl<T> Send for Sendable<T> {}
unsafe impl<T> Sync for Sendable<T> {}
impl<T> Sendable<T> {
    /// Akses lewat metode agar closure `move` menangkap pembungkus utuh (bukan field-nya).
    fn get(&self) -> &T {
        &self.0
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn other(msg: impl Into<String>) -> io::Error {
    io::Error::other(format!("ble: {}", msg.into()))
}

fn reset(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, format!("ble: {msg}"))
}

fn uuid(s: &str) -> Retained<CBUUID> {
    unsafe { CBUUID::UUIDWithString(&NSString::from_str(s)) }
}

fn uuid_is(u: &Retained<CBUUID>, want: &str) -> bool {
    unsafe { u.UUIDString() }
        .to_string()
        .eq_ignore_ascii_case(want)
}

fn err_text(e: Option<&NSError>) -> String {
    match e {
        Some(e) => e.localizedDescription().to_string(),
        None => "Unknown error".into(),
    }
}

fn data_vec(d: &NSData) -> Vec<u8> {
    d.to_vec()
}

fn queue(label: &str) -> DispatchRetained<DispatchQueue> {
    DispatchQueue::new(label, None)
}

// ---------------------------------------------------------------- status adaptor

/// Nilai mentah `CBManagerState`.
const ST_UNKNOWN: isize = 0;
const ST_RESETTING: isize = 1;
const ST_UNSUPPORTED: isize = 2;
const ST_UNAUTHORIZED: isize = 3;
const ST_POWERED_OFF: isize = 4;
const ST_POWERED_ON: isize = 5;

fn state_name(s: Option<isize>) -> &'static str {
    match s {
        None => "not yet reported",
        Some(ST_UNKNOWN) => "unknown",
        Some(ST_RESETTING) => "resetting",
        Some(ST_UNSUPPORTED) => "unsupported",
        Some(ST_UNAUTHORIZED) => "unauthorized",
        Some(ST_POWERED_OFF) => "poweredOff",
        Some(ST_POWERED_ON) => "poweredOn",
        Some(_) => "unknown",
    }
}

/// `Some(galat)` bila status sudah final dan bukan PoweredOn; `None` bila siap atau belum jelas.
fn state_error(s: Option<isize>) -> Option<io::Error> {
    match s {
        Some(ST_UNAUTHORIZED) => Some(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Bluetooth access was denied. Allow it in System Settings > Privacy & Security > \
             Bluetooth and try again.",
        )),
        Some(ST_POWERED_OFF) => Some(io::Error::new(
            io::ErrorKind::NotConnected, // radio mati != izin (kecocokan-port.md §3.4, KT-12)
            "Bluetooth is off. Turn it on and try again.",
        )),
        Some(ST_UNSUPPORTED) => Some(io::Error::new(
            io::ErrorKind::Unsupported,
            "This device does not support Bluetooth LE",
        )),
        _ => None,
    }
}

/// Status terakhir yang dilaporkan delegate + penunggu bertenggat.
struct Gate {
    st: Mutex<Option<isize>>,
    cv: Condvar,
}

impl Gate {
    fn new() -> Gate {
        Gate {
            st: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    fn set(&self, s: isize) {
        *lock(&self.st) = Some(s);
        self.cv.notify_all();
    }

    fn current(&self) -> Option<isize> {
        *lock(&self.st)
    }

    fn wait_ready(&self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        let mut g = lock(&self.st);
        loop {
            if *g == Some(ST_POWERED_ON) {
                return Ok(());
            }
            if let Some(e) = state_error(*g) {
                return Err(e);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "BLE: the adapter did not become ready (last state: {})",
                        state_name(*g)
                    ),
                ));
            }
            g = self
                .cv
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

// ================================================================ CENTRAL

struct Conn {
    peripheral: Retained<CBPeripheral>,
    tx: Option<Retained<CBCharacteristic>>,
    rx: Option<Retained<CBCharacteristic>>,
    /// `Some` sampai handshake selesai; menerima pipa atau galat.
    ready: Option<Sender<io::Result<Box<dyn MessagePipe>>>>,
    driver: Option<PipeDriver>,
    unsubscribing: bool,
}

#[derive(Default)]
struct CState {
    scan: Option<Sender<BleCandidate>>,
    /// Cache hasil scan agar `connect` memegang peripheral yang sama.
    seen: HashMap<String, Retained<CBPeripheral>>,
    conns: HashMap<String, Conn>,
    /// cancelPeripheralConnection asinkron. Jangan pakai ulang ID selagi
    /// didDisconnect untuk koneksi lama masih bisa menutup koneksi baru.
    retiring: HashMap<String, Instant>,
    manager: Option<Retained<CBCentralManager>>,
}
// SAFETY: lihat `Sendable`; objek hanya dipakai di queue manager.
unsafe impl Send for CState {}

struct CShared {
    gate: Gate,
    queue: DispatchRetained<DispatchQueue>,
    st: Mutex<CState>,
    released: Condvar,
}

fn pkey(p: &CBPeripheral) -> String {
    unsafe { p.identifier().UUIDString() }
        .to_string()
        .to_ascii_uppercase()
}

impl CShared {
    /// Hanya thread pemanggil connect yang menunggu. Queue CoreBluetooth
    /// harus tetap bebas memompa pipa lama dan menerima didDisconnect.
    fn wait_previous(&self, id: &str, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        let mut st = lock(&self.st);
        loop {
            let now = Instant::now();
            // Keep a missing callback from permanently reserving the ID.
            st.retiring.retain(|_, until| *until > now);
            let until = match st.retiring.get(id) {
                Some(until) => deadline.min(*until),
                None if st.conns.contains_key(id) => deadline,
                None => return Ok(()),
            };
            if now >= until {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "BLE: this device is already connected",
                ));
            }
            st = self
                .released
                .wait_timeout(st, until - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Akhiri sambungan `id` dengan galat: bangunkan `connect` yang menunggu, tutup pipa, putus radio.
    fn fail(&self, id: &str, err: io::Error) {
        self.finish(id, err, true);
    }

    fn finish(&self, id: &str, err: io::Error, cancel: bool) {
        let (c, mgr) = {
            let mut st = lock(&self.st);
            if !cancel {
                st.retiring.remove(id);
                self.released.notify_all();
            }
            let Some(c) = st.conns.remove(id) else { return };
            let mgr = if cancel {
                st.retiring
                    .insert(id.to_owned(), Instant::now() + HANDOFF_TIMEOUT);
                st.manager.clone()
            } else {
                None
            };
            (c, mgr)
        };
        if let Some(r) = c.ready {
            let _ = r.send(Err(err));
        }
        if let Some(d) = c.driver {
            d.close();
        }
        if let Some(m) = mgr {
            unsafe { m.cancelPeripheralConnection(&c.peripheral) };
        }
    }

    fn fail_all(&self, why: &str) {
        let ids: Vec<String> = {
            let mut st = lock(&self.st);
            // CoreBluetooth stops discovery silently on a state change.
            // Close the engine subscription even when no peers were seen.
            st.scan = None;
            st.seen.clear();
            st.retiring.clear();
            self.released.notify_all();
            st.conns.keys().cloned().collect()
        };
        for id in ids {
            self.finish(&id, reset(why), false);
        }
    }

    // A local disconnect can complete while the peripheral still has our
    // subscription. A fast reconnect would then reuse it without a new
    // didSubscribe on the receiver. End notifications before cancelling.
    fn unsubscribe(self: &Arc<Self>, id: &str, p: &CBPeripheral, driver: PipeDriver) {
        let tx = {
            let mut st = lock(&self.st);
            let Some(c) = st.conns.get_mut(id) else {
                return;
            };
            if c.unsubscribing {
                return;
            }
            c.unsubscribing = true;
            c.tx.clone()
        };
        let Some(tx) = tx.filter(|tx| unsafe { tx.isNotifying() }) else {
            return self.fail(id, reset("The connection was closed"));
        };
        unsafe { p.setNotifyValue_forCharacteristic(false, &tx) };
        // A missing callback cannot leave a closed pipe connected forever.
        // The timer belongs to this pipe, even if its device ID is reused.
        let sh = self.clone();
        let key = id.to_owned();
        let when = DispatchTime::try_from(UNSUBSCRIBE_TIMEOUT).unwrap_or(DispatchTime::NOW);
        if self
            .queue
            .after(when, move || {
                let pending = lock(&sh.st).conns.get(&key).is_some_and(|c| {
                    c.unsubscribing && c.driver.as_ref().is_some_and(|d| d.same_pipe(&driver))
                });
                if pending {
                    sh.fail(&key, reset("Unsubscribe timed out"));
                }
            })
            .is_err()
        {
            self.fail(id, reset("The connection was closed"));
        }
    }

    /// Tulis pesan keluar selama radio menerima (`canSendWriteWithoutResponse`).
    fn pump(self: &Arc<Self>, id: &str) {
        let (p, rx, drv) = {
            let st = lock(&self.st);
            let Some(c) = st.conns.get(id) else { return };
            let Some(d) = c.driver.clone() else { return };
            (c.peripheral.clone(), c.rx.clone(), d)
        };
        if drv.is_closed() {
            self.unsubscribe(id, &p, drv);
            return;
        }
        let Some(rx) = rx else { return };
        while unsafe { p.canSendWriteWithoutResponse() } {
            let Some(m) = drv.take_outgoing() else { break };
            unsafe {
                p.writeValue_forCharacteristic_type(
                    &NSData::with_bytes(&m),
                    &rx,
                    CBCharacteristicWriteType::WithoutResponse,
                )
            };
        }
    }

    fn on_discover(
        &self,
        p: &CBPeripheral,
        adv: &NSDictionary<NSString, AnyObject>,
        rssi: &NSNumber,
    ) {
        let id = pkey(p);
        let name = unsafe { adv.objectForKey(CBAdvertisementDataLocalNameKey) }
            .and_then(|o| o.downcast::<NSString>().ok())
            .map(|s| s.to_string())
            .or_else(|| unsafe { p.name() }.map(|s| s.to_string()))
            .unwrap_or_default();
        let r = rssi.shortValue();
        // 127 = "tidak tersedia" (spesifikasi CoreBluetooth).
        let rssi = if r == 127 { None } else { Some(r) };
        let mut st = lock(&self.st);
        if st.scan.is_none() {
            return;
        }
        if st.seen.len() >= 256 && !st.seen.contains_key(&id) {
            return;
        }
        st.seen.entry(id.clone()).or_insert_with(|| p.retain());
        if let Some(tx) = &st.scan {
            if tx.send(BleCandidate { id, name, rssi }).is_err() {
                st.scan = None;
                if let Some(m) = &st.manager {
                    unsafe { m.stopScan() };
                }
            }
        }
    }

    fn on_services(&self, p: &CBPeripheral, err: Option<&NSError>) {
        let id = pkey(p);
        if err.is_some() {
            return self.fail(&id, other(format!("discoverServices: {}", err_text(err))));
        }
        let svc: Option<Retained<CBService>> = unsafe { p.services() }.and_then(|a| {
            a.iter()
                .find(|s| uuid_is(&unsafe { s.UUID() }, SERVICE_UUID))
        });
        match svc {
            Some(s) => {
                let want = [uuid(CHAR_TX_UUID), uuid(CHAR_RX_UUID)];
                let arr = NSArray::from_retained_slice(&want);
                unsafe { p.discoverCharacteristics_forService(Some(&arr), &s) };
            }
            None => self.fail(
                &id,
                other("The Tetituts service was not found on the device"),
            ),
        }
    }

    fn on_chars(&self, p: &CBPeripheral, service: &CBService, err: Option<&NSError>) {
        let id = pkey(p);
        if err.is_some() {
            return self.fail(
                &id,
                other(format!("discoverCharacteristics: {}", err_text(err))),
            );
        }
        let chars = unsafe { service.characteristics() };
        let find = |want: &str| {
            chars
                .as_ref()
                .and_then(|a| a.iter().find(|c| uuid_is(&unsafe { c.UUID() }, want)))
        };
        let (tx, rx) = (find(CHAR_TX_UUID), find(CHAR_RX_UUID));
        let (Some(tx), Some(rx)) = (tx, rx) else {
            return self.fail(&id, other("One or both TX/RX characteristics are missing"));
        };
        {
            let mut st = lock(&self.st);
            let Some(c) = st.conns.get_mut(&id) else {
                return;
            };
            c.tx = Some(tx.clone());
            c.rx = Some(rx);
        }
        unsafe { p.setNotifyValue_forCharacteristic(true, &tx) };
    }

    fn on_notify_state(
        self: &Arc<Self>,
        p: &CBPeripheral,
        ch: &CBCharacteristic,
        err: Option<&NSError>,
    ) {
        let id = pkey(p);
        if !uuid_is(&unsafe { ch.UUID() }, CHAR_TX_UUID) {
            return;
        }
        let stopping = lock(&self.st)
            .conns
            .get(&id)
            .is_some_and(|c| c.unsubscribing);
        if stopping {
            if err.is_some() || !unsafe { ch.isNotifying() } {
                self.fail(&id, reset("The connection was closed"));
            }
            return;
        }
        if err.is_some() {
            return self.fail(&id, other(format!("subscribe TX: {}", err_text(err))));
        }
        if !unsafe { ch.isNotifying() } {
            return;
        }
        let mtu = match unsafe {
            p.maximumWriteValueLengthForType(CBCharacteristicWriteType::WithoutResponse)
        } {
            0 => FALLBACK_MTU,
            n => n,
        };
        let (end, drv) = radio_pipe(mtu);
        let ready = {
            let mut st = lock(&self.st);
            let Some(c) = st.conns.get_mut(&id) else {
                return;
            };
            // A second notification callback must not replace the live pipe.
            let Some(ready) = c.ready.take() else { return };
            c.driver = Some(drv.clone());
            ready
        };
        let me = self.clone();
        let key = id.clone();
        drv.set_outgoing_notify(Arc::new(move || {
            let me = me.clone();
            let key = key.clone();
            let q = me.queue.clone();
            q.exec_async(move || me.pump(&key));
        }));
        if ready.send(Ok(Box::new(end))).is_err() {
            self.fail(&id, reset("The connection attempt was abandoned"));
        }
    }

    fn on_value(&self, p: &CBPeripheral, ch: &CBCharacteristic, err: Option<&NSError>) {
        if err.is_some() || !uuid_is(&unsafe { ch.UUID() }, CHAR_TX_UUID) {
            return;
        }
        let Some(v) = (unsafe { ch.value() }) else {
            return;
        };
        let id = pkey(p);
        let drv = lock(&self.st).conns.get(&id).and_then(|c| c.driver.clone());
        if let Some(d) = drv {
            if !d.deliver(data_vec(&v)) && !d.is_closed() {
                // Antrean masuk penuh: membuang pesan merusak aliran; putuskan.
                self.fail(&id, reset("The inbound queue is full"));
            }
        }
    }
}

define_class!(
    // SAFETY: superclass NSObject tanpa syarat subclassing; tidak ada `Drop`.
    #[unsafe(super = NSObject)]
    #[name = "TetitutsBleCentralDelegate"]
    #[ivars = Arc<CShared>]
    struct CDelegate;

    unsafe impl NSObjectProtocol for CDelegate {}

    unsafe impl CBCentralManagerDelegate for CDelegate {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn did_update_state(&self, central: &CBCentralManager) {
            let s = unsafe { central.state() }.0;
            let sh = self.ivars();
            sh.gate.set(s);
            if s != ST_POWERED_ON {
                // Di bawah PoweredOn semua sambungan sudah putus dan scan berhenti.
                sh.fail_all("The Bluetooth adapter is inactive");
            }
        }

        #[unsafe(method(centralManager:didDiscoverPeripheral:advertisementData:RSSI:))]
        fn did_discover(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            advertisement_data: &NSDictionary<NSString, AnyObject>,
            rssi: &NSNumber,
        ) {
            self.ivars().on_discover(peripheral, advertisement_data, rssi);
        }

        #[unsafe(method(centralManager:didConnectPeripheral:))]
        fn did_connect(&self, _central: &CBCentralManager, peripheral: &CBPeripheral) {
            let svc = [uuid(SERVICE_UUID)];
            let arr = NSArray::from_retained_slice(&svc);
            unsafe { peripheral.discoverServices(Some(&arr)) };
        }

        #[unsafe(method(centralManager:didFailToConnectPeripheral:error:))]
        fn did_fail_connect(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            self.ivars()
                .finish(&pkey(peripheral), other(format!("Connection failed: {}", err_text(error))), false);
        }

        #[unsafe(method(centralManager:didDisconnectPeripheral:error:))]
        fn did_disconnect(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            _error: Option<&NSError>,
        ) {
            self.ivars().finish(&pkey(peripheral), reset("The device disconnected"), false);
        }
    }

    unsafe impl CBPeripheralDelegate for CDelegate {
        #[unsafe(method(peripheral:didDiscoverServices:))]
        fn did_discover_services(&self, peripheral: &CBPeripheral, error: Option<&NSError>) {
            self.ivars().on_services(peripheral, error);
        }

        #[unsafe(method(peripheral:didDiscoverCharacteristicsForService:error:))]
        fn did_discover_chars(
            &self,
            peripheral: &CBPeripheral,
            service: &CBService,
            error: Option<&NSError>,
        ) {
            self.ivars().on_chars(peripheral, service, error);
        }

        #[unsafe(method(peripheral:didUpdateNotificationStateForCharacteristic:error:))]
        fn did_update_notify(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            self.ivars().on_notify_state(peripheral, characteristic, error);
        }

        #[unsafe(method(peripheral:didUpdateValueForCharacteristic:error:))]
        fn did_update_value(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            self.ivars().on_value(peripheral, characteristic, error);
        }

        #[unsafe(method(peripheralIsReadyToSendWriteWithoutResponse:))]
        fn ready_to_write(&self, peripheral: &CBPeripheral) {
            self.ivars().pump(&pkey(peripheral));
        }
    }
);

impl CDelegate {
    fn new(shared: Arc<CShared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        // SAFETY: `init` milik NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) struct Central {
    shared: Arc<CShared>,
    delegate: Retained<CDelegate>,
    manager: Retained<CBCentralManager>,
}
// SAFETY: lihat `Sendable`; pemakaian CoreBluetooth lewat queue.
unsafe impl Send for Central {}

// CoreBluetooth can disconnect during service discovery. Only a reset
// before the first pipe is returned is safe to retry here. Once a peer
// sees application data, pairing and reconnect policy belong to the engine.
fn open_pipe<T>(
    gate: &Gate,
    deadline: Instant,
    mut attempt: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    match attempt() {
        Err(e)
            if e.kind() == io::ErrorKind::ConnectionReset
                && gate.current() == Some(ST_POWERED_ON)
                && Instant::now() < deadline =>
        {
            attempt()
        }
        result => result,
    }
}

impl Central {
    /// Membuat `CBCentralManager` (memicu dialog izin Bluetooth bila belum ditentukan).
    pub(crate) fn new() -> io::Result<Central> {
        let shared = Arc::new(CShared {
            gate: Gate::new(),
            queue: queue("tetituts.ble.central"),
            st: Mutex::new(CState::default()),
            released: Condvar::new(),
        });
        let delegate = CDelegate::new(shared.clone());
        let manager = unsafe {
            CBCentralManager::initWithDelegate_queue(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&shared.queue),
            )
        };
        lock(&shared.st).manager = Some(manager.clone());
        Ok(Central {
            shared,
            delegate,
            manager,
        })
    }

    /// Nama status adaptor terakhir (untuk diagnostik/contoh).
    pub(crate) fn state_name(&self) -> &'static str {
        state_name(self.shared.gate.current())
    }

    pub(crate) fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        let mgr = Sendable(self.manager.clone());
        if on {
            self.shared.gate.wait_ready(STATE_TIMEOUT)?;
            lock(&self.shared.st).scan = Some(found);
            let sh = self.shared.clone();
            self.shared.queue.exec_async(move || {
                if sh.gate.current() != Some(ST_POWERED_ON) {
                    lock(&sh.st).scan = None;
                    return;
                }
                let svc = [uuid(SERVICE_UUID)];
                let arr = NSArray::from_retained_slice(&svc);
                unsafe {
                    mgr.get()
                        .scanForPeripheralsWithServices_options(Some(&arr), None)
                };
            });
        } else {
            lock(&self.shared.st).scan = None;
            self.shared
                .queue
                .exec_async(move || unsafe { mgr.get().stopScan() });
        }
        Ok(())
    }

    pub(crate) fn connect(&self, id: &str) -> io::Result<Box<dyn MessagePipe>> {
        let nsid = NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(id))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "BLE: the candidate ID is not a UUID",
                )
            })?;
        self.shared.gate.wait_ready(STATE_TIMEOUT)?;

        let key = id.to_ascii_uppercase();
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        self.shared.wait_previous(&key, HANDOFF_TIMEOUT)?;
        if self.shared.gate.current() != Some(ST_POWERED_ON) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        open_pipe(&self.shared.gate, deadline, || {
            self.connect_once(&key, nsid.clone(), deadline)
        })
    }

    fn connect_once(
        &self,
        id: &str,
        nsid: Retained<NSUUID>,
        deadline: Instant,
    ) -> io::Result<Box<dyn MessagePipe>> {
        let (rtx, rrx) = channel();
        let key = id.to_owned();
        let sh = self.shared.clone();
        let mgr = Sendable(self.manager.clone());
        let del = Sendable(self.delegate.clone());
        let nsid = Sendable(nsid);
        self.shared.queue.exec_async(move || {
            let (mgr, del, nsid) = (mgr.get(), del.get(), nsid.get());
            let start = || -> io::Result<()> {
                let cached = lock(&sh.st).seen.get(&key).cloned();
                let p = match cached {
                    Some(p) => p,
                    None => {
                        let ids = NSArray::from_slice(&[&**nsid]);
                        unsafe { mgr.retrievePeripheralsWithIdentifiers(&ids) }
                            .iter()
                            .next()
                            .ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::NotFound,
                                    "BLE: the operating system does not recognize the device",
                                )
                            })?
                    }
                };
                {
                    let mut st = lock(&sh.st);
                    if st.conns.len() >= 16 {
                        return Err(io::Error::from(io::ErrorKind::WouldBlock));
                    }
                    if st.conns.contains_key(&key) || st.retiring.contains_key(&key) {
                        return Err(io::Error::new(
                            io::ErrorKind::AddrInUse,
                            "BLE: this device is already connected",
                        ));
                    }
                    st.conns.insert(
                        key.clone(),
                        Conn {
                            peripheral: p.clone(),
                            tx: None,
                            rx: None,
                            ready: Some(rtx.clone()),
                            driver: None,
                            unsubscribing: false,
                        },
                    );
                }
                unsafe {
                    p.setDelegate(Some(ProtocolObject::from_ref(&**del)));
                    mgr.connectPeripheral_options(&p, None);
                }
                Ok(())
            };
            if let Err(e) = start() {
                let _ = rtx.send(Err(e));
            }
        });

        match rrx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(r) => r,
            Err(_) => {
                let sh = self.shared.clone();
                let key = id.to_owned();
                self.shared.queue.exec_async(move || {
                    sh.fail(&key, io::Error::from(io::ErrorKind::TimedOut));
                });
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "ble: the connection timed out after 15 seconds",
                ))
            }
        }
    }
}

impl Drop for Central {
    fn drop(&mut self) {
        let (conns, mgr) = {
            let mut st = lock(&self.shared.st);
            st.scan = None;
            (std::mem::take(&mut st.conns), st.manager.take())
        };
        let manager = Sendable(self.manager.clone());
        let delegate = Sendable(self.delegate.clone());
        let mut peers = Vec::new();
        for (_, c) in conns {
            if let Some(d) = c.driver {
                d.close();
            }
            if let Some(r) = c.ready {
                let _ = r.send(Err(reset("Bluetooth was stopped")));
            }
            peers.push(c.peripheral);
        }
        let peers = Sendable(peers);
        self.shared.queue.exec_async(move || unsafe {
            manager.get().stopScan();
            for peer in peers.get() {
                manager.get().cancelPeripheralConnection(peer);
            }
            manager.get().setDelegate(None);
            drop(delegate);
        });
        drop(mgr);
    }
}

// ================================================================ PERIPHERAL

struct Sub {
    central: Retained<CBCentral>,
    driver: PipeDriver,
    /// Pesan yang ditolak `updateValue` (antrean radio penuh), dicoba ulang saat siap.
    pending: Option<Vec<u8>>,
}

#[derive(Default)]
struct PState {
    incoming: Option<Sender<Box<dyn MessagePipe>>>,
    manager: Option<Retained<CBPeripheralManager>>,
    tx: Option<Retained<CBMutableCharacteristic>>,
    service_requested: bool,
    service_added: Option<Result<(), String>>,
    adv_result: Option<Result<(), String>>,
    advertising: bool,
    subs: HashMap<String, Sub>,
}
// SAFETY: lihat `Sendable`.
unsafe impl Send for PState {}

struct PShared {
    gate: Gate,
    queue: DispatchRetained<DispatchQueue>,
    st: Mutex<PState>,
    /// Dibangunkan saat `service_added` / `adv_result` terisi.
    cv: Condvar,
}

fn ckey(c: &CBCentral) -> String {
    unsafe { c.identifier().UUIDString() }.to_string()
}

impl PShared {
    fn check_advertiser(&self, state: &PState) -> io::Result<()> {
        let current = self.gate.current();
        if current == Some(ST_POWERED_ON) && state.incoming.is_some() {
            return Ok(());
        }
        Err(state_error(current).unwrap_or_else(|| io::ErrorKind::Interrupted.into()))
    }

    fn close_all(&self) {
        let subs: Vec<Sub> = lock(&self.st).subs.drain().map(|(_, s)| s).collect();
        for s in subs {
            s.driver.close();
        }
    }

    fn drop_sub(&self, id: &str) {
        let sub = lock(&self.st).subs.remove(id);
        if let Some(s) = sub {
            s.driver.close();
        }
    }

    /// Kirim pesan keluar lewat notify; antre ulang bila radio menolak.
    fn pump(&self, id: &str) {
        let (mgr, tx, central, drv, mut pending) = {
            let mut st = lock(&self.st);
            let (Some(mgr), Some(tx)) = (st.manager.clone(), st.tx.clone()) else {
                return;
            };
            let Some(sub) = st.subs.get_mut(id) else {
                return;
            };
            (
                mgr,
                tx,
                sub.central.clone(),
                sub.driver.clone(),
                sub.pending.take(),
            )
        };
        if drv.is_closed() {
            self.drop_sub(id);
            return;
        }
        let targets = NSArray::from_slice(&[&*central]);
        while let Some(m) = pending.take().or_else(|| drv.take_outgoing()) {
            let ok = unsafe {
                mgr.updateValue_forCharacteristic_onSubscribedCentrals(
                    &NSData::with_bytes(&m),
                    &tx,
                    Some(&targets),
                )
            };
            if !ok {
                pending = Some(m);
                break;
            }
        }
        if let Some(m) = pending {
            if let Some(sub) = lock(&self.st).subs.get_mut(id) {
                sub.pending = Some(m);
            }
        }
    }

    fn pump_all(&self) {
        let ids: Vec<String> = lock(&self.st).subs.keys().cloned().collect();
        for id in ids {
            self.pump(&id);
        }
    }

    fn on_subscribe(self: &Arc<Self>, central: &CBCentral, ch: &CBCharacteristic) {
        if !uuid_is(&unsafe { ch.UUID() }, CHAR_TX_UUID) {
            return;
        }
        let id = ckey(central);
        let incoming = {
            let st = lock(&self.st);
            if st.subs.len() >= 16 && !st.subs.contains_key(&id) {
                return;
            }
            let Some(incoming) = st.incoming.clone() else {
                return;
            };
            incoming
        };
        let mtu = match unsafe { central.maximumUpdateValueLength() } {
            0 => FALLBACK_MTU,
            n => n,
        };
        let (end, drv) = radio_pipe(mtu);
        let old = lock(&self.st).subs.insert(
            id.clone(),
            Sub {
                central: central.retain(),
                driver: drv.clone(),
                pending: None,
            },
        );
        if let Some(o) = old {
            o.driver.close();
        }
        let me = self.clone();
        let key = id.clone();
        drv.set_outgoing_notify(Arc::new(move || {
            let me = me.clone();
            let key = key.clone();
            let q = me.queue.clone();
            q.exec_async(move || me.pump(&key));
        }));
        if incoming.send(Box::new(end)).is_err() {
            self.drop_sub(&id);
        }
    }

    fn on_writes(&self, pm: &CBPeripheralManager, reqs: &NSArray<CBATTRequest>) {
        for r in reqs.iter() {
            if !uuid_is(&unsafe { r.characteristic().UUID() }, CHAR_RX_UUID) {
                continue;
            }
            let id = ckey(&*unsafe { r.central() });
            let Some(v) = (unsafe { r.value() }) else {
                continue;
            };
            let drv = lock(&self.st).subs.get(&id).map(|s| s.driver.clone());
            if let Some(d) = drv {
                if !d.deliver(data_vec(&v)) && !d.is_closed() {
                    self.drop_sub(&id);
                }
            }
        }
        // Satu respons untuk request pertama menjawab seluruh kelompok (write-with-response);
        // tidak berbahaya untuk write-without-response.
        if let Some(first) = reqs.iter().next() {
            unsafe { pm.respondToRequest_withResult(&first, CBATTError::Success) };
        }
    }
}

define_class!(
    // SAFETY: superclass NSObject tanpa syarat subclassing; tidak ada `Drop`.
    #[unsafe(super = NSObject)]
    #[name = "TetitutsBlePeripheralDelegate"]
    #[ivars = Arc<PShared>]
    struct PDelegate;

    unsafe impl NSObjectProtocol for PDelegate {}

    unsafe impl CBPeripheralManagerDelegate for PDelegate {
        #[unsafe(method(peripheralManagerDidUpdateState:))]
        fn did_update_state(&self, pm: &CBPeripheralManager) {
            let s = unsafe { pm.state() }.0;
            let sh = self.ivars();
            sh.gate.set(s);
            if s != ST_POWERED_ON {
                // Layanan hilang saat adaptor mati: harus ditambahkan lagi.
                {
                    let mut st = lock(&sh.st);
                    st.service_requested = false;
                    st.service_added = None;
                    st.advertising = false;
                    st.adv_result = None;
                    st.incoming = None;
                }
                sh.cv.notify_all();
                sh.close_all();
            }
        }

        #[unsafe(method(peripheralManager:didAddService:error:))]
        fn did_add_service(
            &self,
            _pm: &CBPeripheralManager,
            _service: &CBService,
            error: Option<&NSError>,
        ) {
            let sh = self.ivars();
            lock(&sh.st).service_added = Some(match error {
                None => Ok(()),
                Some(_) => Err(err_text(error)),
            });
            sh.cv.notify_all();
        }

        #[unsafe(method(peripheralManagerDidStartAdvertising:error:))]
        fn did_start_advertising(&self, _pm: &CBPeripheralManager, error: Option<&NSError>) {
            let sh = self.ivars();
            {
                let mut st = lock(&sh.st);
                st.advertising = st.incoming.is_some() && error.is_none();
                st.adv_result = Some(match error {
                    None => Ok(()),
                    Some(_) => Err(err_text(error)),
                });
            }
            sh.cv.notify_all();
        }

        #[unsafe(method(peripheralManager:central:didSubscribeToCharacteristic:))]
        fn did_subscribe(
            &self,
            _pm: &CBPeripheralManager,
            central: &CBCentral,
            characteristic: &CBCharacteristic,
        ) {
            self.ivars().on_subscribe(central, characteristic);
        }

        #[unsafe(method(peripheralManager:central:didUnsubscribeFromCharacteristic:))]
        fn did_unsubscribe(
            &self,
            _pm: &CBPeripheralManager,
            central: &CBCentral,
            characteristic: &CBCharacteristic,
        ) {
            if uuid_is(&unsafe { characteristic.UUID() }, CHAR_TX_UUID) {
                self.ivars().drop_sub(&ckey(central));
            }
        }

        #[unsafe(method(peripheralManager:didReceiveWriteRequests:))]
        fn did_receive_writes(&self, pm: &CBPeripheralManager, requests: &NSArray<CBATTRequest>) {
            self.ivars().on_writes(pm, requests);
        }

        #[unsafe(method(peripheralManagerIsReadyToUpdateSubscribers:))]
        fn ready_to_update(&self, _pm: &CBPeripheralManager) {
            self.ivars().pump_all();
        }
    }
);

impl PDelegate {
    fn new(shared: Arc<PShared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        // SAFETY: `init` milik NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) struct Peripheral {
    shared: Arc<PShared>,
    _delegate: Retained<PDelegate>,
    manager: Retained<CBPeripheralManager>,
}
// SAFETY: lihat `Sendable`.
unsafe impl Send for Peripheral {}

impl Peripheral {
    /// Membuat `CBPeripheralManager` (dapat memicu dialog izin Bluetooth).
    pub(crate) fn new() -> io::Result<Peripheral> {
        let shared = Arc::new(PShared {
            gate: Gate::new(),
            queue: queue("tetituts.ble.peripheral"),
            st: Mutex::new(PState::default()),
            cv: Condvar::new(),
        });
        let delegate = PDelegate::new(shared.clone());
        let manager = unsafe {
            CBPeripheralManager::initWithDelegate_queue(
                CBPeripheralManager::alloc(),
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&shared.queue),
            )
        };
        lock(&shared.st).manager = Some(manager.clone());
        Ok(Peripheral {
            shared,
            _delegate: delegate,
            manager,
        })
    }

    pub(crate) fn state_name(&self) -> &'static str {
        state_name(self.shared.gate.current())
    }

    /// Tunggu `done` terisi (di bawah kunci) sampai `ADV_TIMEOUT`; ambil hasilnya.
    fn wait_slot(
        &self,
        what: &str,
        slot: impl Fn(&mut PState) -> &mut Option<Result<(), String>>,
    ) -> io::Result<()> {
        let deadline = Instant::now() + ADV_TIMEOUT;
        let mut g = lock(&self.shared.st);
        loop {
            self.shared.check_advertiser(&g)?;
            if let Some(r) = slot(&mut g).take() {
                return r.map_err(|e| other(format!("{what}: {e}")));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("BLE: CoreBluetooth did not respond to {what}"),
                ));
            }
            g = self
                .shared
                .cv
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn ensure_service(&self) -> io::Result<()> {
        let first = {
            let mut st = lock(&self.shared.st);
            let first = !st.service_requested;
            if first {
                st.service_requested = true;
                st.service_added = None;
            }
            first
        };
        if first {
            let sh = self.shared.clone();
            let mgr = Sendable(self.manager.clone());
            self.shared.queue.exec_async(move || {
                let tx = unsafe {
                    CBMutableCharacteristic::initWithType_properties_value_permissions(
                        CBMutableCharacteristic::alloc(),
                        &uuid(CHAR_TX_UUID),
                        CBCharacteristicProperties::Notify,
                        None,
                        CBAttributePermissions::Readable,
                    )
                };
                let rx = unsafe {
                    CBMutableCharacteristic::initWithType_properties_value_permissions(
                        CBMutableCharacteristic::alloc(),
                        &uuid(CHAR_RX_UUID),
                        CBCharacteristicProperties::WriteWithoutResponse
                            | CBCharacteristicProperties::Write,
                        None,
                        CBAttributePermissions::Writeable,
                    )
                };
                let svc = unsafe {
                    CBMutableService::initWithType_primary(
                        CBMutableService::alloc(),
                        &uuid(SERVICE_UUID),
                        true,
                    )
                };
                let chars =
                    NSArray::from_retained_slice(&[tx.clone().into_super(), rx.into_super()]);
                unsafe { svc.setCharacteristics(Some(&chars)) };
                lock(&sh.st).tx = Some(tx);
                unsafe { mgr.get().addService(&svc) };
            });
        }
        let r = self.wait_service_peek();
        if r.is_err() {
            let mut st = lock(&self.shared.st);
            st.service_requested = false;
            st.service_added = None;
        }
        r
    }

    /// Dipanggil bila `service_requested` sudah true: tunggu sampai terisi (tanpa mengambilnya).
    fn wait_service_peek(&self) -> io::Result<()> {
        let deadline = Instant::now() + ADV_TIMEOUT;
        let mut g = lock(&self.shared.st);
        loop {
            self.shared.check_advertiser(&g)?;
            match &g.service_added {
                Some(Ok(())) => return Ok(()),
                Some(Err(e)) => return Err(other(format!("addService: {e}"))),
                None => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "BLE: CoreBluetooth did not respond to addService",
                ));
            }
            g = self
                .shared
                .cv
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    pub(crate) fn advertise(
        &self,
        on: bool,
        incoming: Sender<Box<dyn MessagePipe>>,
    ) -> io::Result<()> {
        let mgr = Sendable(self.manager.clone());
        if !on {
            {
                let mut st = lock(&self.shared.st);
                st.incoming = None;
                st.advertising = false;
            }
            self.shared
                .queue
                .exec_async(move || unsafe { mgr.get().stopAdvertising() });
            return Ok(());
        }
        self.shared.gate.wait_ready(STATE_TIMEOUT)?;
        lock(&self.shared.st).incoming = Some(incoming);
        self.ensure_service()?;
        {
            let mut st = lock(&self.shared.st);
            if st.advertising {
                return Ok(());
            }
            st.adv_result = None;
        }
        self.shared.queue.exec_async(move || {
            let svc = [uuid(SERVICE_UUID)];
            let uuids = NSArray::from_retained_slice(&svc);
            let name = NSString::from_str(LOCAL_NAME);
            let keys: [&NSString; 2] = unsafe {
                [
                    CBAdvertisementDataLocalNameKey,
                    CBAdvertisementDataServiceUUIDsKey,
                ]
            };
            // SAFETY: nilai NSString/NSArray sebagai AnyObject.
            let vals: Vec<Retained<AnyObject>> = unsafe {
                vec![
                    Retained::cast_unchecked::<AnyObject>(name),
                    Retained::cast_unchecked::<AnyObject>(uuids),
                ]
            };
            let dict = NSDictionary::from_retained_objects(&keys, &vals);
            unsafe { mgr.get().startAdvertising(Some(&dict)) };
        });
        self.wait_slot("startAdvertising", |s| &mut s.adv_result)
    }
}

impl Drop for Peripheral {
    fn drop(&mut self) {
        {
            let mut st = lock(&self.shared.st);
            st.incoming = None;
            st.manager = None;
            st.tx = None;
        }
        self.shared.close_all();
        let manager = Sendable(self.manager.clone());
        let delegate = Sendable(self._delegate.clone());
        self.shared.queue.exec_async(move || unsafe {
            manager.get().stopAdvertising();
            manager.get().removeAllServices();
            manager.get().setDelegate(None);
            drop(delegate);
        });
    }
}

#[cfg(test)]
mod tests {
    //! Tes TIDAK membuat manager CoreBluetooth (tanpa Info.plist TCC bisa mematikan biner tes).
    use super::*;

    #[test]
    fn retry_only_one_early_disconnect_within_the_original_budget() {
        let gate = Gate::new();
        gate.set(ST_POWERED_ON);
        let until = Instant::now() + CONNECT_TIMEOUT;
        let mut calls = 0;
        open_pipe(&gate, until, || {
            calls += 1;
            if calls == 1 {
                Err(reset("disconnected before subscribe"))
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(calls, 2);
        for (state, deadline, kind, limit) in [
            (ST_POWERED_ON, until, io::ErrorKind::ConnectionReset, 2),
            (ST_POWERED_OFF, until, io::ErrorKind::ConnectionReset, 1),
            (
                ST_POWERED_ON,
                Instant::now(),
                io::ErrorKind::ConnectionReset,
                1,
            ),
            (ST_POWERED_ON, until, io::ErrorKind::PermissionDenied, 1),
            (ST_POWERED_ON, until, io::ErrorKind::Other, 1),
        ] {
            gate.set(state);
            let mut calls = 0;
            let result: io::Result<()> = open_pipe(&gate, deadline, || {
                calls += 1;
                Err(kind.into())
            });
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(calls, limit);
        }
    }

    #[test]
    fn reconnect_waits_only_for_the_previous_device_and_recovers_without_callback() {
        let shared = Arc::new(CShared {
            gate: Gate::new(),
            queue: queue("tetituts.ble.test-reconnect"),
            st: Mutex::default(),
            released: Condvar::new(),
        });
        let mut st = lock(&shared.st);
        st.retiring
            .insert("old".into(), Instant::now() + HANDOFF_TIMEOUT);
        st.retiring.insert("stale".into(), Instant::now());
        drop(st);
        shared.wait_previous("other", Duration::ZERO).unwrap();
        shared.wait_previous("stale", Duration::ZERO).unwrap();
        assert_eq!(
            shared
                .wait_previous("old", Duration::ZERO)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AddrInUse
        );
        let callback = shared.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            callback.finish("old", reset("disconnected"), false);
        });
        shared.wait_previous("old", Duration::from_secs(2)).unwrap();
        t.join().unwrap();
    }

    #[test]
    fn power_loss_stops_scanning_even_without_a_peripheral() {
        let (tx, rx) = channel();
        let shared = CShared {
            gate: Gate::new(),
            queue: queue("tetituts.ble.test-central"),
            released: Condvar::new(),
            st: Mutex::new(CState {
                scan: Some(tx),
                ..Default::default()
            }),
        };
        lock(&shared.st)
            .retiring
            .insert("old".into(), Instant::now() + HANDOFF_TIMEOUT);
        shared.fail_all("off");
        shared.wait_previous("old", Duration::ZERO).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn a_revoked_advertisement_cannot_complete_an_earlier_request() {
        let shared = PShared {
            gate: Gate::new(),
            queue: queue("tetituts.ble.test-adv"),
            st: Mutex::default(),
            cv: Condvar::new(),
        };
        let mut st = PState {
            incoming: Some(channel().0),
            ..Default::default()
        };
        shared.gate.set(ST_POWERED_ON);
        shared.check_advertiser(&st).unwrap();
        shared.gate.set(ST_POWERED_OFF);
        assert_eq!(
            shared.check_advertiser(&st).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        shared.gate.set(ST_POWERED_ON);
        st.incoming = None;
        assert_eq!(
            shared.check_advertiser(&st).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn state_errors_map_to_clear_kinds() {
        assert!(state_error(None).is_none());
        assert!(state_error(Some(ST_UNKNOWN)).is_none());
        assert!(state_error(Some(ST_RESETTING)).is_none());
        assert!(state_error(Some(ST_POWERED_ON)).is_none());
        let e = state_error(Some(ST_UNAUTHORIZED)).unwrap();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("System Settings"));
        assert_eq!(
            state_error(Some(ST_UNSUPPORTED)).unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        let off = state_error(Some(ST_POWERED_OFF)).unwrap();
        assert_eq!(off.kind(), io::ErrorKind::NotConnected);
        assert!(off.to_string().contains("Bluetooth is off"));
    }

    #[test]
    fn gate_waits_for_state_and_reports_it() {
        let g = Arc::new(Gate::new());
        assert_eq!(
            g.wait_ready(Duration::from_millis(30)).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        let g2 = g.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            g2.set(ST_POWERED_ON);
        });
        g.wait_ready(Duration::from_secs(5)).unwrap();
        t.join().unwrap();
        assert_eq!(state_name(g.current()), "poweredOn");
        g.set(ST_UNAUTHORIZED);
        assert_eq!(
            g.wait_ready(Duration::from_secs(5)).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn uuid_helpers_roundtrip_case_insensitively() {
        let u = uuid(SERVICE_UUID);
        assert!(uuid_is(&u, SERVICE_UUID));
        assert!(uuid_is(&u, &SERVICE_UUID.to_uppercase()));
        assert!(!uuid_is(&u, CHAR_TX_UUID));
    }
}
