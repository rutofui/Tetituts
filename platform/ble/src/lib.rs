//! Paket BLE (crate `platform_ble`): `BleTransport` untuk central dan peripheral.
//! Kerangka WS-01; pengisi: WS-74. Satu layanan GATT dengan dua karakteristik (TX, RX).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01):
//!   `BleCentral::new() -> io::Result<BleCentral>`
//!   `BlePeripheral::new() -> io::Result<BlePeripheral>`
//!   `transport() -> io::Result<Box<dyn tetituts::ports::BleTransport>>`
//! Pengisi: WS-74. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::sync::mpsc::Sender;

use tetituts::ports::{BleCandidate, BleTransport, MessagePipe};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

/// UUID layanan GATT Tetituts (128-bit, huruf kecil, 8-4-4-4-12).
pub const SERVICE_UUID: &str = "cdb18989-71d0-489a-b9a9-688f00c90804";
/// Karakteristik TX (dari sisi peripheral ke central).
pub const CHAR_TX_UUID: &str = "51df36fc-e4a1-430c-bfa9-bcc9e9a56cf3";
/// Karakteristik RX (dari central ke peripheral).
pub const CHAR_RX_UUID: &str = "3d2a50f1-a170-4bd9-a54b-f97417e2b941";

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("ble: {what}: belum diimplementasikan (kerangka WS-01)"),
    )
}

/// Sisi central: browse dan connect. `advertise` -> `Unsupported`.
pub struct BleCentral {
    _private: (),
}

/// Sisi peripheral: advertise. `browse` dan `connect` -> `Unsupported`.
pub struct BlePeripheral {
    _private: (),
}

impl BleCentral {
    /// KONSTRUKTOR BEKU (K-8, WS-01). Pengisi: WS-74.
    pub fn new() -> io::Result<BleCentral> {
        Err(unsupported("central"))
    }

    #[cfg(test)]
    fn skeleton() -> BleCentral {
        BleCentral { _private: () }
    }
}

impl BlePeripheral {
    /// KONSTRUKTOR BEKU (K-8, WS-01). Pengisi: WS-74.
    pub fn new() -> io::Result<BlePeripheral> {
        Err(unsupported("peripheral"))
    }

    #[cfg(test)]
    fn skeleton() -> BlePeripheral {
        BlePeripheral { _private: () }
    }
}

impl BleTransport for BleCentral {
    fn browse(&self, _on: bool, _found: Sender<BleCandidate>) -> io::Result<()> {
        Err(unsupported("browse"))
    }
    fn advertise(&self, _on: bool, _incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        Err(unsupported("advertise (central tidak mengiklankan)"))
    }
    fn connect(&self, _candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        Err(unsupported("connect"))
    }
}

impl BleTransport for BlePeripheral {
    fn browse(&self, _on: bool, _found: Sender<BleCandidate>) -> io::Result<()> {
        Err(unsupported("browse (peripheral tidak memindai)"))
    }
    fn advertise(&self, _on: bool, _incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        Err(unsupported("advertise"))
    }
    fn connect(&self, _candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        Err(unsupported("connect (peripheral tidak menyambung)"))
    }
}

/// Gabungan: browse/connect ke central, advertise ke peripheral.
struct Combined {
    central: BleCentral,
    peripheral: BlePeripheral,
}

impl BleTransport for Combined {
    fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        self.central.browse(on, found)
    }
    fn advertise(&self, on: bool, incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        self.peripheral.advertise(on, incoming)
    }
    fn connect(&self, candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        self.central.connect(candidate)
    }
}

/// KONSTRUKTOR BEKU (K-8, WS-01). Pengisi: WS-74. Dipakai desktop untuk `Adapters::ble`.
pub fn transport() -> io::Result<Box<dyn BleTransport>> {
    Ok(Box::new(Combined {
        central: BleCentral::new()?,
        peripheral: BlePeripheral::new()?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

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
    fn constructors_are_unsupported_in_skeleton() {
        assert_eq!(
            BleCentral::new().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            BlePeripheral::new().err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        let e = transport().err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
        assert!(e
            .to_string()
            .contains("belum diimplementasikan (kerangka WS-01)"));
    }

    #[test]
    fn uuids_are_valid_and_distinct() {
        let all = [SERVICE_UUID, CHAR_TX_UUID, CHAR_RX_UUID];
        assert!(all.iter().all(|u| is_uuid(u)));
        assert!(SERVICE_UUID != CHAR_TX_UUID);
        assert!(SERVICE_UUID != CHAR_RX_UUID);
        assert!(CHAR_TX_UUID != CHAR_RX_UUID);
    }

    #[test]
    fn trait_objects_and_role_split() {
        let c: Box<dyn BleTransport> = Box::new(BleCentral::skeleton());
        let p: Box<dyn BleTransport> = Box::new(BlePeripheral::skeleton());
        let (tx, _rx) = channel();
        let (itx, _irx) = channel();
        assert_eq!(
            c.advertise(true, itx.clone()).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            c.browse(true, tx.clone()).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            p.browse(true, tx).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            p.advertise(true, itx).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            p.connect("x").err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        let both = Combined {
            central: BleCentral::skeleton(),
            peripheral: BlePeripheral::skeleton(),
        };
        assert_eq!(
            both.connect("x").err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
