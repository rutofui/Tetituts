//! Perintah peer (K-5): peer_connect, peer_disconnect, peer_forget, peer_set_perms, peer_set_options.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `peer`: `hex_arg::PeerArg` (string hex huruf kecil 64 karakter = `DeviceId`; id rusak ditolak di batas IPC); `perms`: `Perms`.

use crate::hex_arg::PeerArg;
use tetituts::engine::api::EngineError;
use tetituts::proto::Perms;

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn peer_connect(peer: PeerArg) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn peer_disconnect(peer: PeerArg) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn peer_forget(peer: PeerArg) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn peer_set_perms(peer: PeerArg, perms: Perms) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn peer_set_options(
    peer: PeerArg,
    auto_connect: bool,
    swap_ctrl_cmd: bool,
) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: PeerArg = crate::hex_arg::HexId([0x11; 32]);

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(peer_connect(P).unwrap_err().code, "belum_tersedia");
        assert_eq!(peer_disconnect(P).unwrap_err().code, "belum_tersedia");
        assert_eq!(peer_forget(P).unwrap_err().code, "belum_tersedia");
        assert_eq!(
            peer_set_perms(P, Perms::default()).unwrap_err().code,
            "belum_tersedia"
        );
        assert_eq!(
            peer_set_options(P, true, false).unwrap_err().code,
            "belum_tersedia"
        );
    }
}
