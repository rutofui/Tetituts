//! Perintah pengaturan: settings_get, settings_set, retry_autostart, pick_receive_dir.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `settings_set` menerima tepat satu dari `patch` (panel) atau `settings` (klien lama).
//!   Validasi nilai baru di batas IPC: `name` 1..=63 byte tanpa karakter kontrol,
//!   `port` 1..=65535, `receive_dir` jalur absolut tanpa `..`, `chord` sah (`Chord::is_valid`:
//!   memakai Ctrl, Alt, atau Meta; Shift saja akan memakan ketikan huruf besar di perangkat tujuan).
//! - `settings_get` -> `state.settings`. Dengan `with_revision`, nilai dan revisi dibaca dari snapshot yang sama.
//! - `pick_receive_dir` -> `{ path, label }` atau `null` bila dibatalkan; jalur hasil pemilih divalidasi
//!   (absolut, direktori). Tidak menyimpan apa pun: UI memanggil `settings_set` sesudahnya.

use crate::app_rt::Rt;
use crate::ipc::{check_abs_path, invalid, to_json, unexpected};
use serde_json::{json, Value};
use std::path::Path;
use tetituts::engine::api::{Chord, EngineCommand, EngineError, Reply, Settings, SettingsPatch};

#[tauri::command(async, rename_all = "snake_case")]
pub fn settings_get(
    rt: tauri::State<'_, Rt>,
    with_revision: Option<bool>,
) -> Result<Value, EngineError> {
    let (settings, revision) = rt
        .read_state(|state| (state.settings.clone(), state.settings_rev))
        .ok_or_else(crate::ipc::state_unavailable)?;
    if with_revision == Some(true) {
        Ok(json!({ "settings": settings, "settings_rev": revision }))
    } else {
        to_json(&settings)
    }
}

/// Retry the last failed OS change. The UI cannot choose a path or a command.
#[tauri::command(async, rename_all = "snake_case")]
pub fn retry_autostart<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    rt: tauri::State<'_, Rt>,
) -> Result<(), EngineError> {
    let state = rt.state().ok_or_else(crate::ipc::state_unavailable)?;
    crate::tray::retry_autostart(&app, &state)
}

fn validate_for(
    name: Option<&str>,
    port: Option<u16>,
    receive_dir: Option<&Path>,
    chord: Option<&Chord>,
) -> Result<(), EngineError> {
    if name.is_some_and(|name| {
        name.trim().is_empty()
            || name.len() > tetituts::proto::MAX_NAME_BYTES
            || name.chars().any(char::is_control)
    }) {
        return Err(invalid(
            "The computer name must contain 1 to 63 bytes and no control characters.",
        ));
    }
    if port == Some(0) {
        return Err(invalid("The port must be between 1 and 65535."));
    }
    if let Some(dir) = receive_dir {
        let dir = dir
            .to_str()
            .ok_or_else(|| invalid("The receive folder path must be valid UTF-8."))?;
        check_abs_path("receive_dir", dir)?;
    }
    if chord.is_some_and(|c| !c.is_valid()) {
        return Err(invalid(
            "Use a recognized key and at least one of Ctrl, Alt, or Meta.",
        ));
    }
    Ok(())
}

/// Balasan patch membawa snapshot efektif dari aktor. Klien lama tetap
/// menerima `{ settings_rev }` atau `null` untuk engine yang menjawab `Done`.
#[tauri::command(async, rename_all = "snake_case")]
pub fn settings_set(
    rt: tauri::State<'_, Rt>,
    settings: Option<Settings>,
    patch: Option<SettingsPatch>,
) -> Result<Value, EngineError> {
    let require_choice = |dir: &Path| {
        if rt.read_state(|st| st.settings.receive_dir == dir) == Some(true)
            || rt.selections.lock().unwrap().permits_dir(dir)
        {
            Ok(())
        } else {
            Err(invalid(
                "Choose the destination folder again using the folder picker.",
            ))
        }
    };
    let (saved, rev, reply) = match (settings, patch) {
        (None, Some(p)) => {
            validate_for(
                p.name.as_ref().map(|e| e.after.as_str()),
                p.port.as_ref().map(|e| e.after),
                p.receive_dir.as_ref().map(|e| e.after.as_path()),
                p.chord.as_ref().map(|e| &e.after),
            )?;
            if let Some(change) = &p.receive_dir {
                require_choice(&change.after)?;
            }
            let Reply::SettingsPatched {
                settings_rev,
                settings,
            } = rt.call(EngineCommand::PatchSettings(Box::new(p)))?
            else {
                return Err(unexpected());
            };
            let reply = json!({ "settings_rev": settings_rev, "settings": settings });
            (settings, Some(settings_rev), reply)
        }
        (Some(s), None) => {
            let unchanged_empty = s.receive_dir.as_os_str().is_empty()
                && rt
                    .read_state(|st| st.settings.receive_dir.as_os_str().is_empty())
                    .unwrap_or(false);
            validate_for(
                Some(&s.name),
                Some(s.port),
                (!unchanged_empty).then_some(s.receive_dir.as_path()),
                Some(&s.chord),
            )?;
            require_choice(&s.receive_dir)?;
            let rev = match rt.call(EngineCommand::UpdateSettings(s.clone()))? {
                Reply::Done => None,
                Reply::Settings { settings_rev } => Some(settings_rev),
                _ => return Err(unexpected()),
            };
            let reply = rev.map_or(Value::Null, |r| json!({ "settings_rev": r }));
            (s, rev, reply)
        }
        _ => return Err(invalid("Provide either a settings patch or full settings.")),
    };
    rt.cache_settings(saved, rev);
    Ok(reply)
}

/// `{ path, label }` untuk jalur terpilih; `null` bila batal.
fn picked(path: Option<std::path::PathBuf>) -> Result<Value, EngineError> {
    let Some(path) = path else {
        return Ok(Value::Null);
    };
    let text = path
        .to_str()
        .ok_or_else(|| invalid("The selected path must be valid UTF-8."))?;
    check_abs_path("Selected path", text)?;
    if !Path::new(text).is_dir() {
        return Err(invalid("The selected path is not a folder."));
    }
    let label = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(text)
        .to_string();
    Ok(json!({ "path": text, "label": label }))
}

/// Validate the selected folder before authorizing a settings change.
#[tauri::command(rename_all = "snake_case")]
pub async fn pick_receive_dir<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    rt: tauri::State<'_, Rt>,
) -> Result<Value, EngineError> {
    let chosen = crate::dialogs::choose(window, crate::dialogs::Pick::Destination)
        .await?
        .pop();
    let path = match chosen {
        None => None,
        Some(p) => Some(
            p.into_path()
                .map_err(|e| invalid(format!("Invalid selected path: {e}")))?,
        ),
    };
    let Some(path) = path else {
        return Ok(Value::Null);
    };
    let (reply, path) =
        tauri::async_runtime::spawn_blocking(move || (picked(Some(path.clone())), path))
            .await
            .map_err(|_| invalid("Could not check the receiving folder. Select it again."))?;
    let reply = reply?;
    rt.selections.lock().unwrap().choose_dir(path);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;

    fn good() -> Settings {
        let dir = std::env::temp_dir();
        Settings::secure_defaults("Meja", 24832, dir)
    }

    #[test]
    fn settings_get_returns_state_settings() {
        let h = Harness::new();
        assert_eq!(
            settings_get(h.rt(), None).unwrap_err().code,
            "belum_tersedia"
        );
        let state = h.set_state();
        assert_eq!(
            settings_get(h.rt(), None).unwrap(),
            serde_json::to_value(&state.settings).unwrap()
        );
        assert_eq!(
            settings_get(h.rt(), Some(true)).unwrap(),
            json!({ "settings": state.settings, "settings_rev": state.settings_rev })
        );
        assert!(h.sent().is_empty());
    }

    #[test]
    fn settings_set_updates_cached_snapshot_without_emitting() {
        let h = Harness::new();
        h.rt()
            .selections
            .lock()
            .unwrap()
            .choose_dir(good().receive_dir);
        h.set_state();
        let mut s = good();
        s.name = "Baru".into();
        settings_set(h.rt(), Some(s.clone()), None).unwrap();
        assert_eq!(h.rt().state().unwrap().settings, s);
        assert!(h.events.lock().unwrap().is_empty(), "tidak dipancarkan");
    }

    #[test]
    fn settings_set_returns_engine_revision_and_never_overwrites_newer_cache() {
        let h = Harness::with_reply(|_| Ok(Reply::Settings { settings_rev: 7 }));
        h.rt()
            .selections
            .lock()
            .unwrap()
            .choose_dir(good().receive_dir);
        let mut cached = h.set_state();
        cached.settings_rev = 6;
        *h.rt().last_state.lock().unwrap() = Some(cached.clone());
        let mut s = good();
        s.name = "Baru".into();
        assert_eq!(
            settings_set(h.rt(), Some(s.clone()), None).unwrap(),
            json!({ "settings_rev": 7 })
        );
        let st = h.rt().state().unwrap();
        assert_eq!((st.settings.clone(), st.settings_rev), (s.clone(), 7));
        // Snapshot tersimpan sudah lebih baru (revisi 8): tidak ditimpa hasil Simpan revisi 7.
        cached.settings_rev = 8;
        *h.rt().last_state.lock().unwrap() = Some(cached.clone());
        settings_set(h.rt(), Some(s), None).unwrap();
        let st = h.rt().state().unwrap();
        assert_eq!((st.settings, st.settings_rev), (cached.settings, 8));
    }

    #[test]
    fn settings_set_forwards_valid_settings() {
        let h = Harness::new();
        h.rt()
            .selections
            .lock()
            .unwrap()
            .choose_dir(good().receive_dir);
        settings_set(h.rt(), Some(good()), None).unwrap();
        assert_eq!(h.sent(), vec![EngineCommand::UpdateSettings(good())]);
    }

    #[test]
    fn settings_set_rejects_invalid_without_calling_engine() {
        let h = Harness::new();
        h.rt()
            .selections
            .lock()
            .unwrap()
            .choose_dir(good().receive_dir);
        let mut cases: Vec<Settings> = Vec::new();
        for name in ["", "   ", "a\nb"] {
            cases.push(Settings {
                name: name.into(),
                ..good()
            });
        }
        cases.push(Settings {
            name: "x".repeat(tetituts::proto::MAX_NAME_BYTES + 1),
            ..good()
        });
        cases.push(Settings {
            name: "é".repeat(32),
            ..good()
        });
        cases.push(Settings { port: 0, ..good() });
        cases.push(Settings {
            receive_dir: "relatif/dir".into(),
            ..good()
        });
        cases.push(Settings {
            receive_dir: "".into(),
            ..good()
        });
        cases.push(Settings {
            receive_dir: std::env::temp_dir().join("..").join("x"),
            ..good()
        });
        let mut c = good();
        c.chord.key = "TidakAda".into();
        cases.push(c);
        let mut c = good();
        (c.chord.ctrl, c.chord.alt, c.chord.shift, c.chord.meta) = (false, false, false, false);
        cases.push(c);
        let mut c = good();
        (c.chord.ctrl, c.chord.alt, c.chord.shift, c.chord.meta) = (false, false, true, false);
        cases.push(c);
        for s in cases {
            assert_eq!(
                settings_set(h.rt(), Some(s.clone()), None)
                    .unwrap_err()
                    .code,
                "argumen_tidak_valid",
                "{s:?}"
            );
        }
        assert!(h.sent().is_empty());
        // batas atas yang sah
        settings_set(
            h.rt(),
            Some(Settings {
                port: 65535,
                name: "x".repeat(tetituts::proto::MAX_NAME_BYTES),
                ..good()
            }),
            None,
        )
        .unwrap();
        // receive_dir kosong diizinkan bila state tersimpan memang sudah kosong
        let mut st = h.set_state();
        st.settings.receive_dir = "".into();
        h.rt().publish_state(st);
        settings_set(
            h.rt(),
            Some(Settings {
                receive_dir: "".into(),
                ..good()
            }),
            None,
        )
        .unwrap();
    }

    #[test]
    fn patch_validates_before_dispatch_and_cannot_override_pause() {
        let h = Harness::new();
        for value in [
            json!({"name":{"before":"Meja","after":" "}}),
            json!({"port":{"before":24832,"after":0}}),
            json!({"receive_dir":{"before":"/old","after":"relative"}}),
        ] {
            let patch = serde_json::from_value(value).unwrap();
            assert_eq!(
                settings_set(h.rt(), None, Some(patch)).unwrap_err().code,
                tetituts::engine::api::codes::INVALID_ARGUMENT
            );
        }
        assert!(serde_json::from_value::<SettingsPatch>(
            json!({"clipboard_paused":{"before":true,"after":false}})
        )
        .is_err());
        assert!(settings_set(h.rt(), None, None).is_err());
        assert!(settings_set(h.rt(), Some(good()), Some(SettingsPatch::default())).is_err());
        assert!(h.sent().is_empty());
    }

    #[test]
    fn picked_dir_result_shape_and_validation() {
        assert_eq!(picked(None).unwrap(), Value::Null);
        let dir = std::env::temp_dir();
        let v = picked(Some(dir.clone())).unwrap();
        assert_eq!(v["path"], dir.to_str().unwrap());
        assert!(v["label"].as_str().is_some_and(|l| !l.is_empty()));
        for bad in [
            std::path::PathBuf::from("relatif"),
            dir.join("tidak-ada-tetituts-xyz"),
            dir.join(".."),
        ] {
            assert_eq!(
                picked(Some(bad.clone())).unwrap_err().code,
                "argumen_tidak_valid",
                "{bad:?}"
            );
        }
    }
}
