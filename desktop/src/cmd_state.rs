//! Perintah status aplikasi dan izin OS: app_state, set_listening, retry_listening, set_controller, os_permissions_status, os_permissions_request.
//!
//! Perintah engine memakai `#[tauri::command(async)]` agar tidak memblokir
//! thread utama. Validasi dan serialisasi bersama ada di `ipc`.
//!
//! `app_state` membaca snapshot `Rt::state()`; sebelum engine menerbitkan state
//! pertama hasilnya `belum_tersedia`.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe
//! argumen:
//! - `on`: `bool`; `which`: `ports::PermKind` (snake_case: `post_events`, `listen_events`,
//!   `accessibility`, `local_network`, `bluetooth`, `pasteboard`; nilai lain ditolak).
//! - Hasil: `serde_json::Value` (`AppState`/`PermStatus` diserialisasi WS-40) atau `()`.

use crate::app_rt::Rt;
use crate::ipc::{state_json, state_unavailable, to_json};
use serde_json::Value;
use std::path::Path;
use tetituts::engine::api::{EngineCommand, EngineError};
use tetituts::ports::{OsPermissions, PermKind};

// ---------------------------------------------------------------- perintah

/// `AppState` terakhir. Notice sejak start dipancarkan saat jendela utama siap.
#[tauri::command(async, rename_all = "snake_case")]
pub fn app_state<R: tauri::Runtime>(
    window: tauri::Window<R>,
    rt: tauri::State<'_, Rt>,
) -> Result<Value, EngineError> {
    if window.label() == crate::tray::MAIN_LABEL {
        use tauri::Manager;
        rt.flush_startup_notices();
        if let Some(sync) = window.try_state::<crate::tray::AppSyncState>() {
            sync.login_ui_ready(&rt);
        }
    }
    snapshot(&rt)
}

fn snapshot(rt: &Rt) -> Result<Value, EngineError> {
    let mut state = rt.state().ok_or_else(state_unavailable)?;
    state_json(&mut state)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn set_listening(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    rt.done(EngineCommand::SetListening(on))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListenerRetry {
    Port(u16),
    Bluetooth,
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn retry_listening(rt: tauri::State<'_, Rt>, target: ListenerRetry) -> Result<(), EngineError> {
    rt.done(match target {
        ListenerRetry::Port(port) => EngineCommand::RetryListening(port),
        ListenerRetry::Bluetooth => EngineCommand::RetryBluetooth,
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn set_controller(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    rt.done(EngineCommand::SetController(on))
}

/// Status izin OS terkini. Bila berbeda dari `last_state.os_permissions`, state
/// diubah atomik lalu diterbitkan (`Rt::patch_state`) agar semua panel
/// konsisten.
#[tauri::command(async, rename_all = "snake_case")]
pub fn os_permissions_status(rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    let status = rt.perms.status();
    rt.diagnostics
        .sender
        .record(tetituts::engine::diagnostics::Event::Permissions(status));
    rt.patch_state(|state| {
        let changed = state.os_permissions != status;
        state.os_permissions = status;
        changed
    });
    to_json(&status)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn os_permissions_request(
    rt: tauri::State<'_, Rt>,
    which: PermKind,
) -> Result<(), EngineError> {
    rt.perms.request(which).map_err(|e| {
        EngineError::new(
            "izin_os_gagal",
            format!("The system permission request failed: {e}"),
        )
    })
}

/// Perlihatkan `target` di pengelola berkas tanpa membukanya: Finder (`open -R`, tidak pernah
/// meluncurkan bundel `.app`), Explorer (`/select`), atau folder induknya di Linux (`xdg-open`).
/// Linux uses this for the app and its logs only. Received files use FileManager1.ShowItems.
/// Galat memakai `code`.
pub(crate) fn reveal_path(target: &Path, code: &'static str) -> Result<(), EngineError> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg("-R")
            .arg(target)
            .status()
            .map_err(|e| EngineError::new(code, format!("Could not open Finder: {e}")))?;
        if !status.success() {
            return Err(EngineError::new(
                code,
                format!("Finder could not show {}", target.display()),
            ));
        }
    }
    #[cfg(target_os = "windows")]
    {
        platform_windows::drag::reveal(target)
            .map_err(|e| EngineError::new(code, format!("Could not open File Explorer: {e}")))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Tanpa mengikuti symlink: berkas (atau symlink) diwakili folder induknya.
        let dir = match target.symlink_metadata() {
            Ok(m) if m.is_dir() => target,
            _ => target.parent().unwrap_or(target),
        };
        // Tidak ditunggu: sebagian konfigurasi menjalankan pengelola berkas di proses depan,
        // sehingga menunggu status keluar akan menahan IPC sampai jendelanya ditutup.
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| EngineError::new(code, format!("Could not open the file manager: {e}")))?;
    }
    Ok(())
}

/// Kembalikan bundel `.app` bila `exe` berjalan di dalamnya (macOS), atau path executable apa adanya.
pub(crate) fn resolve_bundle_or_exe(exe: &Path) -> std::path::PathBuf {
    for anc in exe.ancestors() {
        if anc
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        {
            return anc.to_path_buf();
        }
    }
    exe.to_path_buf()
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn app_reveal_location<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<String, EngineError> {
    use tauri::Manager;
    let exe = crate::startup::package(&app.env())
        .map_err(|message| EngineError::new("buka_lokasi_gagal", message))?;
    let target = resolve_bundle_or_exe(&exe);
    reveal_path(&target, "buka_lokasi_gagal")?;
    Ok(target.display().to_string())
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn app_relaunch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    rt: tauri::State<'_, Rt>,
) -> Result<(), EngineError> {
    if !rt.has_state() {
        return Err(EngineError::new(
            "belum_tersedia",
            "The current status is unavailable. Wait for the engine before restarting.",
        ));
    }
    // Leave the working session alive if its package was moved or deleted.
    crate::startup::package(&tauri::Manager::env(&app))
        .map_err(|message| EngineError::new("buka_lokasi_gagal", message))?;
    crate::lifecycle::LifecyclePermit::acquire(&rt.engine)?.shutdown()?;
    if let Some(lock) = tauri::Manager::try_state::<crate::profile::ProfileLock>(&app) {
        lock.stop_listening();
    }
    app.restart();
    #[allow(unreachable_code)]
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit;
    use tetituts::engine::api::Reply;

    #[test]
    fn snapshot_filters_shortcuts_using_the_active_capture_backend() {
        use tetituts::engine::api::{BackendView, DesktopBackend, DesktopSession};
        let h = testkit::Harness::new();
        let mut st = h.set_state();
        for session in [
            DesktopSession::Macos,
            DesktopSession::Windows,
            DesktopSession::X11,
        ] {
            st.backends = Some(BackendView {
                named_profile: true,
                desktop: DesktopBackend {
                    session,
                    wayland: false,
                    ble: false,
                },
                radio: None,
                caps: Default::default(),
            });
            h.rt().publish_state(st.clone());
            let v = snapshot(&h.rt()).unwrap();
            let keys = v["backends"].get("unsupported_return_keys");
            if session == DesktopSession::Macos {
                assert_eq!(
                    keys,
                    Some(&serde_json::json!([
                        "CapsLock",
                        "Pause",
                        "PrintScreen",
                        "ScrollLock",
                        "F21",
                        "F22",
                        "F23",
                        "F24"
                    ]))
                );
            } else {
                assert_eq!(keys, None);
            }
            assert_eq!(v["backends"]["named_profile"], true);
            assert_eq!(
                h.events.lock().unwrap().last().unwrap().1["backends"],
                v["backends"]
            );
        }
    }

    #[test]
    fn cached_snapshot_recomputes_answer_time_instead_of_replaying_it() {
        use std::time::{Duration, Instant};
        let h = testkit::Harness::new();
        let mut st = h.set_state();
        st.transfers[0].answer_deadline = Some(Instant::now() + Duration::from_secs(30));
        st.transfers[0].answer_in_ms = Some(60_000); // nilai basi dari saat snapshot dibangun
        *h.rt().last_state.lock().unwrap() = Some(st);
        let v = snapshot(&h.rt()).unwrap();
        let ms = v["transfers"][0]["answer_in_ms"].as_u64().unwrap();
        assert!(ms <= 30_000 && ms > 25_000, "{ms}");
        // patch_state yang memancarkan ulang juga menghitung ulang.
        h.rt().patch_state(|_| true);
        let (_, payload) = h.events.lock().unwrap().last().cloned().unwrap();
        assert!(payload["transfers"][0]["answer_in_ms"].as_u64().unwrap() <= 30_000);
        // Tanpa tenggat: tidak ada sisa waktu.
        h.rt().patch_state(|s| {
            s.transfers[0].answer_deadline = None;
            true
        });
        let (_, payload) = h.events.lock().unwrap().last().cloned().unwrap();
        assert!(payload["transfers"][0].get("answer_in_ms").is_none());
    }

    #[test]
    fn app_state_serializes_last_snapshot_or_reports_unavailable() {
        let h = testkit::Harness::new();
        assert_eq!(snapshot(&h.rt()).unwrap_err().code, "belum_tersedia");
        let state = h.set_state();
        assert_eq!(
            snapshot(&h.rt()).unwrap(),
            serde_json::to_value(&state).unwrap()
        );
        assert!(h.sent().is_empty());
    }

    #[test]
    fn toggles_are_forwarded() {
        let h = testkit::Harness::new();
        set_listening(h.rt(), true).unwrap();
        set_controller(h.rt(), false).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::SetListening(true),
                EngineCommand::SetController(false)
            ]
        );
    }

    #[test]
    fn retries_forward_only_the_reviewed_listener() {
        let h = testkit::Harness::new();
        retry_listening(h.rt(), ListenerRetry::Port(25101)).unwrap();
        retry_listening(h.rt(), ListenerRetry::Bluetooth).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::RetryListening(25101),
                EngineCommand::RetryBluetooth
            ]
        );
    }

    #[test]
    fn engine_errors_and_unexpected_replies_are_surfaced() {
        let h = testkit::Harness::with_reply(|_| Err(EngineError::new("bukan_pengendali", "x")));
        assert_eq!(
            set_controller(h.rt(), true).unwrap_err().code,
            "bukan_pengendali"
        );
        let h = testkit::Harness::with_reply(|_| Ok(Reply::Count { count: 1 }));
        assert_eq!(
            set_listening(h.rt(), true).unwrap_err().code,
            "belum_tersedia"
        );
    }

    #[test]
    fn permissions_status_publishes_state_only_when_changed() {
        use tetituts::ports::{PermState, PermStatus};
        let h = testkit::Harness::new();
        // tanpa snapshot: hanya mengembalikan status
        let v = os_permissions_status(h.rt()).unwrap();
        assert_eq!(
            v,
            serde_json::to_value(PermStatus::uniform(PermState::Granted)).unwrap()
        );
        assert!(h.events.lock().unwrap().is_empty());
        // sama dengan snapshot: tidak ada event
        let mut state = h.set_state();
        *h.perms.status.lock().unwrap() = state.os_permissions;
        os_permissions_status(h.rt()).unwrap();
        assert!(h.events.lock().unwrap().is_empty());
        // berbeda: snapshot diganti dan tetituts://state dipancarkan
        let new = PermStatus::uniform(PermState::Denied);
        assert_ne!(state.os_permissions, new);
        *h.perms.status.lock().unwrap() = new;
        let v = os_permissions_status(h.rt()).unwrap();
        assert_eq!(v, serde_json::to_value(new).unwrap());
        state.os_permissions = new;
        assert_eq!(h.rt().state().unwrap(), state);
        let events = h.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "tetituts://state");
        assert_eq!(events[0].1, serde_json::to_value(&state).unwrap());
        assert!(h.sent().is_empty());
    }

    #[test]
    fn permissions_request_goes_to_os_port_not_engine() {
        let h = testkit::Harness::new();
        os_permissions_request(h.rt(), PermKind::Accessibility).unwrap();
        assert_eq!(
            *h.perms.requested.lock().unwrap(),
            vec![PermKind::Accessibility]
        );
        *h.perms.fail.lock().unwrap() = true;
        assert_eq!(
            os_permissions_request(h.rt(), PermKind::Bluetooth)
                .unwrap_err()
                .code,
            "izin_os_gagal"
        );
        assert!(h.sent().is_empty());
    }

    #[test]
    fn resolve_bundle_or_exe_finds_macos_app_bundle() {
        let app_exe = Path::new("/Applications/Tetituts.app/Contents/MacOS/tetituts");
        assert_eq!(
            resolve_bundle_or_exe(app_exe),
            Path::new("/Applications/Tetituts.app")
        );
        let nested = Path::new("/Users/ahmad/Desktop/Tetituts.APP/Contents/MacOS/tetituts");
        assert_eq!(
            resolve_bundle_or_exe(nested),
            Path::new("/Users/ahmad/Desktop/Tetituts.APP")
        );
        let plain = Path::new("/usr/local/bin/tetituts");
        assert_eq!(resolve_bundle_or_exe(plain), plain);
    }
}
