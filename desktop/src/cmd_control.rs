//! Perintah kendali (K-5): focus_set, take_over, broadcast_start, broadcast_stop.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `target`: `FocusTarget` (`{type:"local"}` | `{type:"peer", peer}`); `members`: `Vec<BroadcastMember>` (`{ peer, monitor }`); `mode`: `BroadcastModeView` (`keyboard|pointer|both`).

use tetituts::engine::api::{BroadcastMember, BroadcastModeView, EngineError};
use tetituts::proto::FocusTarget;

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn focus_set(target: FocusTarget) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn take_over() -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn broadcast_start(
    members: Vec<BroadcastMember>,
    mode: BroadcastModeView,
) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn broadcast_stop() -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(
            focus_set(FocusTarget::Local).unwrap_err().code,
            "belum_tersedia"
        );
        assert_eq!(take_over().unwrap_err().code, "belum_tersedia");
        assert_eq!(
            broadcast_start(Vec::new(), BroadcastModeView::Both)
                .unwrap_err()
                .code,
            "belum_tersedia"
        );
        assert_eq!(broadcast_stop().unwrap_err().code, "belum_tersedia");
    }
}
