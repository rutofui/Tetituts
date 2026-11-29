//! Perintah berbagi (K-5): clipboard_send, clipboard_pause, files_send, transfer_answer, transfer_resolve, transfer_cancel.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `peer`: `hex_arg::PeerArg` (hex 64 karakter = `DeviceId`); `offer`: `hex_arg::OfferArg` (hex 32 karakter = `OfferId`); id rusak ditolak di batas IPC; `paths`: `Vec<String>`; `actions`: `Vec<ResolveAction>`.
//! - Hasil `files_send`: `Value` (`{ offer }`).

use crate::hex_arg::{OfferArg, PeerArg};
use serde_json::Value;
use tetituts::engine::api::{EngineError, ResolveAction};

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn clipboard_send(peer: PeerArg) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn clipboard_pause(on: bool) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn files_send(peer: PeerArg, paths: Vec<String>) -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn transfer_answer(offer: OfferArg, accept: bool) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn transfer_resolve(offer: OfferArg, actions: Vec<ResolveAction>) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn transfer_cancel(offer: OfferArg) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: PeerArg = crate::hex_arg::HexId([0x11; 32]);
    const O: OfferArg = crate::hex_arg::HexId([0x22; 16]);

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(clipboard_send(P).unwrap_err().code, "belum_tersedia");
        assert_eq!(clipboard_pause(true).unwrap_err().code, "belum_tersedia");
        assert_eq!(
            files_send(P, Vec::new()).unwrap_err().code,
            "belum_tersedia"
        );
        assert_eq!(transfer_answer(O, true).unwrap_err().code, "belum_tersedia");
        assert_eq!(
            transfer_resolve(O, Vec::new()).unwrap_err().code,
            "belum_tersedia"
        );
        assert_eq!(transfer_cancel(O).unwrap_err().code, "belum_tersedia");
    }
}
