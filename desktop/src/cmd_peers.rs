//! Perintah peer: peer_connect, peer_disconnect, peer_forget, peer_set_perms, peer_set_options.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `peer`: `hex_arg::PeerArg` (string hex huruf kecil 64 karakter = `DeviceId`; id rusak ditolak di batas IPC); `perms`: `Perms`.
//! - Kode galat dari engine (mis. `bukan_pengendali`, `peer_tidak_dikenal`) diteruskan apa adanya.

use crate::app_rt::Rt;
use crate::hex_arg::PeerArg;
use tetituts::engine::api::{EngineCommand, EngineError};
use tetituts::proto::Perms;

#[tauri::command(async, rename_all = "snake_case")]
pub fn peer_connect(rt: tauri::State<'_, Rt>, peer: PeerArg) -> Result<(), EngineError> {
    rt.done(EngineCommand::Connect {
        peer: peer.device_id(),
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn peer_disconnect(rt: tauri::State<'_, Rt>, peer: PeerArg) -> Result<(), EngineError> {
    rt.done(EngineCommand::Disconnect {
        peer: peer.device_id(),
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn peer_forget(rt: tauri::State<'_, Rt>, peer: PeerArg) -> Result<(), EngineError> {
    rt.done(EngineCommand::Forget {
        peer: peer.device_id(),
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn peer_set_perms(
    rt: tauri::State<'_, Rt>,
    peer: PeerArg,
    perms: Perms,
) -> Result<(), EngineError> {
    rt.done(EngineCommand::SetPerms {
        peer: peer.device_id(),
        perms,
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn peer_set_options(
    rt: tauri::State<'_, Rt>,
    peer: PeerArg,
    auto_connect: Option<bool>,
    swap_ctrl_cmd: Option<bool>,
    files: Option<tetituts::engine::api::FileOptions>,
) -> Result<(), EngineError> {
    let peer = peer.device_id();
    let cmd = match (auto_connect, swap_ctrl_cmd, files) {
        (Some(auto_connect), Some(swap_ctrl_cmd), None) => EngineCommand::SetPeerOptions {
            peer,
            auto_connect,
            swap_ctrl_cmd,
        },
        (None, None, Some(files)) => EngineCommand::SetFileOptions { peer, files },
        _ => return Err(crate::ipc::invalid("Choose one group of device options.")),
    };
    rt.done(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;

    const P: PeerArg = crate::hex_arg::HexId([0x11; 32]);

    #[test]
    fn every_command_maps_to_its_engine_command() {
        let h = Harness::new();
        peer_connect(h.rt(), P).unwrap();
        peer_disconnect(h.rt(), P).unwrap();
        peer_forget(h.rt(), P).unwrap();
        peer_set_perms(h.rt(), P, Perms::default()).unwrap();
        peer_set_options(h.rt(), P, Some(true), Some(false), None).unwrap();
        let id = [0x11; 32];
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::Connect { peer: id },
                EngineCommand::Disconnect { peer: id },
                EngineCommand::Forget { peer: id },
                EngineCommand::SetPerms {
                    peer: id,
                    perms: Perms::default()
                },
                EngineCommand::SetPeerOptions {
                    peer: id,
                    auto_connect: true,
                    swap_ctrl_cmd: false
                },
            ]
        );
    }

    #[test]
    fn engine_error_codes_pass_through() {
        let h = Harness::with_reply(|_| {
            Err(EngineError::new(
                "bukan_pengendali",
                "This device is not a controller.",
            ))
        });
        assert_eq!(
            peer_connect(h.rt(), P).unwrap_err().code,
            "bukan_pengendali"
        );
    }
}
