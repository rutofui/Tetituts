//! Perintah pairing (K-5): pairing_open, pairing_close, pair_with, pairing_confirm.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `endpoint`: `Endpoint` (`{type:"ip"|"ble", value}`); `attempt`: `u64` (penghitung, angka JSON); `perms`: `Perms`.
//! - Hasil `pair_with`: `Value` (`{ attempt }`).

use serde_json::Value;
use tetituts::engine::api::{Endpoint, EngineError};
use tetituts::proto::Perms;

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn pairing_open() -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn pairing_close() -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn pair_with(endpoint: Endpoint) -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn pairing_confirm(
    attempt: u64,
    accept: bool,
    perms: Perms,
    make_controller: bool,
) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(pairing_open().unwrap_err().code, "belum_tersedia");
        assert_eq!(pairing_close().unwrap_err().code, "belum_tersedia");
        assert_eq!(
            pair_with(Endpoint::Ip("192.0.2.1".into()))
                .unwrap_err()
                .code,
            "belum_tersedia"
        );
        assert_eq!(
            pairing_confirm(1, true, Perms::default(), false)
                .unwrap_err()
                .code,
            "belum_tersedia"
        );
    }
}
