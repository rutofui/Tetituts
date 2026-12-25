//! Perintah berbagi: clipboard_send, clipboard_pause, files_send, transfer_answer, transfer_resolve, transfer_cancel,
//! transfer_reveal.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Invalid rename choices stay pending. A mixed batch forwards only valid actions.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `peer`: `hex_arg::PeerArg` (hex 64 karakter = `DeviceId`); `offer`: `hex_arg::OfferArg` (hex 32 karakter = `OfferId`); id rusak ditolak di batas IPC.
//! - `paths`: 1..=10000 jalur absolut (<= 4096 karakter, tanpa `..`/NUL); `actions`: <= 10000 `ResolveAction`
//!   (`entry` jalur relatif tanpa `..`/NUL; nama `rename` satu komponen tanpa pemisah/`.`/`..`/NUL, <= 255).
//! - Hasil `files_send`: `Reply::Offer` -> `{ offer: "<32 hex>" }`.
//! - `transfer_reveal`: perlihatkan berkas yang diterima tawaran itu di pengelola berkas. Lokasi
//!   diambil dari `TransferView.saved_dir` snapshot terakhir (folder terbit aktual, bukan
//!   pengaturan saat ini); hanya transfer masuk dengan entri terbit.
//!   Optional `entry` names one published item after any rename, never an arbitrary path.
//! - Engine produksi selalu memasang kait berbagi (TIKET T1), jadi `runtime::build`
//!   menyalakan `Rt::sharing`. Penjaga `belum_tersedia` (Notice, tanpa memanggil engine) tetap
//!   ada untuk `Rt` tanpa kait (runtime uji `Harness::without_sharing`).

use crate::app_rt::Rt;
use crate::hex_arg::{OfferArg, PeerArg};
use crate::ipc::{check_abs_path, invalid, unexpected};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tetituts::engine::api::{
    codes, hexid, AppState, EngineCommand, EngineError, EntryAction, EntryOutcomeView, FileReview,
    RelayRoute, Reply, ResolveAction,
};

const MAX_PATHS: usize = crate::app_rt::Selections::MAX_PATHS;
const MAX_ACTIONS: usize = 10_000;
const NOT_INSTALLED: &str = "Clipboard and file sharing are unavailable in this build.";

/// Penjaga keenam perintah berbagi: tanpa kait WS-31, Notice + `belum_tersedia`.
pub(crate) fn require_sharing(rt: &Rt) -> Result<(), EngineError> {
    if rt.sharing {
        return Ok(());
    }
    rt.notice(codes::NOT_AVAILABLE, NOT_INSTALLED);
    Err(EngineError::new(codes::NOT_AVAILABLE, NOT_INSTALLED))
}

/// Select files (default) or one folder. Sending still requires a separate review.
#[tauri::command]
pub async fn pick_send_files<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    rt: tauri::State<'_, Rt>,
    folder: Option<bool>,
) -> Result<Vec<String>, EngineError> {
    use crate::dialogs::{choose, Pick};
    require_sharing(&rt)?;
    let kind = if folder == Some(true) {
        Pick::Folder
    } else {
        Pick::Files
    };
    let selected = choose(window, kind).await?;
    register_selection(&rt, selected)
}

fn register_selection(
    rt: &Rt,
    selected: Vec<tauri_plugin_dialog::FilePath>,
) -> Result<Vec<String>, EngineError> {
    if selected.len() > MAX_PATHS {
        return Err(invalid(format!("Select at most {MAX_PATHS} paths.")));
    }
    let paths: Vec<PathBuf> = selected
        .into_iter()
        .map(|file| {
            file.into_path()
                .map_err(|e| invalid(format!("Invalid file path: {e}")))
        })
        .collect::<Result<_, _>>()?;
    let mut files = Vec::with_capacity(paths.len());
    for path in &paths {
        let text = path
            .to_str()
            .ok_or_else(|| invalid("The selected path must be valid UTF-8."))?;
        check_abs_path("Selected path", text)?;
        if !crate::app_rt::Selections::local(path) || path.file_name().is_none() {
            return Err(invalid(
                "Choose a local file or folder below the drive root.",
            ));
        }
        files.push(text.to_owned());
    }
    rt.selections.lock().unwrap().add_files(&paths);
    Ok(files)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn clipboard_send(
    rt: tauri::State<'_, Rt>,
    peer: PeerArg,
    session: Option<String>,
) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    let peer = peer.device_id();
    let cmd = if let Some(value) = session {
        let session = crate::ipc::session_id(&value)
            .ok_or_else(|| invalid("Choose a connected computer again."))?;
        EngineCommand::ClipboardSendOnSession { peer, session }
    } else {
        EngineCommand::ClipboardSend { peer }
    };
    rt.done(cmd)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn clipboard_pause(rt: tauri::State<'_, Rt>, on: bool) -> Result<Value, EngineError> {
    require_sharing(&rt)?;
    match rt.call(EngineCommand::ClipboardPause(on))? {
        Reply::SettingsPatched {
            settings_rev,
            settings,
        } if settings.clipboard_paused == on => {
            rt.cache_settings(settings, Some(settings_rev));
            Ok(json!({ "settings_rev": settings_rev }))
        }
        Reply::Done => Ok(Value::Null),
        _ => Err(unexpected()),
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn files_send(
    rt: tauri::State<'_, Rt>,
    peer: PeerArg,
    paths: Vec<String>,
    relayed: Option<bool>,
    via: Option<RelayRoute>,
    review: Option<FileReview>,
) -> Result<Value, EngineError> {
    require_sharing(&rt)?;
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return Err(invalid(format!("Select between 1 and {MAX_PATHS} paths.")));
    }
    for p in &paths {
        check_abs_path("paths", p)?;
    }
    let peer = peer.device_id();
    let paths: Vec<_> = paths.into_iter().map(PathBuf::from).collect();
    if via.is_some() && relayed != Some(true) {
        return Err(invalid("Choose a controller only for relayed transfers."));
    }
    if let Some(expected) = &review {
        if relayed != Some(via.is_some())
            || expected.receive_label.len() > tetituts::proto::MAX_LABEL_BYTES
            || crate::ipc::session_id(&expected.session).is_none()
            || via
                .as_ref()
                .is_some_and(|route| route.session != expected.session)
        {
            return Err(invalid(
                "Review the connection and destination folder again.",
            ));
        }
    }
    let Some(deadlines) = rt.selections.lock().unwrap().take_files(&paths) else {
        return Err(invalid(
            "Select these local files again using the file picker or drag and drop. Selections expire after 10 minutes.",
        ));
    };
    let paths_for_retry = paths.clone();
    let cmd = match (review, via, relayed) {
        (Some(review), via, _) => EngineCommand::SendReviewedFiles {
            peer,
            paths,
            via,
            review,
        },
        (None, Some(via), _) => EngineCommand::SendFilesVia { peer, paths, via },
        (None, None, Some(relayed)) => EngineCommand::SendFilesOnRoute {
            peer,
            paths,
            relayed,
        },
        (None, None, None) => EngineCommand::SendFiles { peer, paths },
    };
    let result = rt.call(cmd);
    if result.is_err() {
        rt.selections
            .lock()
            .unwrap()
            .restore_files(paths_for_retry, deadlines);
    }
    match result? {
        Reply::Offer { offer } => Ok(json!({ "offer": hexid::encode(&offer) })),
        _ => Err(unexpected()),
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn transfer_answer(
    rt: tauri::State<'_, Rt>,
    offer: OfferArg,
    accept: bool,
    token: String,
) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    rt.done(EngineCommand::AnswerTransfer {
        token,
        offer: offer.offer_id(),
        accept,
    })
}

fn check_entry(entry: &str) -> Result<(), EngineError> {
    let bad = entry.is_empty()
        || entry.len() > 4096
        || entry.contains('\0')
        || entry.split(['/', '\\']).any(|c| c == "..");
    if bad {
        return Err(invalid(
            "The entry path is empty, too long, or contains '..' or a NUL character.",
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
        return Err(invalid(format!(
            "A maximum of {MAX_ACTIONS} actions is allowed."
        )));
    }
    let mut valid = Vec::with_capacity(actions.len());
    let mut rejected = Vec::new();
    for a in actions {
        check_entry(&a.entry)?;
        if matches!(&a.action, EntryAction::Rename(name)
            if tetituts::transfer_storage::validate_publish_name(name).is_err())
        {
            rejected.push(a.entry);
        } else {
            valid.push(a.into_pair());
        }
    }
    if let Some(entry) = rejected.first() {
        let message = if rejected.len() == 1 {
            format!("Choose a valid new name for {entry}.")
        } else {
            format!(
                "Choose valid new names for {} items, including {entry}.",
                rejected.len()
            )
        };
        if valid.is_empty() {
            return Err(invalid(message));
        }
        rt.notice("invalid_name", message);
    }
    rt.done(EngineCommand::ResolveTransfer {
        offer: offer.offer_id(),
        actions: valid,
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn transfer_cancel(rt: tauri::State<'_, Rt>, offer: OfferArg) -> Result<(), EngineError> {
    require_sharing(&rt)?;
    rt.done(EngineCommand::CancelTransfer {
        offer: offer.offer_id(),
    })
}

#[cfg(target_os = "linux")]
mod linux;

const REVEAL_FAILED: &str = "buka_folder_gagal";

pub(crate) fn published(entry: &tetituts::engine::api::EntryResult) -> Option<&str> {
    match &entry.outcome {
        EntryOutcomeView::Published { renamed } => Some(renamed.as_deref().unwrap_or(&entry.entry)),
        _ => None,
    }
}

// A completed transfer is a receipt, not a permanent filesystem grant.
// Refuse links, junctions and redirected parent directories after publication.
pub(crate) fn current_item(path: &Path) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    if !dir.is_absolute()
        || !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        || !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() || m.is_dir())
        || dir.canonicalize().as_deref().ok() != Some(dir)
        || path.canonicalize().as_deref().ok() != Some(path)
    {
        return false;
    }
    // The Shell spelling strips the verbatim prefix. It must name the same item.
    #[cfg(windows)]
    if platform_windows::drag::shell_path(path)
        .and_then(std::fs::canonicalize)
        .as_deref()
        .ok()
        != Some(path)
    {
        return false;
    }
    true
}

/// For an explicit item never fall back to another file. The original
/// offer-level action still locates the first saved item or its folder.
fn reveal_target(
    state: &AppState,
    offer: [u8; 16],
    entry: Option<&str>,
) -> Result<PathBuf, EngineError> {
    let gone = || EngineError::new(REVEAL_FAILED, "This file's folder could not be found.");
    let t = state
        .transfers
        .iter()
        .find(|t| t.offer == offer)
        .ok_or_else(|| invalid("The transfer could not be found."))?;
    let (Some(entries), Some(dir)) = (t.received_results(), &t.saved_dir) else {
        return Err(invalid("No saved files are available for this transfer."));
    };
    let mut names = entries.iter().filter_map(published).peekable();
    if names.peek().is_none() {
        return Err(invalid("No files were saved for this transfer."));
    }
    if !dir.is_absolute()
        || !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        || dir.canonicalize().as_deref().ok() != Some(dir)
    {
        return Err(gone());
    }
    let locate = |name: &str| {
        tetituts::transfer_storage::validate_publish_name(name).ok()?;
        let path = dir.join(name);
        current_item(&path).then_some(path)
    };
    if let Some(name) = entry {
        if !names.any(|saved| saved == name) {
            return Err(invalid("Choose a saved item from this transfer."));
        }
        return locate(name).ok_or_else(|| {
            EngineError::new(
                REVEAL_FAILED,
                "This saved item is unavailable. It may have been moved, renamed or deleted.",
            )
        });
    }
    Ok(names.find_map(locate).unwrap_or_else(|| dir.clone()))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn transfer_reveal(
    rt: tauri::State<'_, Rt>,
    offer: OfferArg,
    entry: Option<String>,
) -> Result<(), EngineError> {
    let state = rt.state().ok_or_else(crate::ipc::state_unavailable)?;
    tauri::async_runtime::spawn_blocking(move || {
        let target = reveal_target(&state, offer.offer_id(), entry.as_deref())?;
        #[cfg(target_os = "linux")]
        {
            linux::reveal(&target)
        }
        #[cfg(not(target_os = "linux"))]
        crate::cmd_state::reveal_path(&target, REVEAL_FAILED)
    })
    .await
    .map_err(|_| {
        EngineError::new(
            REVEAL_FAILED,
            "Could not show the received files. Try again.",
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;
    use tetituts::engine::api::{TransferDirection, TransferState};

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
    fn reveal_target_uses_saved_dir_of_that_transfer() {
        use tetituts::engine::api::EntryResult;
        let tmp = tempfile::tempdir().unwrap();
        // Engine melaporkan jalur kanonik (hasil prepare_receive_dir).
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        std::fs::write(dir.join("a (2).txt"), b"x").unwrap();
        let mut st: AppState = crate::testkit::fixture_state();
        let published = |entry: &str, renamed: Option<&str>| EntryResult {
            entry: entry.into(),
            outcome: EntryOutcomeView::Published {
                renamed: renamed.map(Into::into),
            },
        };
        let mut t = st.transfers[0].clone();
        t.offer = [0x22; 16];
        t.direction = TransferDirection::Receive;
        t.saved_dir = Some(dir.clone());
        let set = |st: &mut AppState, t: &tetituts::engine::api::TransferView| {
            st.transfers = vec![t.clone()];
        };
        let done = |entries| TransferState::Done { entries };
        let code = |r: Result<PathBuf, EngineError>| r.unwrap_err().code;

        t.partial = Some(tetituts::engine::api::PartialTransfer {
            total: 2,
            entries: vec![published("a.txt", Some("a (2).txt"))],
            unfinished: vec!["b.txt".into()],
        });
        for state in [
            TransferState::Conflict {
                entries: vec!["b.txt".into()],
            },
            TransferState::Cancelled,
            TransferState::Failed {
                why: "conflict_timeout".into(),
            },
        ] {
            t.state = state;
            set(&mut st, &t);
            assert_eq!(
                reveal_target(&st, [0x22; 16], None).unwrap(),
                dir.join("a (2).txt")
            );
        }
        t.partial = None;
        t.state = done(vec![
            published("a.txt", None),
            published("renamed.txt", Some("a (2).txt")),
            published("moved.txt", None),
            EntryResult {
                entry: "skipped.txt".into(),
                outcome: EntryOutcomeView::Skipped,
            },
        ]);
        set(&mut st, &t);
        let exact = |name| reveal_target(&st, [0x22; 16], Some(name));
        assert_eq!(exact("a (2).txt").unwrap(), dir.join("a (2).txt"));
        for name in ["renamed.txt", "skipped.txt", "../a.txt", "unknown", ""] {
            assert_eq!(code(exact(name)), "argumen_tidak_valid");
        }
        assert_eq!(code(exact("moved.txt")), REVEAL_FAILED);
        t.state = done(vec![published("a.txt", None)]);
        set(&mut st, &t);
        assert_eq!(
            reveal_target(&st, [0x22; 16], None).unwrap(),
            dir.join("a.txt")
        );
        t.state = done(vec![
            EntryResult {
                entry: "lewat".into(),
                outcome: EntryOutcomeView::Skipped,
            },
            published("a.txt", Some("a (2).txt")),
        ]);
        set(&mut st, &t);
        assert_eq!(
            reveal_target(&st, [0x22; 16], None).unwrap(),
            dir.join("a (2).txt")
        );
        // Entri pertama sudah dipindah: entri terbit berikutnya yang masih ada.
        t.state = done(vec![
            published("hilang.txt", None),
            published("a.txt", None),
        ]);
        set(&mut st, &t);
        assert_eq!(
            reveal_target(&st, [0x22; 16], None).unwrap(),
            dir.join("a.txt")
        );
        // Berkas sudah dipindah, atau nama tidak satu komponen: folder terbitnya.
        for name in ["hilang.txt", "../luar.txt"] {
            t.state = done(vec![published(name, None)]);
            set(&mut st, &t);
            assert_eq!(reveal_target(&st, [0x22; 16], None).unwrap(), dir, "{name}");
        }
        // Tidak ada yang tersimpan, arah kirim, belum selesai, tanpa folder, tawaran tak dikenal.
        t.state = done(vec![EntryResult {
            entry: "a.txt".into(),
            outcome: EntryOutcomeView::Failed,
        }]);
        set(&mut st, &t);
        assert_eq!(
            code(reveal_target(&st, [0x22; 16], None)),
            "argumen_tidak_valid"
        );
        t.state = done(vec![published("a.txt", None)]);
        let mut send = t.clone();
        send.direction = TransferDirection::Send;
        set(&mut st, &send);
        assert_eq!(
            code(reveal_target(&st, [0x22; 16], None)),
            "argumen_tidak_valid"
        );
        let mut running = t.clone();
        running.state = TransferState::Running;
        set(&mut st, &running);
        assert_eq!(
            code(reveal_target(&st, [0x22; 16], None)),
            "argumen_tidak_valid"
        );
        let mut clip = t.clone();
        clip.saved_dir = None;
        set(&mut st, &clip);
        assert_eq!(
            code(reveal_target(&st, [0x22; 16], None)),
            "argumen_tidak_valid"
        );
        set(&mut st, &t);
        assert_eq!(
            code(reveal_target(&st, [0x33; 16], None)),
            "argumen_tidak_valid"
        );
        // Entri terbit diganti symlink ke luar folder: tidak diikuti, foldernya yang diperlihatkan.
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::remove_file(dir.join("a.txt")).unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.join("a.txt")).unwrap();
            assert_eq!(reveal_target(&st, [0x22; 16], None).unwrap(), dir);
            assert_eq!(
                code(reveal_target(&st, [0x22; 16], Some("a.txt"))),
                REVEAL_FAILED
            );
            // Folder terbit sendiri diganti symlink: ditolak.
            let moved = dir.with_extension("asli");
            std::fs::rename(&dir, &moved).unwrap();
            std::os::unix::fs::symlink(outside.path(), &dir).unwrap();
            assert_eq!(code(reveal_target(&st, [0x22; 16], None)), REVEAL_FAILED);
            std::fs::remove_file(&dir).unwrap();
            std::fs::rename(&moved, &dir).unwrap();
        }
        // Folder terbit sudah dihapus.
        drop(tmp);
        assert_eq!(code(reveal_target(&st, [0x22; 16], None)), REVEAL_FAILED);
    }

    #[test]
    fn clipboard_send_checks_the_exact_decimal_connection_id() {
        let h = Harness::new();
        for invalid in ["", "01", "+1", "18446744073709551616"] {
            assert!(clipboard_send(h.rt(), P, Some(invalid.into())).is_err());
        }
        assert!(h.sent().is_empty());
        clipboard_send(h.rt(), P, Some(u64::MAX.to_string())).unwrap();
        assert_eq!(
            h.sent(),
            [EngineCommand::ClipboardSendOnSession {
                peer: [0x11; 32],
                session: u64::MAX
            }]
        );
    }

    #[test]
    fn clipboard_receipt_preserves_newer_settings_and_live_session_state() {
        for paused in [false, true] {
            let mut older = crate::testkit::fixture_state();
            older.settings_rev = 13;
            older.settings.clipboard_paused = !paused;
            older.clipboard.paused = !paused;
            older.session_blocked = false;
            let mut saved = older.settings.clone();
            saved.name = "Studio East".into();
            saved.clipboard_paused = paused;
            let h = Harness::with_reply(move |_| {
                Ok(Reply::SettingsPatched {
                    settings_rev: 14,
                    settings: saved.clone(),
                })
            });
            *h.rt().last_state.lock().unwrap() = Some(older.clone());
            assert_eq!(
                clipboard_pause(h.rt(), paused).unwrap(),
                json!({ "settings_rev": 14 })
            );
            assert_eq!(h.rt().state().unwrap().clipboard.paused, paused);
            assert!(h.events.lock().unwrap().is_empty());

            for blocked in [true, false] {
                older.session_blocked = blocked;
                h.rt().publish_state(older.clone());
                let state = h.rt().state().unwrap();
                assert_eq!(state.settings_rev, 14);
                assert_eq!(state.settings.name, "Studio East");
                assert_eq!(state.settings.clipboard_paused, paused);
                assert_eq!(state.session_blocked, blocked);
                assert_eq!(state.clipboard.paused, paused || blocked);
                let events = h.events.lock().unwrap();
                let payload = &events.last().unwrap().1;
                assert_eq!(payload["settings_rev"], 14);
                assert_eq!(payload["clipboard"]["paused"], paused || blocked);
            }

            older.settings_rev = 15;
            h.rt().publish_state(older);
            clipboard_pause(h.rt(), paused).unwrap();
            let state = h.rt().state().unwrap();
            assert_eq!(state.settings_rev, 15);
            assert_eq!(state.clipboard.paused, !paused);
        }
    }

    #[test]
    fn simple_commands_are_forwarded() {
        let h = Harness::new();
        clipboard_send(h.rt(), P, None).unwrap();
        clipboard_pause(h.rt(), true).unwrap();
        transfer_answer(h.rt(), O, false, "1".into()).unwrap();
        transfer_cancel(h.rt(), O).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::ClipboardSend { peer: [0x11; 32] },
                EngineCommand::ClipboardPause(true),
                EngineCommand::AnswerTransfer {
                    offer: [0x22; 16],
                    accept: false,
                    token: "1".into()
                },
                EngineCommand::CancelTransfer { offer: [0x22; 16] },
            ]
        );
    }

    #[test]
    fn without_sharing_hooks_every_command_notices_and_never_reaches_engine() {
        let h = Harness::without_sharing();
        let results = [
            clipboard_send(h.rt(), P, None),
            clipboard_pause(h.rt(), true).map(|_| ()),
            files_send(h.rt(), P, vec![abs("/tmp/a")], Some(false), None, None).map(|_| ()),
            transfer_answer(h.rt(), O, true, "1".into()),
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
    fn picked_folder_requires_review_and_grants_only_the_selected_path_once() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [1; 16] }));
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_owned();
        let child = path.join("child.txt");
        std::fs::write(&child, "test").unwrap();
        let selected = register_selection(&h.rt(), vec![path.clone().into()]).unwrap();
        assert_eq!(selected, [path.to_str().unwrap()]);
        assert!(register_selection(&h.rt(), vec![]).unwrap().is_empty());
        assert!(files_send(
            h.rt(),
            P,
            vec![child.to_str().unwrap().into()],
            None,
            None,
            None
        )
        .is_err());
        assert!(h.sent().is_empty());
        files_send(h.rt(), P, selected.clone(), Some(false), None, None).unwrap();
        assert!(files_send(h.rt(), P, selected, Some(false), None, None).is_err());
        assert_eq!(
            h.sent(),
            [EngineCommand::SendFilesOnRoute {
                peer: [0x11; 32],
                paths: vec![path],
                relayed: false,
            }]
        );
    }

    #[test]
    fn invalid_selection_does_not_grant_the_rest_of_the_batch() {
        let h = Harness::new();
        let path = PathBuf::from(abs("/tmp/example"));
        for invalid_path in [PathBuf::from("relative"), PathBuf::from(abs("/"))] {
            let selected = vec![path.clone().into(), invalid_path.into()];
            assert!(register_selection(&h.rt(), selected).is_err());
            assert!(h
                .rt()
                .selections
                .lock()
                .unwrap()
                .take_files(std::slice::from_ref(&path))
                .is_none());
        }
    }

    #[test]
    fn files_send_returns_lowercase_hex_offer() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [0xAB; 16] }));
        h.rt()
            .selections
            .lock()
            .unwrap()
            .add_files(&[abs("/tmp/a.txt").into(), abs("/tmp/d").into()]);
        let v = files_send(
            h.rt(),
            P,
            vec![abs("/tmp/a.txt"), abs("/tmp/d")],
            None,
            None,
            None,
        )
        .unwrap();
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
    fn reviewed_file_routes_reach_the_engine_unchanged() {
        for relayed in [false, true] {
            let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [1; 16] }));
            h.rt()
                .selections
                .lock()
                .unwrap()
                .add_files(&[abs("/tmp/test").into()]);
            files_send(h.rt(), P, vec![abs("/tmp/test")], Some(relayed), None, None).unwrap();
            assert_eq!(
                h.sent(),
                vec![EngineCommand::SendFilesOnRoute {
                    peer: [0x11; 32],
                    paths: vec![PathBuf::from(abs("/tmp/test"))],
                    relayed,
                }]
            );
        }
    }

    #[test]
    fn reviewed_relay_preserves_controller_identity_and_session() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [1; 16] }));
        let via = RelayRoute {
            controller: [7; 32],
            session: "123".into(),
        };
        h.rt()
            .selections
            .lock()
            .unwrap()
            .add_files(&[abs("/tmp/test").into()]);
        let send = |relayed| {
            files_send(
                h.rt(),
                P,
                vec![abs("/tmp/test")],
                Some(relayed),
                Some(via.clone()),
                None,
            )
        };
        assert!(send(false).is_err());
        send(true).unwrap();
        assert!(
            matches!(h.sent().as_slice(), [EngineCommand::SendFilesVia { via: r, .. }] if *r == via)
        );
    }

    #[test]
    fn invalid_destination_review_does_not_consume_the_selection() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [1; 16] }));
        let path = abs("/tmp/test");
        h.rt()
            .selections
            .lock()
            .unwrap()
            .add_files(&[path.clone().into()]);
        let via = RelayRoute {
            controller: [7; 32],
            session: "123".into(),
        };
        let send = |session: &str, label: &str, relayed| {
            files_send(
                h.rt(),
                P,
                vec![path.clone()],
                relayed,
                Some(via.clone()),
                Some(FileReview {
                    session: session.into(),
                    receive_label: label.into(),
                }),
            )
        };
        for session in ["", "0123", "124", "1.23"] {
            assert!(send(session, "Downloads", Some(true)).is_err());
        }
        assert!(send("123", "Downloads", None).is_err());
        assert!(send(
            "123",
            &"x".repeat(tetituts::proto::MAX_LABEL_BYTES + 1),
            Some(true)
        )
        .is_err());
        assert!(h.sent().is_empty());
        send("123", "Downloads", Some(true)).unwrap();
        assert_eq!(
            h.sent(),
            vec![EngineCommand::SendReviewedFiles {
                peer: [0x11; 32],
                paths: vec![path.clone().into()],
                via: Some(via.clone()),
                review: FileReview {
                    session: "123".into(),
                    receive_label: "Downloads".into()
                }
            }]
        );
        assert!(send("123", "Downloads", Some(true)).is_err());
    }

    #[test]
    fn files_send_rejects_bad_paths_without_calling_engine() {
        let h = Harness::with_reply(|_| Ok(Reply::Offer { offer: [0; 16] }));
        let too_many = vec![abs("/a"); MAX_PATHS + 1];
        for paths in [
            Vec::new(),
            vec![abs("/tmp/not-selected")],
            vec!["relatif/x".to_string()],
            vec![abs("/a/../b")],
            vec![abs("/a"), String::new()],
            vec![format!("/{}", "a".repeat(4096))],
            too_many,
        ] {
            assert_eq!(
                files_send(h.rt(), P, paths, Some(true), None, None)
                    .unwrap_err()
                    .code,
                "argumen_tidak_valid"
            );
        }
        assert!(h.sent().is_empty());
    }

    #[test]
    fn transfer_resolve_submits_only_valid_choices_and_names_the_pending_entry() {
        let h = Harness::new();
        transfer_resolve(
            h.rt(),
            O,
            vec![
                ResolveAction {
                    entry: "a.txt".into(),
                    action: EntryAction::Rename(".tetituts-temp".into()),
                },
                ResolveAction {
                    entry: "b.txt".into(),
                    action: EntryAction::Rename("b2.txt".into()),
                },
            ],
        )
        .unwrap();
        assert_eq!(
            h.sent(),
            vec![EngineCommand::ResolveTransfer {
                offer: [0x22; 16],
                actions: vec![("b.txt".into(), EntryAction::Rename("b2.txt".into()))],
            }]
        );
        let events = h.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1["code"], "invalid_name");
        assert!(events[0].1["message"].as_str().unwrap().contains("a.txt"));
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
        for bad in [
            "",
            "a/b",
            "a\\b",
            "..",
            ".",
            "a\0b",
            ".TeTiTuTs-x",
            "nul.txt",
            "a.",
            &"x".repeat(256),
        ] {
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
