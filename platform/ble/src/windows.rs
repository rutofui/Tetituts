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
//!   -> karakteristik TX (CCCD Notify + `ValueChanged`) dan RX (`WriteWithoutResponse`). mtu =
//!   `GattSession::MaxPduSize - 3` (diperbarui lewat `MaxPduSizeChanged`). `MaintainConnection`
//!   dinyalakan. Tenggat `CONNECT_TIMEOUT` lewat benang pembantu.
//! - Peripheral: `GattServiceProvider` + dua karakteristik lokal (TX notify, RX
//!   write-without-response), `StartAdvertisingWithParameters(connectable, discoverable)`. Satu
//!   pipa PER klien berlangganan (`SubscribedClientsChanged`); RX write dirutekan menurut id sesi
//!   klien; notifikasi lewat `NotifyValueForSubscribedClientAsync`. Windows tidak mengiklankan
//!   nama lokal lewat API ini (memakai nama perangkat) dan tidak punya API memutus klien: pipa
//!   yang di-drop menghentikan pengiriman, tautan putus saat klien sendiri memutus.
//! - Semua `.join()` (blocking, pengganti `.get()` pada windows-future 0.3) di benang pekerja atau benang pembantu. Satu-satunya pengecualian:
//!   callback `WriteRequested` hanya mengambil `Deferral` lalu menyerahkan ke benang pekerja.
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
        let mtu = payload_from_pdu(session.MaxPduSize().map_err(win)?);
        let (end, drv) = radio_pipe(mtu);

        let d = drv.clone();
        let mtu_token = session
            .MaxPduSizeChanged(&TypedEventHandler::new(
                move |s: Ref<GattSession>, _: Ref<windows::core::IInspectable>| {
                    if let Ok(s) = s.ok() {
                        d.set_mtu(payload_from_pdu(s.MaxPduSize()?));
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

        let rx2 = rx.clone();
        let dev2 = dev.clone();
        spawn_drain(
            drv,
            move |msg| {
                let st = rx2
                    .WriteValueWithOptionAsync(
                        &to_buffer(&msg).map_err(win)?,
                        GattWriteOption::WriteWithoutResponse,
                    )
                    .and_then(|op| op.join())
                    .map_err(win)?;
                comm_status(st.0, "RX write")
            },
            move || {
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

/// Tulis RX dari klien -> pipa klien itu. Dipanggil di benang pekerja (boleh blocking).
fn handle_write(st: &Shared, a: &GattWriteRequestedEventArgs) -> windows::core::Result<()> {
    let req = a.GetRequestAsync()?.join()?;
    let value = from_buffer(&req.Value()?)?;
    if req.Option()? == GattWriteOption::WriteWithResponse {
        req.Respond()?;
    }
    let id = session_id(&a.Session()?)?;
    let drv = lock(st).clients.get(&id).cloned();
    if let Some(d) = drv {
        if !d.deliver(value) {
            // Aliran rusak bila pesan dibuang: tutup pipa klien ini.
            d.close();
        }
    }
    Ok(())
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

        // Callback hanya mengambil Deferral; `.join()` dan Respond dikerjakan benang pekerja.
        let (wtx, wrx) = std::sync::mpsc::sync_channel::<(GattWriteRequestedEventArgs, Deferral)>(
            WRITE_REQUEST_DEPTH,
        );
        let overflow = st.clone();
        let write_token = rx
            .WriteRequested(&TypedEventHandler::new(
                move |_: Ref<GattLocalCharacteristic>, a: Ref<GattWriteRequestedEventArgs>| {
                    let a = a.ok()?;
                    let d = a.GetDeferral()?;
                    if let Err(e) = wtx.try_send((a.clone(), d)) {
                        let (_, deferred) = match e {
                            std::sync::mpsc::TrySendError::Full(v)
                            | std::sync::mpsc::TrySendError::Disconnected(v) => v,
                        };
                        let _ = deferred.Complete();
                        let id = session_id(&a.Session()?)?;
                        let client = lock(&overflow).clients.get(&id).cloned();
                        if let Some(drv) = client {
                            drv.close();
                        }
                    }
                    Ok(())
                },
            ))
            .map_err(win)?;
        let alive = Arc::new(AtomicBool::new(true));
        let (s3, al) = (st.clone(), alive.clone());
        thread::spawn(move || {
            while al.load(Ordering::SeqCst) {
                match wrx.recv_timeout(Duration::from_millis(500)) {
                    Ok((a, d)) => {
                        let _ = handle_write(&s3, &a);
                        let _ = d.Complete();
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            for (_, pending) in wrx.try_iter() {
                let _ = pending.Complete();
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
    let clients: Vec<PipeDriver> = lock(&a.st).clients.drain().map(|(_, d)| d).collect();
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
