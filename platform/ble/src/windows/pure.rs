//! Logika murni backend Windows (tanpa WinRT, hanya std): parsing UUID/alamat, pemetaan kode
//! status/galat WinRT ke `io::Error`, hitungan mtu. Dipisah agar dapat diuji di host mana pun.

use std::io;

/// UUID 8-4-4-4-12 (huruf besar/kecil, boleh berkurung kurawal) -> nilai 128-bit.
pub(super) fn parse_uuid(s: &str) -> Option<u128> {
    let s = s
        .strip_prefix('{')
        .and_then(|x| x.strip_suffix('}'))
        .unwrap_or(s);
    let parts: Vec<&str> = s.split('-').collect();
    let lens = [8, 4, 4, 4, 12];
    if parts.len() != 5 || parts.iter().zip(lens).any(|(p, n)| p.len() != n) {
        return None;
    }
    u128::from_str_radix(&parts.concat(), 16).ok()
}

/// Alamat Bluetooth (48-bit) -> 12 digit heks huruf besar; id kandidat Windows.
pub(super) fn format_addr(a: u64) -> String {
    format!("{:012X}", a & 0xFFFF_FFFF_FFFF)
}

/// Kebalikan `format_addr`; juga menerima bentuk `AA:BB:CC:DD:EE:FF`.
pub(super) fn parse_addr(id: &str) -> io::Result<u64> {
    let bad = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("BLE: unknown candidate ID {id:?}"),
        )
    };
    let hex: String = if id.contains(':') {
        let parts: Vec<&str> = id.split(':').collect();
        if parts.len() != 6 || parts.iter().any(|p| p.len() != 2) {
            return Err(bad());
        }
        parts.concat()
    } else {
        id.to_string()
    };
    if hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    u64::from_str_radix(&hex, 16).map_err(|_| bad())
}

/// `BluetoothError` (nilai mentah WinRT) -> `Ok` bila Success, selain itu galat yang jelas.
pub(super) fn bluetooth_error(code: i32) -> io::Result<()> {
    use io::ErrorKind::*;
    let (kind, text) = match code {
        0 => return Ok(()),
        1 => (
            NotConnected,
            "Bluetooth is off or the adapter is unavailable. Turn on Bluetooth.",
        ),
        2 => (
            ResourceBusy,
            "Bluetooth is busy. Wait a moment and try again.",
        ),
        3 => (NotConnected, "The device is not connected"),
        5 => (PermissionDenied, "Bluetooth is disabled by system policy"),
        6 | 9 => (Unsupported, "The adapter does not support this operation"),
        7 => (
            PermissionDenied,
            "Bluetooth is off or permission was denied. Check Settings > Privacy > Bluetooth.",
        ),
        8 => (
            PermissionDenied,
            "Bluetooth permission has not been granted",
        ),
        _ => (Other, "Unknown Bluetooth error"),
    };
    Err(io::Error::new(kind, format!("ble: {text} (code {code})")))
}

/// `GattCommunicationStatus` (nilai mentah) -> `Ok` bila Success.
pub(super) fn comm_status(code: i32, what: &str) -> io::Result<()> {
    use io::ErrorKind::*;
    let (kind, text) = match code {
        0 => return Ok(()),
        1 => (NotConnected, "The device is unreachable"),
        2 => (Other, "GATT protocol error"),
        3 => (PermissionDenied, "Access denied"),
        _ => (Other, "Unknown GATT status"),
    };
    Err(io::Error::new(
        kind,
        format!("ble: {what}: {text} (code {code})"),
    ))
}

/// HRESULT mentah + pesan -> `io::Error`.
pub(super) fn hresult_error(code: i32, msg: &str) -> io::Error {
    use io::ErrorKind::*;
    let kind = match code as u32 {
        0x8007_0005 => PermissionDenied, // E_ACCESSDENIED
        0x8007_0490 => NotFound,         // ERROR_NOT_FOUND
        0x8007_05B4 => TimedOut,         // ERROR_TIMEOUT
        0x8007_048F => NotConnected,     // ERROR_DEVICE_NOT_CONNECTED
        0x8000_4001 => Unsupported,      // E_NOTIMPL
        _ => Other,
    };
    let text = if kind == PermissionDenied {
        format!("Bluetooth access was denied. Check Settings > Privacy > Bluetooth ({msg})")
    } else {
        msg.to_string()
    };
    io::Error::new(kind, format!("ble: {text} (HRESULT 0x{:08X})", code as u32))
}

/// Payload per pesan dari MTU ATT (`MaxPduSize`): `MTU - 3`; 0/terlalu kecil -> 20.
pub(super) fn payload_from_pdu(pdu: u16) -> usize {
    if pdu > 3 {
        usize::from(pdu) - 3
    } else {
        20
    }
}

/// Payload dari `MaxNotificationSize` (sudah net); 0 -> 20.
pub(super) fn payload_from_notification(n: u16) -> usize {
    if n == 0 {
        20
    } else {
        usize::from(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind as K;

    #[test]
    fn uuid_parse() {
        assert_eq!(
            parse_uuid("cdb18989-71d0-489a-b9a9-688f00c90804"),
            Some(0xcdb18989_71d0_489a_b9a9_688f00c90804)
        );
        assert_eq!(
            parse_uuid("{CDB18989-71D0-489A-B9A9-688F00C90804}"),
            parse_uuid("cdb18989-71d0-489a-b9a9-688f00c90804")
        );
        for bad in [
            "",
            "cdb18989",
            "cdb18989-71d0-489a-b9a9-688f00c9080",
            "zdb18989-71d0-489a-b9a9-688f00c90804",
            "cdb1898971d0489ab9a9688f00c90804",
        ] {
            assert_eq!(parse_uuid(bad), None, "{bad}");
        }
    }

    #[test]
    fn addr_roundtrip_and_validation() {
        assert_eq!(format_addr(0xAABBCCDDEEFF), "AABBCCDDEEFF");
        assert_eq!(format_addr(0x1), "000000000001");
        assert_eq!(parse_addr("aabbccddeeff").unwrap(), 0xAABBCCDDEEFF);
        assert_eq!(parse_addr("AA:BB:CC:DD:EE:FF").unwrap(), 0xAABBCCDDEEFF);
        assert_eq!(
            parse_addr(&format_addr(0x0123456789AB)).unwrap(),
            0x0123456789AB
        );
        for bad in [
            "",
            "AABBCCDDEE",
            "AABBCCDDEEFFAA",
            "AA:BB:CC:DD:EE",
            "A:BB:CC:DD:EE:FF",
            "GGBBCCDDEEFF",
            "/org/bluez/hci0",
        ] {
            assert_eq!(
                parse_addr(bad).unwrap_err().kind(),
                K::InvalidInput,
                "{bad}"
            );
        }
    }

    #[test]
    fn bluetooth_error_maps_status() {
        assert!(bluetooth_error(0).is_ok());
        assert!(bluetooth_error(1)
            .unwrap_err()
            .to_string()
            .contains("Bluetooth is off"));
        assert_eq!(bluetooth_error(1).unwrap_err().kind(), K::NotConnected);
        assert_eq!(bluetooth_error(7).unwrap_err().kind(), K::PermissionDenied);
        assert_eq!(bluetooth_error(6).unwrap_err().kind(), K::Unsupported);
        assert_eq!(bluetooth_error(99).unwrap_err().kind(), K::Other);
    }

    #[test]
    fn comm_status_and_hresult() {
        assert!(comm_status(0, "x").is_ok());
        assert_eq!(comm_status(1, "x").unwrap_err().kind(), K::NotConnected);
        assert_eq!(comm_status(3, "x").unwrap_err().kind(), K::PermissionDenied);
        assert_eq!(
            hresult_error(0x8007_0005u32 as i32, "m").kind(),
            K::PermissionDenied
        );
        assert_eq!(
            hresult_error(0x8007_05B4u32 as i32, "m").kind(),
            K::TimedOut
        );
        assert_eq!(hresult_error(-1, "m").kind(), K::Other);
        assert!(hresult_error(0x8007_0005u32 as i32, "m")
            .to_string()
            .contains("0x80070005"));
    }

    #[test]
    fn payload_sizes() {
        assert_eq!(payload_from_pdu(247), 244);
        assert_eq!(payload_from_pdu(23), 20);
        assert_eq!(payload_from_pdu(0), 20);
        assert_eq!(payload_from_notification(0), 20);
        assert_eq!(payload_from_notification(512), 512);
    }
}
