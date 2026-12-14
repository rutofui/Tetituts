//! Paket BLE (crate `platform_ble`): `BleTransport` untuk central dan peripheral.
//! Satu layanan GATT dengan dua karakteristik (TX, RX).
//!
//! KONSTRUKTOR BEKU:
//!   `BleCentral::new() -> io::Result<BleCentral>`
//!   `BlePeripheral::new() -> io::Result<BlePeripheral>`
//!   `transport() -> io::Result<Box<dyn tetituts::ports::BleTransport>>`

use std::io;
use std::sync::mpsc::Sender;

use tetituts::ports::{BleCandidate, BleTransport, MessagePipe};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
// Pipa antrean dipakai backend OS; pada OS tanpa backend tidak terpakai.
#[allow(dead_code)]
mod pipe;
#[cfg(target_os = "windows")]
mod windows;

// Antarmuka backend yang diharapkan lib.rs dari tiap modul OS:
//   pub(crate) struct Central;    Send
//     fn new() -> io::Result<Central>
//     fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()>
//     fn connect(&self, id: &str) -> io::Result<Box<dyn MessagePipe>>
//   pub(crate) struct Peripheral; Send
//     fn new() -> io::Result<Peripheral>
//     fn advertise(&self, on: bool, incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()>
#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(target_os = "windows")]
use windows as backend;

/// OS tanpa backend BLE: semua operasi `Unsupported`.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod backend {
    use super::*;

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "BLE is unsupported on this operating system",
        )
    }

    pub(crate) struct Central;
    pub(crate) struct Peripheral;

    impl Central {
        pub(crate) fn new() -> io::Result<Central> {
            Err(unsupported())
        }
        pub(crate) fn browse(&self, _on: bool, _found: Sender<BleCandidate>) -> io::Result<()> {
            Err(unsupported())
        }
        pub(crate) fn connect(&self, _id: &str) -> io::Result<Box<dyn MessagePipe>> {
            Err(unsupported())
        }
    }

    impl Peripheral {
        pub(crate) fn new() -> io::Result<Peripheral> {
            Err(unsupported())
        }
        pub(crate) fn advertise(
            &self,
            _on: bool,
            _incoming: Sender<Box<dyn MessagePipe>>,
        ) -> io::Result<()> {
            Err(unsupported())
        }
    }
}

/// UUID layanan GATT Tetituts (128-bit, huruf kecil, 8-4-4-4-12).
pub const SERVICE_UUID: &str = "cdb18989-71d0-489a-b9a9-688f00c90804";
/// Karakteristik TX (dari sisi peripheral ke central).
pub const CHAR_TX_UUID: &str = "51df36fc-e4a1-430c-bfa9-bcc9e9a56cf3";
/// Karakteristik RX (dari central ke peripheral).
pub const CHAR_RX_UUID: &str = "3d2a50f1-a170-4bd9-a54b-f97417e2b941";

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("BLE: this role cannot {what}"),
    )
}

/// Sisi central: browse dan connect. `advertise` -> `Unsupported`.
pub struct BleCentral {
    inner: backend::Central,
}

/// Sisi peripheral: advertise. `browse` dan `connect` -> `Unsupported`.
pub struct BlePeripheral {
    inner: backend::Peripheral,
}

impl BleCentral {
    /// KONSTRUKTOR BEKU. Membuat manager OS (macOS: memicu dialog izin Bluetooth).
    pub fn new() -> io::Result<BleCentral> {
        Ok(BleCentral {
            inner: backend::Central::new()?,
        })
    }

    /// Status adaptor terakhir yang dilaporkan OS (diagnostik; hanya macOS).
    #[cfg(target_os = "macos")]
    pub fn adapter_state(&self) -> &'static str {
        self.inner.state_name()
    }
}

impl BlePeripheral {
    /// KONSTRUKTOR BEKU. Membuat manager OS (macOS: memicu dialog izin Bluetooth).
    pub fn new() -> io::Result<BlePeripheral> {
        Ok(BlePeripheral {
            inner: backend::Peripheral::new()?,
        })
    }

    /// Status adaptor terakhir yang dilaporkan OS (diagnostik; hanya macOS).
    #[cfg(target_os = "macos")]
    pub fn adapter_state(&self) -> &'static str {
        self.inner.state_name()
    }
}

impl BleTransport for BleCentral {
    fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        self.inner.browse(on, found)
    }
    fn advertise(&self, _on: bool, _incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        Err(unsupported("advertise (central role)"))
    }
    fn connect(&self, candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        self.inner.connect(candidate)
    }
}

impl BleTransport for BlePeripheral {
    fn browse(&self, _on: bool, _found: Sender<BleCandidate>) -> io::Result<()> {
        Err(unsupported("browse (peripheral role)"))
    }
    fn advertise(&self, on: bool, incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        self.inner.advertise(on, incoming)
    }
    fn connect(&self, _candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        Err(unsupported("connect (peripheral role)"))
    }
}

// The engine owns this object on a single transport thread. Construct each
// role there, on first use. A central-only adapter must still be able to pair
// and an unavailable system bus at launch should be retryable.
#[derive(Default)]
struct Combined {
    central: std::cell::OnceCell<BleCentral>,
    peripheral: std::cell::OnceCell<BlePeripheral>,
}

fn role<T>(slot: &std::cell::OnceCell<T>, new: impl FnOnce() -> io::Result<T>) -> io::Result<&T> {
    if let Some(value) = slot.get() {
        return Ok(value);
    }
    let value = new()?;
    Ok(slot.get_or_init(|| value))
}

impl BleTransport for Combined {
    fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        if !on && self.central.get().is_none() {
            return Ok(());
        }
        role(&self.central, BleCentral::new)?.browse(on, found)
    }
    fn advertise(&self, on: bool, incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        if !on && self.peripheral.get().is_none() {
            return Ok(());
        }
        role(&self.peripheral, BlePeripheral::new)?.advertise(on, incoming)
    }
    fn connect(&self, candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        role(&self.central, BleCentral::new)?.connect(candidate)
    }
}

/// No radio access, D-Bus calls or permission dialogs on the UI thread.
pub fn transport() -> io::Result<Box<dyn BleTransport>> {
    if cfg!(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    )) {
        Ok(Box::new(Combined::default()))
    } else {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_lazy_independent_and_retry_failed_initialization() {
        let central = std::cell::OnceCell::new();
        let peripheral = std::cell::OnceCell::<usize>::new();
        assert!(role(&peripheral, || Err(io::ErrorKind::Unsupported.into())).is_err());
        assert_eq!(*role(&central, || Ok(7)).unwrap(), 7);
        assert_eq!(*role(&peripheral, || Ok(11)).unwrap(), 11);
        assert_eq!(
            *role(&central, || panic!("already initialized")).unwrap(),
            7
        );
        let deferred = Combined::default();
        deferred
            .browse(false, std::sync::mpsc::channel().0)
            .unwrap();
        deferred
            .advertise(false, std::sync::mpsc::channel().0)
            .unwrap();
        assert!(deferred.central.get().is_none() && deferred.peripheral.get().is_none());
    }

    fn is_uuid(s: &str) -> bool {
        let parts: Vec<&str> = s.split('-').collect();
        let lens = [8, 4, 4, 4, 12];
        parts.len() == 5
            && parts.iter().zip(lens).all(|(p, n)| {
                p.len() == n
                    && p.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
    }

    #[test]
    fn uuids_are_valid_and_distinct() {
        let all = [SERVICE_UUID, CHAR_TX_UUID, CHAR_RX_UUID];
        assert!(all.iter().all(|u| is_uuid(u)));
        assert!(SERVICE_UUID != CHAR_TX_UUID);
        assert!(SERVICE_UUID != CHAR_RX_UUID);
        assert!(CHAR_TX_UUID != CHAR_RX_UUID);
    }

    // Tes TIDAK membuat CBCentralManager/CBPeripheralManager: tanpa Info.plist, TCC dapat mematikan
    // biner tes atau memunculkan dialog izin Bluetooth. Konstruktor OS diuji manual.

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    #[test]
    fn constructors_are_unsupported_on_this_os() {
        assert_eq!(
            BleCentral::new().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            BlePeripheral::new().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            transport().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn frozen_constructor_signatures() {
        // Gagal kompilasi bila tanda tangan K-8 berubah.
        let _: fn() -> io::Result<BleCentral> = BleCentral::new;
        let _: fn() -> io::Result<BlePeripheral> = BlePeripheral::new;
        let _: fn() -> io::Result<Box<dyn BleTransport>> = transport;
    }
}
