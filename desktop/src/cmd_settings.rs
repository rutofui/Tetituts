//! Perintah pengaturan: settings_get, settings_set, pick_receive_dir.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `settings`: `Settings`. Divalidasi di batas IPC: `name` 1..=64 karakter tanpa karakter kontrol,
//!   `port` 1..=65535, `receive_dir` jalur absolut tanpa `..`, `chord` sah (`Chord::is_valid`:
//!   memakai Ctrl, Alt, atau Meta; Shift saja akan memakan ketikan huruf besar di perangkat tujuan).
//! - `settings_get` -> `state.settings` (snapshot terakhir; `belum_tersedia` bila belum ada).
//! - `pick_receive_dir` -> `{ path, label }` atau `null` bila dibatalkan; jalur hasil pemilih divalidasi
//!   (absolut, direktori). Tidak menyimpan apa pun: UI memanggil `settings_set` sesudahnya.

use crate::app_rt::Rt;
use crate::cmd_state::{check_abs_path, invalid, to_json, unexpected};
use serde_json::{json, Value};
use std::path::Path;
use tauri_plugin_dialog::DialogExt;
use tetituts::engine::api::{codes, EngineCommand, EngineError, Reply, Settings};

#[tauri::command(async, rename_all = "snake_case")]
pub fn settings_get(rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    let state = rt.state().ok_or_else(|| {
        EngineError::new(
            codes::NOT_AVAILABLE,
            "The engine has not published its state yet.",
        )
    })?;
    to_json(&state.settings)
}

fn validate_for(s: &Settings, allow_empty_receive_dir: bool) -> Result<(), EngineError> {
    let name = s.name.trim();
    if name.is_empty()
        || name.len() > tetituts::proto::MAX_NAME_BYTES
        || s.name.len() > tetituts::proto::MAX_NAME_BYTES
        || s.name.chars().any(char::is_control)
    {
        return Err(invalid(
            "The device name must contain 1 to 63 bytes and no control characters.",
        ));
    }
    if s.port == 0 {
        return Err(invalid("The port must be between 1 and 65535."));
    }
    let dir = s
        .receive_dir
        .to_str()
        .ok_or_else(|| invalid("The receive folder path must be valid UTF-8."))?;
    if !(allow_empty_receive_dir && dir.is_empty()) {
        check_abs_path("receive_dir", dir)?;
    }
    if !s.chord.is_valid() {
        return Err(invalid(
            "Use a recognized key and at least one of Ctrl, Alt, or Meta.",
        ));
    }
    Ok(())
}

/// Hasil: `{ settings_rev }` (revisi efektif dari engine) atau `null` untuk engine yang
/// hanya menjawab `Done`.
#[tauri::command(async, rename_all = "snake_case")]
pub fn settings_set(rt: tauri::State<'_, Rt>, settings: Settings) -> Result<Value, EngineError> {
    let allow_empty_receive_dir = rt
        .state()
        .is_some_and(|st| st.settings.receive_dir.as_os_str().is_empty());
    validate_for(&settings, allow_empty_receive_dir)?;
    let saved = settings.clone();
    let rev = match rt.call(EngineCommand::UpdateSettings(settings))? {
        Reply::Done => None,
        Reply::Settings { settings_rev } => Some(settings_rev),
        _ => return Err(unexpected()),
    };
    // Snapshot tersimpan langsung memuat hasil Simpan (tanpa dipancarkan): snapshot yang
    // dipancarkan ulang sebelum engine menerbitkan yang baru (mis. saat izin OS berubah)
    // tidak boleh membawa pengaturan lama kembali ke UI. Snapshot tersimpan yang sudah
    // berevisi sama/lebih tinggi (lebih baru dari Simpan ini) tidak ditimpa.
    rt.patch_state(|st| {
        if rev.is_none_or(|r| st.settings_rev < r) {
            st.settings = saved;
            if let Some(r) = rev {
                st.settings_rev = r;
            }
        }
        false
    });
    Ok(rev.map_or(Value::Null, |r| json!({ "settings_rev": r })))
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

/// Pemilih folder native. Memblokir thread pool (bukan thread utama; `async`).
#[tauri::command(async, rename_all = "snake_case")]
pub fn pick_receive_dir<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<Value, EngineError> {
    let chosen = app.dialog().file().blocking_pick_folder();
    let path = match chosen {
        None => None,
        Some(p) => Some(
            p.into_path()
                .map_err(|e| invalid(format!("Invalid selected path: {e}")))?,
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
    fn settings_set_updates_cached_snapshot_without_emitting() {
        let h = Harness::new();
        h.set_state();
        let mut s = good();
        s.name = "Baru".into();
        settings_set(h.rt(), s.clone()).unwrap();
        assert_eq!(h.rt().state().unwrap().settings, s);
        assert!(h.events.lock().unwrap().is_empty(), "tidak dipancarkan");
    }

    #[test]
    fn settings_set_returns_engine_revision_and_never_overwrites_newer_cache() {
        let h = Harness::with_reply(|_| Ok(Reply::Settings { settings_rev: 7 }));
        let mut cached = h.set_state();
        cached.settings_rev = 6;
        *h.rt().last_state.lock().unwrap() = Some(cached.clone());
        let mut s = good();
        s.name = "Baru".into();
        assert_eq!(
            settings_set(h.rt(), s.clone()).unwrap(),
            json!({ "settings_rev": 7 })
        );
        let st = h.rt().state().unwrap();
        assert_eq!((st.settings.clone(), st.settings_rev), (s.clone(), 7));
        // Snapshot tersimpan sudah lebih baru (revisi 8): tidak ditimpa hasil Simpan revisi 7.
        cached.settings_rev = 8;
        *h.rt().last_state.lock().unwrap() = Some(cached.clone());
        settings_set(h.rt(), s).unwrap();
        let st = h.rt().state().unwrap();
        assert_eq!((st.settings, st.settings_rev), (cached.settings, 8));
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
        let mut c = good();
        (c.chord.ctrl, c.chord.alt, c.chord.shift, c.chord.meta) = (false, false, true, false);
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
