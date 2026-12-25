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
use tetituts::engine::api::{EngineCommand, EngineError, FileOptions, PeerEdit, SettingEdit};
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
    before: Perms,
) -> Result<(), EngineError> {
    rt.done(EngineCommand::EditPeer {
        peer: peer.device_id(),
        edit: PeerEdit::Permissions(SettingEdit {
            before,
            after: perms,
        }),
    })
}

#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ReviewedOptions {
    Connection {
        auto_connect: bool,
        swap_ctrl_cmd: bool,
    },
    Files {
        files: FileOptions,
    },
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn peer_set_options(
    rt: tauri::State<'_, Rt>,
    peer: PeerArg,
    auto_connect: Option<bool>,
    swap_ctrl_cmd: Option<bool>,
    files: Option<FileOptions>,
    before: ReviewedOptions,
) -> Result<(), EngineError> {
    let edit = match (before, auto_connect, swap_ctrl_cmd, files) {
        (
            ReviewedOptions::Connection {
                auto_connect: auto,
                swap_ctrl_cmd: swap,
            },
            Some(auto_connect),
            Some(swap_ctrl_cmd),
            None,
        ) => PeerEdit::Connection {
            auto_connect: SettingEdit {
                before: auto,
                after: auto_connect,
            },
            swap_ctrl_cmd: SettingEdit {
                before: swap,
                after: swap_ctrl_cmd,
            },
        },
        (ReviewedOptions::Files { files: before }, None, None, Some(after)) => {
            PeerEdit::Files(SettingEdit { before, after })
        }
        _ => return Err(crate::ipc::invalid("Choose one group of options.")),
    };
    rt.done(EngineCommand::EditPeer {
        peer: peer.device_id(),
        edit,
    })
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
        let previous = Perms {
            control: true,
            ..Perms::default()
        };
        peer_set_perms(h.rt(), P, Perms::default(), previous).unwrap();
        let reviewed = ReviewedOptions::Connection {
            auto_connect: false,
            swap_ctrl_cmd: false,
        };
        peer_set_options(h.rt(), P, Some(true), Some(false), None, reviewed).unwrap();
        let reviewed = ReviewedOptions::Files {
            files: FileOptions::default(),
        };
        let files = FileOptions {
            allow_drop: true,
            ..FileOptions::default()
        };
        peer_set_options(h.rt(), P, None, None, Some(files), reviewed).unwrap();
        let id = [0x11; 32];
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::Connect { peer: id },
                EngineCommand::Disconnect { peer: id },
                EngineCommand::Forget { peer: id },
                EngineCommand::EditPeer {
                    peer: id,
                    edit: PeerEdit::Permissions(SettingEdit {
                        before: previous,
                        after: Perms::default()
                    })
                },
                EngineCommand::EditPeer {
                    peer: id,
                    edit: PeerEdit::Connection {
                        auto_connect: SettingEdit {
                            before: false,
                            after: true
                        },
                        swap_ctrl_cmd: SettingEdit {
                            before: false,
                            after: false
                        }
                    }
                },
                EngineCommand::EditPeer {
                    peer: id,
                    edit: PeerEdit::Files(SettingEdit {
                        before: FileOptions::default(),
                        after: files
                    })
                },
            ]
        );
    }

    #[test]
    fn reviewed_options_reject_incomplete_and_mixed_groups() {
        use serde_json::{from_value, json};
        for invalid in [
            json!({}),
            json!({"auto_connect": false}),
            json!({"auto_connect": false, "swap_ctrl_cmd": true, "files": {}}),
        ] {
            assert!(from_value::<ReviewedOptions>(invalid).is_err());
        }
        let h = Harness::new();
        let reviewed = from_value(json!({"auto_connect": false, "swap_ctrl_cmd": true})).unwrap();
        let files = Some(FileOptions::default());
        assert!(peer_set_options(h.rt(), P, None, None, files, reviewed).is_err());
        let reviewed = from_value(json!({"files": files})).unwrap();
        assert!(peer_set_options(h.rt(), P, Some(true), Some(false), None, reviewed).is_err());
        assert!(h.sent().is_empty());
    }

    #[test]
    fn engine_error_codes_pass_through() {
        let h = Harness::with_reply(|_| {
            Err(EngineError::new(
                "bukan_pengendali",
                "This computer is not set to control other computers.",
            ))
        });
        assert_eq!(
            peer_connect(h.rt(), P).unwrap_err().code,
            "bukan_pengendali"
        );
    }
}
