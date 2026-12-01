//! Perintah pengaturan (K-5): settings_get, settings_set, pick_receive_dir.
//!
//! Perintah K-5 (WS-02 kerangka, WS-40 S2 badan): diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `settings`: `Settings` (K-7). Divalidasi di batas IPC: `name` 1..=64 karakter tanpa karakter kontrol,
//!   `port` 1..=65535, `receive_dir` jalur absolut tanpa `..`, `chord` sah (`Chord::is_valid`).
//! - `settings_get` -> `state.settings` (snapshot terakhir; `belum_tersedia` bila belum ada).
//! - `pick_receive_dir` -> `{ path, label }` atau `null` bila dibatalkan; jalur hasil pemilih divalidasi
//!   (absolut, direktori). Tidak menyimpan apa pun: UI memanggil `settings_set` sesudahnya.

use crate::app_rt::Rt;
use crate::cmd_state::{check_abs_path, done, invalid, to_json};
use serde_json::{json, Value};
use std::path::Path;
use tauri_plugin_dialog::DialogExt;
use tetituts::engine::api::{codes, EngineCommand, EngineError, Settings};

#[tauri::command(async, rename_all = "snake_case")]
pub fn settings_get(rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    let state = rt
        .state()
        .ok_or_else(|| EngineError::new(codes::NOT_AVAILABLE, "engine belum menerbitkan state"))?;
    to_json(&state.settings)
}

fn validate_for(s: &Settings, allow_empty_receive_dir: bool) -> Result<(), EngineError> {
    let name = s.name.trim();
    if name.is_empty()
        || name.len() > tetituts::proto::MAX_NAME_BYTES
        || s.name.len() > tetituts::proto::MAX_NAME_BYTES
        || s.name.chars().any(char::is_control)
    {
        return Err(invalid("name: 1..=63 byte tanpa karakter kontrol"));
    }
    if s.port == 0 {
        return Err(invalid("port: harus 1..=65535"));
    }
    let dir = s
        .receive_dir
        .to_str()
        .ok_or_else(|| invalid("receive_dir: bukan UTF-8"))?;
    if !(allow_empty_receive_dir && dir.is_empty()) {
        check_abs_path("receive_dir", dir)?;
    }
    if !s.chord.is_valid() {
        return Err(invalid("chord: tuts tidak dikenal atau tanpa modifier"));
    }
    Ok(())
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn settings_set(rt: tauri::State<'_, Rt>, settings: Settings) -> Result<(), EngineError> {
    let allow_empty_receive_dir = rt
        .state()
        .is_some_and(|st| st.settings.receive_dir.as_os_str().is_empty());
    validate_for(&settings, allow_empty_receive_dir)?;
    done(&rt, EngineCommand::UpdateSettings(settings))
}

/// `{ path, label }` untuk jalur terpilih; `null` bila batal.
fn picked(path: Option<std::path::PathBuf>) -> Result<Value, EngineError> {
    let Some(path) = path else {
        return Ok(Value::Null);
    };
    let text = path
        .to_str()
        .ok_or_else(|| invalid("jalur terpilih bukan UTF-8"))?;
    check_abs_path("jalur terpilih", text)?;
    if !Path::new(text).is_dir() {
        return Err(invalid("jalur terpilih bukan direktori"));
    }
    let label = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(text)
        .to_string();
    Ok(json!({ "path": text, "label": label }))
}

/// Pemilih folder native. Memblokir thread pool (bukan thread utama; `async`).
#[tauri::command(async, rename_all = "snake_case")]
pub fn pick_receive_dir<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<Value, EngineError> {
    let chosen = app.dialog().file().blocking_pick_folder();
    let path = match chosen {
        None => None,
        Some(p) => Some(
            p.into_path()
                .map_err(|e| invalid(format!("jalur terpilih tidak sah: {e}")))?,
        ),
    };
    picked(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd_state::testkit::Harness;

    fn good() -> Settings {
        let dir = std::env::temp_dir();
        Settings::secure_defaults("Meja", 24832, dir)
    }

    #[test]
    fn settings_get_returns_state_settings() {
        let h = Harness::new();
        assert_eq!(settings_get(h.rt()).unwrap_err().code, "belum_tersedia");
        let state = h.set_state();
        assert_eq!(
            settings_get(h.rt()).unwrap(),
            serde_json::to_value(&state.settings).unwrap()
        );
        assert!(h.sent().is_empty());
    }

    #[test]
    fn settings_set_forwards_valid_settings() {
        let h = Harness::new();
        settings_set(h.rt(), good()).unwrap();
        assert_eq!(h.sent(), vec![EngineCommand::UpdateSettings(good())]);
    }

    #[test]
    fn settings_set_rejects_invalid_without_calling_engine() {
        let h = Harness::new();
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
        for s in cases {
            assert_eq!(
                settings_set(h.rt(), s.clone()).unwrap_err().code,
                "argumen_tidak_valid",
                "{s:?}"
            );
        }
        assert!(h.sent().is_empty());
        // batas atas yang sah
        settings_set(
            h.rt(),
            Settings {
                port: 65535,
                name: "x".repeat(tetituts::proto::MAX_NAME_BYTES),
                ..good()
            },
        )
        .unwrap();
        // receive_dir kosong diizinkan bila state tersimpan memang sudah kosong
        let mut st = h.set_state();
        st.settings.receive_dir = "".into();
        h.rt().publish_state(st);
        settings_set(
            h.rt(),
            Settings {
                receive_dir: "".into(),
                ..good()
            },
        )
        .unwrap();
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
