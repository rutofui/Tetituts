//! Perintah berbagi: clipboard_send, clipboard_pause, files_send, transfer_answer, transfer_resolve, transfer_cancel.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `peer`: `hex_arg::PeerArg` (hex 64 karakter = `DeviceId`); `offer`: `hex_arg::OfferArg` (hex 32 karakter = `OfferId`); id rusak ditolak di batas IPC.
//! - `paths`: 1..=10000 jalur absolut (<= 4096 karakter, tanpa `..`/NUL); `actions`: <= 10000 `ResolveAction`
//!   (`entry` jalur relatif tanpa `..`/NUL; nama `rename` satu komponen tanpa pemisah/`.`/`..`/NUL, <= 255).
//! - Hasil `files_send`: `Reply::Offer` -> `{ offer: "<32 hex>" }`.
//! - Engine produksi selalu memasang kait berbagi (TIKET T1), jadi `runtime::build`
//!   menyalakan `Rt::sharing`. Penjaga `belum_tersedia` (Notice, tanpa memanggil engine) tetap
//!   ada untuk `Rt` tanpa kait (runtime uji `Harness::without_sharing`).

use crate::app_rt::Rt;
use crate::cmd_state::{check_abs_path, done, invalid, unexpected};
use crate::hex_arg::{OfferArg, PeerArg};
use serde_json::{json, Value};
use std::path::PathBuf;
use tetituts::engine::api::{
    codes, hexid, EngineCommand, EngineError, EntryAction, Reply, ResolveAction,
};

const MAX_PATHS: usize = 10_000;
const MAX_ACTIONS: usize = 10_000;
const NOT_INSTALLED: &str = "Berbagi clipboard/berkas belum tersedia di versi ini.";

/// Penjaga keenam perintah berbagi: tanpa kait WS-31, Notice + `belum_tersedia`.
pub(crate) fn require_sharing(rt: &Rt) -> Result<(), EngineError> {
    if rt.sharing {
        return Ok(());
    }
    rt.notice(codes::NOT_AVAILABLE, NOT_INSTALLED);
    Err(EngineError::new(codes::NOT_AVAILABLE, NOT_INSTALLED))
}

/// Membuka pemilih berkas saja. Pengiriman menunggu konfirmasi terpisah di UI.
#[tauri::command(async)]
pub fn pick_send_files<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
) -> Result<Vec<String>, EngineError> {
    use tauri_plugin_dialog::DialogExt;
    window
        .dialog()
        .file()
        .set_parent(&window)
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|file| {
            let path = file
                .into_path()
                .map_err(|e| invalid(format!("Jalur berkas tidak sah: {e}")))?;
            path.into_os_string()
                .into_string()
                .map_err(|_| invalid("Nama berkas bukan UTF-8"))
        })
        .collect()
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn clipboard_send(rt: tauri::State<'_, Rt>, peer: PeerArg) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    done(
        &rt,
        EngineCommand::ClipboardSend {
            peer: peer.device_id(),
        },
    )
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn clipboard_pause(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    done(&rt, EngineCommand::ClipboardPause(on))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn files_send(
    rt: tauri::State<'_, Rt>,
    peer: PeerArg,
    paths: Vec<String>,
) -> Result<Value, EngineError> {
    require_sharing(&rt)?;
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return Err(invalid(format!("paths: harus 1..={MAX_PATHS} jalur")));
    }
    for p in &paths {
        check_abs_path("paths", p)?;
    }
    let cmd = EngineCommand::SendFiles {
        peer: peer.device_id(),
        paths: paths.into_iter().map(PathBuf::from).collect(),
    };
    match rt.call(cmd)? {
        Reply::Offer { offer } => Ok(json!({ "offer": hexid::encode(&offer) })),
        _ => Err(unexpected()),
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn transfer_answer(
    rt: tauri::State<'_, Rt>,
    offer: OfferArg,
    accept: bool,
) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    done(
        &rt,
        EngineCommand::AnswerTransfer {
            offer: offer.offer_id(),
            accept,
        },
    )
}

fn check_entry(entry: &str) -> Result<(), EngineError> {
    let bad = entry.is_empty()
        || entry.len() > 4096
        || entry.contains('\0')
        || entry.split(['/', '\\']).any(|c| c == "..");
    if bad {
        return Err(invalid(
            "actions.entry: kosong, terlalu panjang, atau memuat '..'/NUL",
        ));
    }
    Ok(())
}

fn check_rename(name: &str) -> Result<(), EngineError> {
    let bad = name.is_empty()
        || name.len() > 255
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\0']);
    if bad {
        return Err(invalid(
            "actions.name: harus satu nama berkas tanpa pemisah jalur, '.', '..', atau NUL",
        ));
    }
    Ok(())
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn transfer_resolve(
    rt: tauri::State<'_, Rt>,
    offer: OfferArg,
    actions: Vec<ResolveAction>,
) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    if actions.len() > MAX_ACTIONS {
        return Err(invalid(format!("actions: maksimum {MAX_ACTIONS}")));
    }
    for a in &actions {
        check_entry(&a.entry)?;
        if let EntryAction::Rename(name) = &a.action {
            check_rename(name)?;
        }
    }
    done(
        &rt,
        EngineCommand::ResolveTransfer {
            offer: offer.offer_id(),
            actions: actions.into_iter().map(ResolveAction::into_pair).collect(),
        },
    )
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn transfer_cancel(rt: tauri::State<'_, Rt>, offer: OfferArg) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    done(
        &rt,
        EngineCommand::CancelTransfer {
            offer: offer.offer_id(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd_state::testkit::Harness;

    const P: PeerArg = crate::hex_arg::HexId([0x11; 32]);
    const O: OfferArg = crate::hex_arg::HexId([0x22; 16]);

    fn abs(p: &str) -> String {
        if cfg!(windows) {
            format!("C:{}", p.replace('/', "\\"))
        } else {
            p.to_string()
        }
    }

    #[test]
    fn simple_commands_are_forwarded() {
        let h = Harness::new();
        clipboard_send(h.rt(), P).unwrap();
        clipboard_pause(h.rt(), true).unwrap();
        transfer_answer(h.rt(), O, false).unwrap();
        transfer_cancel(h.rt(), O).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::ClipboardSend { peer: [0x11; 32] },
                EngineCommand::ClipboardPause(true),
                EngineCommand::AnswerTransfer {
                    offer: [0x22; 16],
                    accept: false
                },
                EngineCommand::CancelTransfer { offer: [0x22; 16] },
            ]
        );
    }

    #[test]
    fn without_sharing_hooks_every_command_notices_and_never_reaches_engine() {
        let h = Harness::without_sharing();
        let results = [
            clipboard_send(h.rt(), P),
            clipboard_pause(h.rt(), true),
            files_send(h.rt(), P, vec![abs("/tmp/a")]).map(|_| ()),
            transfer_answer(h.rt(), O, true),
            transfer_resolve(h.rt(), O, Vec::new()),
            transfer_cancel(h.rt(), O),
        ];
        for r in results {
            assert_eq!(r.unwrap_err().code, "belum_tersedia");
        }
        let events = h.events.lock().unwrap().clone();
        assert_eq!(events.len(), 6, "satu Notice per perintah");
        for (name, payload) in &events {
            assert_eq!(name, crate::app_rt::EV_NOTICE);
            assert_eq!(
                (payload["type"].as_str(), payload["code"].as_str()),
                (Some("notice"), Some("belum_tersedia"))
            );
        }
        assert!(h.sent().is_empty(), "engine tidak boleh dipanggil");
    }

    #[test]
    fn files_send_returns_lowercase_hex_offer() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [0xAB; 16] }));
        let v = files_send(h.rt(), P, vec![abs("/tmp/a.txt"), abs("/tmp/d")]).unwrap();
        assert_eq!(v, json!({ "offer": "ab".repeat(16) }));
        assert_eq!(
            h.sent(),
            vec![EngineCommand::SendFiles {
                peer: [0x11; 32],
                paths: vec![
                    PathBuf::from(abs("/tmp/a.txt")),
                    PathBuf::from(abs("/tmp/d"))
                ]
            }]
        );
    }

    #[test]
    fn files_send_rejects_bad_paths_without_calling_engine() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [0; 16] }));
        let too_many = vec![abs("/a"); MAX_PATHS + 1];
        for paths in [
            Vec::new(),
            vec!["relatif/x".to_string()],
            vec![abs("/a/../b")],
            vec![abs("/a"), String::new()],
            vec![format!("/{}", "a".repeat(4096))],
            too_many,
        ] {
            assert_eq!(
                files_send(h.rt(), P, paths).unwrap_err().code,
                "argumen_tidak_valid"
            );
        }
        assert!(h.sent().is_empty());
    }

    #[test]
    fn transfer_resolve_maps_actions_and_validates_names() {
        let h = Harness::new();
        let ok = vec![
            ResolveAction {
                entry: "dir/a.txt".into(),
                action: EntryAction::Rename("b.txt".into()),
            },
            ResolveAction {
                entry: "c".into(),
                action: EntryAction::Skip,
            },
            ResolveAction {
                entry: "d".into(),
                action: EntryAction::Retry,
            },
        ];
        transfer_resolve(h.rt(), O, ok.clone()).unwrap();
        assert_eq!(
            h.sent(),
            vec![EngineCommand::ResolveTransfer {
                offer: [0x22; 16],
                actions: ok.into_iter().map(ResolveAction::into_pair).collect()
            }]
        );
        let n = h.sent().len();
        for bad in ["", "a/b", "a\\b", "..", ".", "a\0b", &"x".repeat(256)] {
            let a = vec![ResolveAction {
                entry: "e".into(),
                action: EntryAction::Rename(bad.into()),
            }];
            assert_eq!(
                transfer_resolve(h.rt(), O, a).unwrap_err().code,
                "argumen_tidak_valid",
                "{bad:?}"
            );
        }
        for entry in ["", "../x", "a/../b", "a\\..\\b"] {
            let a = vec![ResolveAction {
                entry: entry.into(),
                action: EntryAction::Skip,
            }];
            assert_eq!(
                transfer_resolve(h.rt(), O, a).unwrap_err().code,
                "argumen_tidak_valid",
                "{entry:?}"
            );
        }
        assert_eq!(h.sent().len(), n, "engine tidak boleh dipanggil");
    }
}
