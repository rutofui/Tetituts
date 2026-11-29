//! Perintah jaringan (K-5): lan_browse, ble_browse, tailscale_probe, diagnose.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `on`: `bool`.
//! - `endpoint` (`diagnose`): `String` berisi host, IP, atau `host:port`, sama dengan
//!   `EngineCommand::Diagnose { endpoint: String }` dan `fixtures/ipc/event_diagnosis.json`
//!   (diagnostik bertahap nama → TCP → TLS butuh teks alamat, bukan `Endpoint`).
//!   Objek `{type, value}` ditolak deserialisasi (lihat tes di `main.rs`).

use tetituts::engine::api::EngineError;

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn lan_browse(on: bool) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn ble_browse(on: bool) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn tailscale_probe() -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn diagnose(endpoint: String) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(lan_browse(true).unwrap_err().code, "belum_tersedia");
        assert_eq!(ble_browse(true).unwrap_err().code, "belum_tersedia");
        assert_eq!(tailscale_probe().unwrap_err().code, "belum_tersedia");
        assert_eq!(
            diagnose("192.0.2.1:24832".into()).unwrap_err().code,
            "belum_tersedia"
        );
    }
}
