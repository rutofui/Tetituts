//! Perintah pengaturan (K-5): settings_get, settings_set, pick_receive_dir.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `settings`: `Settings` (K-7).
//! - Hasil: `Value` (`Settings`, `{ path, label }` atau batal; diserialisasi WS-40) atau `()`.

use serde_json::Value;
use tetituts::engine::api::{EngineError, Settings};

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn settings_get() -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn settings_set(settings: Settings) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn pick_receive_dir() -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(settings_get().unwrap_err().code, "belum_tersedia");
        assert_eq!(
            settings_set(Settings::default()).unwrap_err().code,
            "belum_tersedia"
        );
        assert_eq!(pick_receive_dir().unwrap_err().code, "belum_tersedia");
    }
}
