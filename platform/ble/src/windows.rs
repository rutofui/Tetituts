//! Backend BLE Windows: WinRT lewat crate `windows` (Rust murni).
//!
//! Antarmuka ke `lib.rs`: `Central` (browse/connect) dan `Peripheral`
//! (advertise). Pesan = satu nilai karakteristik <= mtu.
//!
//! Penyederhanaan (disengaja, terdokumentasi):
//! - Central: `BluetoothLEAdvertisementWatcher` aktif dengan filter service UUID (dicek ulang di
//!   callback). id kandidat = alamat Bluetooth 12 digit heks (`AABBCCDDEEFF`); `connect` juga
//!   menerima `AA:BB:CC:DD:EE:FF`. Kandidat dikirim sekali per alamat, dan sekali lagi bila nama
//!   baru muncul (nama sering ada di paket scan response). Status radio mati/dicabut diketahui
//!   dari event `Stopped` watcher (fitur `Devices_Radios` tidak diaktifkan).
//! - `connect`: `FromBluetoothAddressAsync` -> `GetGattServicesForUuidWithCacheModeAsync(Uncached)`
//!   -> karakteristik TX (CCCD Notify + `ValueChanged`) dan RX (konfirmasi saat pembukaan
//!   bila didukung). MTU mengikuti `MaxPduSizeChanged` hingga 180 byte. `MaintainConnection`
//!   dinyalakan. Tenggat `CONNECT_TIMEOUT` lewat benang pembantu.
//! - Peripheral: `GattServiceProvider` + dua karakteristik lokal (TX notify, RX
//!   write-without-response), `StartAdvertisingWithParameters(connectable, discoverable)`. Satu
//!   pipa PER klien berlangganan (`SubscribedClientsChanged`); RX write dirutekan menurut id sesi
//!   klien; notifikasi lewat `NotifyValueForSubscribedClientAsync`. Windows tidak mengiklankan
//!   nama lokal lewat API ini (memakai nama perangkat) dan tidak punya API memutus klien: pipa
//!   yang di-drop menghentikan pengiriman, tautan putus saat klien sendiri memutus.
//! - Semua `.join()` (blocking, pengganti `.get()` pada windows-future 0.3) di benang pekerja atau benang pembantu. Satu-satunya pengecualian:
//!   WriteRequested binds each deferral to the current subscription before queueing it.
//! - Tidak diimplementasikan: pairing/bonding, beberapa adaptor, L2CAP.
//!
//! Waker pipa tidak dipanggil sambil memegang `Mutex`. Logika murni ada di `pure.rs` (diuji di
//! host mana pun); modul ini sendiri hanya terkompilasi di Windows dan tidak diuji dengan radio.

mod pure;

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use tetituts::ports::{BleCandidate, MessagePipe};
use windows::core::{Ref, GUID};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementFilter, BluetoothLEAdvertisementReceivedEventArgs,
    BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementWatcherStatus,
    BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCharacteristicProperties,
    GattClientCharacteristicConfigurationDescriptorValue, GattLocalCharacteristic,
    GattLocalCharacteristicParameters, GattServiceProvider,
    GattServiceProviderAdvertisementStatus as AdvertStatus,
    GattServiceProviderAdvertisementStatusChangedEventArgs,
    GattServiceProviderAdvertisingParameters, GattSession, GattSubscribedClient,
    GattValueChangedEventArgs, GattWriteOption, GattWriteRequestedEventArgs,
};
use windows::Devices::Bluetooth::{
    BluetoothAdapter, BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
    BluetoothLEPreferredConnectionParameters,
    BluetoothLEPreferredConnectionParametersRequestStatus as RequestStatus,
};
use windows::Foundation::{Deferral, TypedEventHandler};
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

use crate::pipe::{radio_pipe, spawn_drain, PipeDriver};
use crate::{CHAR_RX_UUID, CHAR_TX_UUID, SERVICE_UUID};

use pure::*;

/// Batas `connect` (hubung + discover + subscribe).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Batas menunggu watcher berstatus Started setelah `Start()`.
const WATCH_START_TIMEOUT: Duration = Duration::from_millis(1500);
/// Batas permintaan tulis masuk yang belum diselesaikan.
const WRITE_REQUEST_DEPTH: usize = 256;

// ---------------------------------------------------------------- utilitas

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn win(e: windows::core::Error) -> io::Error {
    hresult_error(e.code().0, &e.message())
}

fn guid(s: &str) -> GUID {
    // Konstanta di lib.rs dijamin valid oleh tes `uuids_are_valid_and_distinct`.
    GUID::from_u128(parse_uuid(s).unwrap_or(0))
}

fn other(msg: impl Into<String>) -> io::Error {
    io::Error::other(format!("ble: {}", msg.into()))
}

fn to_buffer(b: &[u8]) -> windows::core::Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(b)?;
    w.DetachBuffer()
}

fn from_buffer(b: &IBuffer) -> windows::core::Result<Vec<u8>> {
    let r = DataReader::FromBuffer(b)?;
    let mut v = vec![0u8; r.UnconsumedBufferLength()? as usize];
    r.ReadBytes(&mut v)?;
    Ok(v)
}

/// Adaptor bawaan yang mendukung BLE dan peran `need_peripheral`; galat jelas bila tidak.
fn check_adapter(need_peripheral: bool) -> io::Result<()> {
    let no_adapter = || io::Error::new(io::ErrorKind::Unsupported, "No Bluetooth adapter found");
    let a = BluetoothAdapter::GetDefaultAsync()
        .and_then(|op| op.join())
        .map_err(|_| no_adapter())?;
    if !a.IsLowEnergySupported().map_err(win)? {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The adapter does not support Bluetooth LE",
        ));
    }
    let (ok, role) = if need_peripheral {
        (a.IsPeripheralRoleSupported().map_err(win)?, "peripheral")
    } else {
        (a.IsCentralRoleSupported().map_err(win)?, "central")
    };
    if !ok {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("The adapter does not support the {role} role"),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- central

struct Scan {
    watcher: BluetoothLEAdvertisementWatcher,
    received: i64,
    stopped: i64,
}

impl Scan {
    fn stop(self) {
        let _ = self.watcher.RemoveReceived(self.received);
        let _ = self.watcher.RemoveStopped(self.stopped);
        let _ = self.watcher.Stop();
    }
}

/// Sisi central: watcher iklan + koneksi GATT.
pub(crate) struct Central {
    scan: Mutex<Option<Scan>>,
}

impl Central {
    pub(crate) fn new() -> io::Result<Central> {
        check_adapter(false)?;
        Ok(Central {
            scan: Mutex::new(None),
        })
    }

    pub(crate) fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        if let Some(old) = lock(&self.scan).take() {
            old.stop();
        }
        if !on {
            return Ok(());
        }
        let svc = guid(SERVICE_UUID);
        let filter = BluetoothLEAdvertisementFilter::new().map_err(win)?;
        filter
            .Advertisement()
            .and_then(|a| a.ServiceUuids())
            .and_then(|u| u.Append(svc))
            .map_err(win)?;
        let w = BluetoothLEAdvertisementWatcher::Create(&filter).map_err(win)?;
        w.SetScanningMode(BluetoothLEScanningMode::Active)
            .map_err(win)?;

        // alamat -> sudah dikirim dengan nama?
        let seen: Mutex<HashMap<u64, bool>> = Mutex::new(HashMap::new());
        let listener = Arc::new(Mutex::new(Some(found)));
        let results = listener.clone();
        let received = w
            .Received(&TypedEventHandler::new(
                move |_: Ref<BluetoothLEAdvertisementWatcher>,
                      a: Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
                    let a = a.ok()?;
                    let ad = a.Advertisement()?;
                    let uuids = ad.ServiceUuids()?;
                    let mut has = false;
                    for i in 0..uuids.Size()? {
                        has |= uuids.GetAt(i)? == svc;
                    }
                    if !has {
                        return Ok(());
                    }
                    let addr = a.BluetoothAddress()?;
                    let name = ad.LocalName()?.to_string();
                    {
                        let mut s = lock(&seen);
                        let named = s.get(&addr).copied();
                        let now_named = !name.is_empty();
                        if named.is_some_and(|n| n || !now_named) {
                            return Ok(());
                        }
                        s.insert(addr, now_named);
                    }
                    let rssi = a.RawSignalStrengthInDBm()?;
                    let id = format_addr(addr);
                    // -127 = RSSI indisponible.
                    let Some(found) = lock(&results).clone() else {
                        return Ok(());
                    };
                    let _ = found.send(BleCandidate {
                        name: if name.is_empty() { id.clone() } else { name },
                        id,
                        rssi: (rssi != -127).then_some(rssi),
                    });
                    Ok(())
                },
            ))
            .map_err(win)?;
        let stop_err: Arc<Mutex<Option<i32>>> = Arc::new(Mutex::new(None));
        let se = stop_err.clone();
        let stopped = w
            .Stopped(&TypedEventHandler::new(
                move |_: Ref<BluetoothLEAdvertisementWatcher>,
                      a: Ref<BluetoothLEAdvertisementWatcherStoppedEventArgs>| {
                    if let Ok(e) = a.ok().and_then(|a| a.Error()) {
                        *lock(&se) = Some(e.0);
                    }
                    // Notify the subscriber even if there are no more packets.
                    lock(&listener).take();
                    Ok(())
                },
            ))
            .map_err(win)?;
        let scan = Scan {
            watcher: w.clone(),
            received,
            stopped,
        };
        if let Err(e) = w.Start() {
            scan.stop();
            return Err(win(e));
        }
        // Tunggu Started; Aborted berarti radio mati/izin ditolak (alasan datang lewat `Stopped`).
        let deadline = Instant::now() + WATCH_START_TIMEOUT;
        loop {
            let st = match w.Status() {
                Ok(st) => st,
                Err(e) => {
                    scan.stop();
                    return Err(win(e));
                }
            };
            if st == BluetoothLEAdvertisementWatcherStatus::Started {
                break;
            }
            if st == BluetoothLEAdvertisementWatcherStatus::Aborted || Instant::now() > deadline {
                thread::sleep(Duration::from_millis(100));
                let code = *lock(&stop_err);
                scan.stop();
                return Err(match code.map(bluetooth_error) {
                    Some(Err(e)) => e,
                    _ => other(
                        "Scanning could not start (Bluetooth is off or permission was denied)",
                    ),
                });
            }
            thread::sleep(Duration::from_millis(50));
        }
        *lock(&self.scan) = Some(scan);
        Ok(())
    }

    pub(crate) fn connect(&self, id: &str) -> io::Result<Box<dyn MessagePipe>> {
        let addr = parse_addr(id)?;
        let (tx, rx) = channel();
        thread::spawn(move || {
            let _ = tx.send(do_connect(addr));
        });
        match rx.recv_timeout(CONNECT_TIMEOUT) {
            Ok(r) => r,
            // Pipa yang terlambat jadi di-drop oleh pengirim hasil => penguras memutus tautan.
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "ble: the connection timed out",
            )),
        }
    }
}

fn find_char(
    svc: &windows::Devices::Bluetooth::GenericAttributeProfile::GattDeviceService,
    uuid: &str,
    what: &str,
) -> io::Result<GattCharacteristic> {
    let r = svc
        .GetCharacteristicsForUuidWithCacheModeAsync(guid(uuid), BluetoothCacheMode::Uncached)
        .and_then(|op| op.join())
        .map_err(win)?;
    comm_status(r.Status().map_err(win)?.0, what)?;
    let v = r.Characteristics().map_err(win)?;
    if v.Size().map_err(win)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("BLE: the Tetituts {what} characteristic was not found"),
        ));
    }
    v.GetAt(0).map_err(win)
}

struct Registration<F: FnOnce()>(Option<F>);
impl<F: FnOnce()> Drop for Registration<F> {
    fn drop(&mut self) {
        if let Some(remove) = self.0.take() {
            remove();
        }
    }
}

fn prefer_short_interval(dev: &BluetoothLEDevice) -> Option<Registration<impl FnOnce()>> {
    // The Windows 11 preference is optional. An unsupported API or a busy
    // adapter must not prevent an otherwise usable GATT connection.
    let params = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().ok()?;
    let request = dev.RequestPreferredConnectionParameters(&params).ok()?;
    hold_interval_request(request.Status(), move || {
        let _ = request.Close();
    })
}

fn hold_interval_request<F: FnOnce()>(
    status: windows::core::Result<RequestStatus>,
    close: F,
) -> Option<Registration<F>> {
    let release = Registration(Some(close));
    matches!(status, Ok(RequestStatus::Success)).then_some(release)
}

// CoreBluetooth may still have the previous notification subscription on a
// fast reconnect. Request a fresh subscription before the first TLS bytes.
fn clear_subscription(tx: &GattCharacteristic) {
    let _ = tx
        .WriteClientCharacteristicConfigurationDescriptorAsync(
            GattClientCharacteristicConfigurationDescriptorValue::None,
        )
        .and_then(|op| op.join());
}

fn central_payload(pdu: u16) -> usize {
    // The negotiated ATT PDU can exceed the peer's write limit.
    payload_from_pdu(pdu).min(180)
}

fn write_mode(properties: GattCharacteristicProperties, sent: usize) -> GattWriteOption {
    if properties.contains(GattCharacteristicProperties::Write)
        && (sent < 8 || !properties.contains(GattCharacteristicProperties::WriteWithoutResponse))
    {
        GattWriteOption::WriteWithResponse
    } else {
        GattWriteOption::WriteWithoutResponse
    }
}

fn do_connect(addr: u64) -> io::Result<Box<dyn MessagePipe>> {
    let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)
        .and_then(|op| op.join())
        .map_err(|e| {
            let e = win(e);
            io::Error::new(
                e.kind(),
                format!(
                    "{e} (device {} may not have been discovered)",
                    format_addr(addr)
                ),
            )
        })?;
    let result = (|| {
        let r = dev
            .GetGattServicesForUuidWithCacheModeAsync(
                guid(SERVICE_UUID),
                BluetoothCacheMode::Uncached,
            )
            .and_then(|op| op.join())
            .map_err(win)?;
        comm_status(r.Status().map_err(win)?.0, "GATT service discovery")?;
        let svcs = r.Services().map_err(win)?;
        if svcs.Size().map_err(win)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "The Tetituts service was not found on the device",
            ));
        }
        let svc = svcs.GetAt(0).map_err(win)?;
        let tx = find_char(&svc, CHAR_TX_UUID, "TX")?;
        let rx = find_char(&svc, CHAR_RX_UUID, "RX")?;

        let session = svc.Session().map_err(win)?;
        let _ = session.SetMaintainConnection(true);
        let mtu = central_payload(session.MaxPduSize().map_err(win)?);
        clear_subscription(&tx);
        let (end, drv) = radio_pipe(mtu);

        let d = drv.clone();
        let mtu_token = session
            .MaxPduSizeChanged(&TypedEventHandler::new(
                move |s: Ref<GattSession>, _: Ref<windows::core::IInspectable>| {
                    if let Ok(s) = s.ok() {
                        d.set_mtu(central_payload(s.MaxPduSize()?));
                    }
                    Ok(())
                },
            ))
            .map_err(win)?;
        let d = drv.clone();
        let session_guard = Registration(Some(move || {
            let _ = session.RemoveMaxPduSizeChanged(mtu_token);
            let _ = session.SetMaintainConnection(false);
            let _ = session.Close();
        }));
        let status_token = dev
            .ConnectionStatusChanged(&TypedEventHandler::new(
                move |s: Ref<BluetoothLEDevice>, _: Ref<windows::core::IInspectable>| {
                    if let Ok(s) = s.ok() {
                        if s.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected {
                            d.close();
                        }
                    }
                    Ok(())
                },
            ))
            .map_err(win)?;
        let d = drv.clone();
        let status_dev = dev.clone();
        let status_guard = Registration(Some(move || {
            let _ = status_dev.RemoveConnectionStatusChanged(status_token);
        }));
        let value_token = tx
            .ValueChanged(&TypedEventHandler::new(
                move |_: Ref<GattCharacteristic>, a: Ref<GattValueChangedEventArgs>| {
                    let v = from_buffer(&a.ok()?.CharacteristicValue()?)?;
                    if !d.deliver(v) {
                        // Aliran rusak bila pesan dibuang: tutup tautan.
                        d.close();
                    }
                    Ok(())
                },
            ))
            .map_err(win)?;
        let subscribed = tx.clone();
        let value_guard = Registration(Some(move || {
            let _ = subscribed.RemoveValueChanged(value_token);
        }));
        let w = tx
            .WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::Notify,
            )
            .and_then(|op| op.join())
            .map_err(win)?;
        comm_status(w.0, "subscribe TX")?;
        // Hold the radio preference only while this subscription is alive.
        let interval = prefer_short_interval(&dev);
        let properties = rx.CharacteristicProperties().map_err(win)?;
        // Give the peripheral time to register the notification subscriber.
        // This delay applies only to opening a pipe, never to screen changes.
        thread::sleep(Duration::from_millis(200));

        let rx2 = rx.clone();
        let dev2 = dev.clone();
        let mut sent = 0usize;
        spawn_drain(
            drv,
            move |msg| {
                let st = rx2
                    .WriteValueWithOptionAsync(
                        &to_buffer(&msg).map_err(win)?,
                        write_mode(properties, sent),
                    )
                    .and_then(|op| op.join())
                    .map_err(win)?;
                comm_status(st.0, "RX write")?;
                sent = sent.saturating_add(1);
                Ok(())
            },
            move || {
                clear_subscription(&tx);
                drop(interval);
                drop((value_guard, status_guard, session_guard));
                let _ = dev2.Close();
            },
        );
        Ok(Box::new(end) as Box<dyn MessagePipe>)
    })();
    if result.is_err() {
        let _ = dev.Close();
    }
    result
}

// ---------------------------------------------------------------- peripheral

struct PState {
    incoming: Option<Sender<Box<dyn MessagePipe>>>,
    /// id sesi klien -> pipa.
    clients: HashMap<String, PipeDriver>,
}

type Shared = Arc<Mutex<PState>>;

impl PState {
    fn subscribed(&self, id: &str) -> Option<PipeDriver> {
        self.clients
            .get(id)
            .filter(|pipe| !pipe.is_closed())
            .cloned()
    }

    fn stop(&mut self) -> Vec<PipeDriver> {
        self.incoming = None;
        self.clients.drain().map(|(_, pipe)| pipe).collect()
    }
}

struct Active {
    provider: GattServiceProvider,
    tx: GattLocalCharacteristic,
    rx: GattLocalCharacteristic,
    subs_token: i64,
    write_token: i64,
    advert_token: Option<i64>,
    alive: Arc<AtomicBool>,
    st: Shared,
}

/// Sisi peripheral: server GATT lokal + iklan.
pub(crate) struct Peripheral {
    active: Mutex<Option<Active>>,
}

fn session_id(s: &GattSession) -> windows::core::Result<String> {
    Ok(s.DeviceId()?.Id()?.to_string())
}

fn local_char(
    svc: &windows::Devices::Bluetooth::GenericAttributeProfile::GattLocalService,
    uuid: &str,
    props: GattCharacteristicProperties,
    what: &str,
) -> io::Result<GattLocalCharacteristic> {
    let p = GattLocalCharacteristicParameters::new().map_err(win)?;
    p.SetCharacteristicProperties(props).map_err(win)?;
    let r = svc
        .CreateCharacteristicAsync(guid(uuid), &p)
        .and_then(|op| op.join())
        .map_err(win)?;
    bluetooth_error(r.Error().map_err(win)?.0)
        .map_err(|e| io::Error::new(e.kind(), format!("{e} ({what})")))?;
    r.Characteristic().map_err(win)
}

/// Selaraskan pipa dengan klien yang sedang berlangganan TX: pipa baru untuk klien baru (dikirim
/// ke `incoming`), tutup pipa klien yang berhenti.
fn sync_clients(st: &Shared, tx: &GattLocalCharacteristic) -> windows::core::Result<()> {
    let subs = tx.SubscribedClients()?;
    let mut live: HashMap<String, GattSubscribedClient> = HashMap::new();
    for i in 0..subs.Size()? {
        let c = subs.GetAt(i)?;
        live.insert(session_id(&c.Session()?)?, c);
    }
    let mut s = lock(st);
    if s.incoming.is_none() {
        // An already dispatched subscription callback outlived teardown.
        return Ok(());
    }
    s.clients.retain(|id, drv| {
        let keep = live.contains_key(id);
        if !keep {
            drv.close();
        }
        keep
    });
    for (id, client) in live {
        if s.clients.contains_key(&id) {
            continue;
        }
        let (end, drv) = radio_pipe(payload_from_notification(client.MaxNotificationSize()?));
        let d = drv.clone();
        let size_token = client.MaxNotificationSizeChanged(&TypedEventHandler::new(
            move |c: Ref<GattSubscribedClient>, _: Ref<windows::core::IInspectable>| {
                if let Ok(c) = c.ok() {
                    d.set_mtu(payload_from_notification(c.MaxNotificationSize()?));
                }
                Ok(())
            },
        ))?;
        let (tx2, c2) = (tx.clone(), client.clone());
        spawn_drain(
            drv.clone(),
            move |msg| {
                let r = tx2
                    .NotifyValueForSubscribedClientAsync(&to_buffer(&msg).map_err(win)?, &c2)
                    .and_then(|op| op.join())
                    .map_err(win)?;
                comm_status(r.Status().map_err(win)?.0, "TX notification")
            },
            move || {
                let _ = client.RemoveMaxNotificationSizeChanged(size_token);
            },
        );
        if s.incoming
            .as_ref()
            .is_none_or(|tx| tx.send(Box::new(end)).is_err())
        {
            drv.close();
        }
        s.clients.insert(id, drv);
    }
    Ok(())
}

/// The device ID can be reused after a quick reconnect. Never look up the
/// pipe after waiting for GetRequestAsync, or a stale write can reach the
/// replacement subscription. Complete the deferral even on queue shutdown.
struct PendingWrite {
    args: GattWriteRequestedEventArgs,
    deferred: Deferral,
    pipe: PipeDriver,
}

impl Drop for PendingWrite {
    fn drop(&mut self) {
        let _ = self.deferred.Complete();
    }
}

fn handle_write(a: &GattWriteRequestedEventArgs) -> windows::core::Result<Vec<u8>> {
    let req = a.GetRequestAsync()?.join()?;
    let value = from_buffer(&req.Value()?)?;
    if req.Option()? == GattWriteOption::WriteWithResponse {
        req.Respond()?;
    }
    Ok(value)
}

impl Peripheral {
    pub(crate) fn new() -> io::Result<Peripheral> {
        check_adapter(true)?;
        Ok(Peripheral {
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
            teardown(a);
        }
        if !on {
            return Ok(());
        }
        let r = GattServiceProvider::CreateAsync(guid(SERVICE_UUID))
            .and_then(|op| op.join())
            .map_err(win)?;
        bluetooth_error(r.Error().map_err(win)?.0)?;
        let provider = r.ServiceProvider().map_err(win)?;
        let svc = provider.Service().map_err(win)?;
        let tx = local_char(
            &svc,
            CHAR_TX_UUID,
            GattCharacteristicProperties::Notify,
            "TX",
        )?;
        let rx = local_char(
            &svc,
            CHAR_RX_UUID,
            GattCharacteristicProperties::WriteWithoutResponse,
            "RX",
        )?;
        let st: Shared = Arc::new(Mutex::new(PState {
            incoming: Some(incoming),
            clients: HashMap::new(),
        }));

        let s2 = st.clone();
        let subs_token = tx
            .SubscribedClientsChanged(&TypedEventHandler::new(
                move |c: Ref<GattLocalCharacteristic>, _: Ref<windows::core::IInspectable>| {
                    sync_clients(&s2, c.ok()?)
                },
            ))
            .map_err(win)?;

        let (wtx, wrx) = std::sync::mpsc::sync_channel::<PendingWrite>(WRITE_REQUEST_DEPTH);
        let subscriptions = st.clone();
        let write_token = rx
            .WriteRequested(&TypedEventHandler::new(
                move |_: Ref<GattLocalCharacteristic>, a: Ref<GattWriteRequestedEventArgs>| {
                    let a = a.ok()?;
                    let id = session_id(&a.Session()?)?;
                    let Some(pipe) = lock(&subscriptions).subscribed(&id) else {
                        return Ok(());
                    };
                    let deferred = a.GetDeferral().inspect_err(|_| pipe.close())?;
                    if let Err(
                        std::sync::mpsc::TrySendError::Full(write)
                        | std::sync::mpsc::TrySendError::Disconnected(write),
                    ) = wtx.try_send(PendingWrite {
                        args: a.clone(),
                        deferred,
                        pipe,
                    }) {
                        write.pipe.close();
                    }
                    Ok(())
                },
            ))
            .map_err(win)?;
        let alive = Arc::new(AtomicBool::new(true));
        let al = alive.clone();
        thread::spawn(move || {
            while al.load(Ordering::SeqCst) {
                match wrx.recv_timeout(Duration::from_millis(500)) {
                    Ok(write) => {
                        if !write.pipe.is_closed()
                            && !handle_write(&write.args).is_ok_and(|data| write.pipe.deliver(data))
                        {
                            // A missing packet breaks the stream. Only this
                            // subscription must reconnect.
                            write.pipe.close();
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        let mut a = Active {
            provider,
            tx,
            rx,
            subs_token,
            write_token,
            advert_token: None,
            alive,
            st,
        };
        match start_advertising(&mut a) {
            Ok(()) => {
                *active = Some(a);
                Ok(())
            }
            Err(e) => {
                teardown(a);
                Err(e)
            }
        }
    }
}

// StartAdvertisingWithParameters is asynchronous. A successful call alone
// does not establish that peers can discover the service UUID.
fn start_advertising(a: &mut Active) -> io::Result<()> {
    let st = a.st.clone();
    let (tx, rx) = channel();
    let token = a
        .provider
        .AdvertisementStatusChanged(&TypedEventHandler::new(
            move |_: Ref<GattServiceProvider>,
                  args: Ref<GattServiceProviderAdvertisementStatusChangedEventArgs>| {
                let args = args.ok()?;
                let status = args.Status()?;
                let _ = tx.send((status, args.Error().map(|e| e.0).unwrap_or(0)));
                if matches!(
                    status,
                    AdvertStatus::Aborted
                        | AdvertStatus::Stopped
                        | AdvertStatus::StartedWithoutAllAdvertisementData
                ) {
                    lock(&st).incoming.take();
                }
                Ok(())
            },
        ))
        .map_err(win)?;
    a.advert_token = Some(token);
    let p = GattServiceProviderAdvertisingParameters::new().map_err(win)?;
    p.SetIsConnectable(true).map_err(win)?;
    p.SetIsDiscoverable(true).map_err(win)?;
    a.provider.StartAdvertisingWithParameters(&p).map_err(win)?;
    let deadline = Instant::now() + WATCH_START_TIMEOUT;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((AdvertStatus::Started, _)) => return Ok(()),
            Ok((AdvertStatus::Created, _)) if Instant::now() < deadline => continue,
            Ok((_, code)) => {
                bluetooth_error(code)?;
                return Err(other(
                    "Bluetooth could not advertise the complete service UUID",
                ));
            }
            Err(_) if a.provider.AdvertisementStatus().map_err(win)? == AdvertStatus::Started => {
                return Ok(());
            }
            Err(_) => return Err(io::ErrorKind::TimedOut.into()),
        }
    }
}

/// Lepas semuanya; galat diabaikan (dipakai juga untuk rollback).
fn teardown(a: Active) {
    a.alive.store(false, Ordering::SeqCst);
    if let Some(token) = a.advert_token {
        let _ = a.provider.RemoveAdvertisementStatusChanged(token);
    }
    let _ = a.provider.StopAdvertising();
    let _ = a.tx.RemoveSubscribedClientsChanged(a.subs_token);
    let _ = a.rx.RemoveWriteRequested(a.write_token);
    let clients = lock(&a.st).stop();
    for d in clients {
        d.close();
    }
}

impl Drop for Peripheral {
    fn drop(&mut self) {
        if let Some(a) = lock(&self.active).take() {
            teardown(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn central_respects_small_pdus_and_confirms_only_supported_writes() {
        assert_eq!(central_payload(23), 20);
        assert_eq!(central_payload(517), 180);
        let send = GattCharacteristicProperties::WriteWithoutResponse;
        let ack = GattCharacteristicProperties::Write;
        assert_eq!(write_mode(send, 0), GattWriteOption::WriteWithoutResponse);
        assert_eq!(write_mode(ack, 8), GattWriteOption::WriteWithResponse);
        assert_eq!(
            write_mode(send | ack, 7),
            GattWriteOption::WriteWithResponse
        );
        assert_eq!(
            write_mode(send | ack, 8),
            GattWriteOption::WriteWithoutResponse
        );
    }

    #[test]
    fn only_a_granted_interval_request_lives_until_disconnect() {
        for status in [
            Ok(RequestStatus::Success),
            Ok(RequestStatus::Unspecified),
            Ok(RequestStatus::AccessDenied),
            Ok(RequestStatus::DeviceNotAvailable),
            Err(windows::core::Error::empty()),
        ] {
            let granted = matches!(status, Ok(RequestStatus::Success));
            let closed = std::cell::Cell::new(0);
            let request = hold_interval_request(status, || closed.set(closed.get() + 1));
            assert_eq!(request.is_some(), granted);
            assert_eq!(closed.get(), i32::from(!granted));
            drop(request);
            assert_eq!(closed.get(), 1);
        }
    }

    #[test]
    fn queued_writes_stay_with_the_subscription_that_received_them() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut state = PState {
            incoming: Some(tx),
            clients: HashMap::new(),
        };
        let (_old, first) = radio_pipe(20);
        state.clients.insert("pc".into(), first);
        let queued = state.subscribed("pc").unwrap();
        state.clients.remove("pc").unwrap().close();
        let (mut next, replacement) = radio_pipe(20);
        state.clients.insert("pc".into(), replacement);
        assert!(!queued.deliver(vec![1]));
        queued.close();
        assert!(next.try_recv().unwrap().is_none());
        assert!(state.subscribed("pc").unwrap().deliver(vec![2]));
        assert_eq!(next.try_recv().unwrap(), Some(vec![2]));
        for pipe in state.stop() {
            pipe.close();
        }
        assert!(state.incoming.is_none());
        assert!(state.subscribed("pc").is_none());
        assert!(next.try_recv().is_err());
    }
}
