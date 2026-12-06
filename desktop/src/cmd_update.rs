//! Pembaruan aplikasi melalui artefak rilis yang diverifikasi oleh Tauri.

use serde::Serialize;
use tetituts::engine::api::{codes, EngineError};

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use std::time::{Duration, Instant};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use tauri::{Emitter, Manager};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use tauri_plugin_updater::{Updater, UpdaterExt};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use tetituts::engine::api::{AppState, FocusMode, TransferState};

#[derive(Serialize)]
pub struct UpdateInfo {
    version: String,
    enabled: bool,
    reason: Option<&'static str>,
}

#[tauri::command]
pub fn app_update_info<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> UpdateInfo {
    let reason = unavailable_reason(&app);
    UpdateInfo {
        version: app.package_info().version.to_string(),
        enabled: reason.is_none(),
        reason,
    }
}

const UNAVAILABLE: &str = "Updates are unavailable in this build.";

fn unavailable_reason<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<&'static str> {
    let configured = app.config().plugins.0.get("updater").is_some_and(|config| {
        config["pubkey"].as_str().is_some_and(|key| !key.is_empty())
            && config["endpoints"]
                .as_array()
                .is_some_and(|endpoints| !endpoints.is_empty())
    });
    if !configured
        || !cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
    {
        return Some(UNAVAILABLE);
    }
    #[cfg(target_os = "linux")]
    {
        use tauri::utils::{config::BundleType, platform::bundle_type};
        if bundle_type() != Some(BundleType::AppImage)
            || !app.env().appimage.is_some_and(|path| {
                let path = std::path::Path::new(&path);
                path.is_absolute() && path.is_file()
            })
        {
            return Some("In-app updates are available for AppImage. For .deb installations, download the latest package from GitHub Releases.");
        }
    }
    None
}

fn unavailable(reason: &str) -> EngineError {
    EngineError::new(codes::NOT_AVAILABLE, reason)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn update_error(error: tauri_plugin_updater::Error) -> EngineError {
    EngineError::new("pembaruan_gagal", error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn updater<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<Updater, EngineError> {
    if let Some(reason) = unavailable_reason(app) {
        return Err(unavailable(reason));
    }
    let builder = app
        .updater_builder()
        .timeout(Duration::from_secs(20))
        .configure_client(|client| client.https_only(true));
    #[cfg(target_os = "windows")]
    let builder = {
        let app = app.clone();
        builder.on_before_exit(move || {
            // NSIS menutup proses langsung, tanpa mengirim RunEvent::Exit.
            // Lepaskan kendali sumber dan target, tanpa menghentikan engine bila NSIS gagal dibuka.
            use tetituts::engine::api::{EngineCommand, FocusTarget};
            if let Some(rt) = app.try_state::<crate::app_rt::Rt>() {
                let _ = rt.call(EngineCommand::TakeOver);
                let _ = rt.call(EngineCommand::Focus(FocusTarget::Local));
            }
        })
    };
    builder.build().map_err(update_error)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn busy_reason(state: &AppState) -> Option<&'static str> {
    // Pengikut pointer bersama tidak sedang "mengendalikan": sebut tindakan yang benar.
    if state.pointer_on.is_some_and(|h| h != state.me.id) {
        return Some("Bring the pointer to this computer before installing updates.");
    }
    if state.focus.mode != FocusMode::Local || state.controlled_by.is_some() {
        return Some("End the device control or broadcast session before installing updates.");
    }
    let transfer_pending = state.transfers.iter().any(|transfer| {
        matches!(
            transfer.state,
            TransferState::Offered
                | TransferState::Accepted
                | TransferState::Running
                | TransferState::Verified
                | TransferState::Conflict { .. }
        )
    });
    transfer_pending.then_some("Complete file transfers before installing updates.")
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn ensure_idle<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<(), EngineError> {
    let state = app
        .try_state::<crate::app_rt::Rt>()
        .and_then(|rt| rt.state());
    if let Some(reason) = state.as_ref().and_then(busy_reason) {
        return Err(EngineError::new("sesi_aktif", reason));
    }
    Ok(())
}

#[tauri::command]
pub async fn app_update_check<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Option<String>, EngineError> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        Ok(updater(&app)?
            .check()
            .await
            .map_err(update_error)?
            .map(|update| update.version))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = app;
        Err(unavailable(UNAVAILABLE))
    }
}

#[tauri::command]
pub async fn app_update_install<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    version: String,
) -> Result<(), EngineError> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        static INSTALL: tauri::async_runtime::Mutex<()> =
            tauri::async_runtime::Mutex::const_new(());
        let _install = INSTALL.try_lock().map_err(|_| {
            EngineError::new(
                "pembaruan_berjalan",
                "An update is already being installed.",
            )
        })?;
        let updater = updater(&app)?;
        ensure_idle(&app)?;
        let mut update = updater
            .check()
            .await
            .map_err(update_error)?
            .filter(|update| update.version == version)
            .ok_or_else(|| {
                EngineError::new(
                    "versi_berubah",
                    "The release version has changed. Check for updates again.",
                )
            })?;
        update.timeout = Some(Duration::from_secs(300));
        let mut downloaded = 0;
        let mut total = None;
        let emit_progress = |phase, downloaded, total| {
            let _ = app.emit_to(
                crate::tray::MAIN_LABEL,
                "tetituts://app-update-progress",
                serde_json::json!({ "phase": phase, "downloaded": downloaded, "total": total }),
            );
        };
        emit_progress("downloading", downloaded, total);
        let mut last_progress = Instant::now();
        let package = update
            .download(
                |chunk, length| {
                    downloaded += chunk as u64;
                    total = length;
                    if last_progress.elapsed() >= Duration::from_millis(100) {
                        emit_progress("downloading", downloaded, total);
                        last_progress = Instant::now();
                    }
                },
                || {},
            )
            .await
            .map_err(update_error)?;
        // Sesi baru bisa dimulai ketika unduhan masih berlangsung.
        ensure_idle(&app)?;
        emit_progress("installing", downloaded, total);
        update.install(package).map_err(update_error)?;
        // macOS dan Linux mengganti paket lalu meluncurkan ulang. Windows ditangani oleh NSIS.
        app.request_restart();
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (app, version);
        Err(unavailable(UNAVAILABLE))
    }
}

#[cfg(all(
    test,
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn release_configuration_does_not_enable_updating_outside_appimage() {
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({
                "pubkey": "test",
                "endpoints": ["https://example.invalid/latest.json"]
            }),
        );
        let app = mock_builder().build(context).unwrap();
        let info = app_update_info(app.handle().clone());
        assert!(!info.enabled);
        assert!(info.reason.unwrap().contains(".deb"));
    }

    #[test]
    fn installation_waits_for_device_control_and_unfinished_transfers() {
        use tetituts::engine::api::{ControlledBy, FocusState};

        let mut state: AppState =
            serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json")).unwrap();
        state.focus = FocusState::local();
        state.controlled_by = None;
        state.transfers.truncate(1);
        state.transfers[0].state = TransferState::Offered;
        assert!(busy_reason(&state).is_some());
        state.transfers[0].state = TransferState::Running;
        assert!(busy_reason(&state).is_some());
        state.transfers[0].state = TransferState::Suspended;
        assert_eq!(busy_reason(&state), None);
        state.focus.mode = FocusMode::Broadcast;
        assert!(busy_reason(&state).is_some());
        state.focus = FocusState::local();
        state.controlled_by = Some(ControlledBy {
            peer: state.me.id,
            broadcast: false,
        });
        assert!(busy_reason(&state).is_some());
        // Pengikut pointer bersama: alasan menyebut pointer, bukan sesi kendali.
        state.controlled_by = None;
        state.focus.mode = FocusMode::Remote;
        state.focus.peer = Some(state.peers[0].id);
        state.pointer_on = state.focus.peer;
        assert!(busy_reason(&state).unwrap().contains("Bring the pointer"));
        state.focus = FocusState::local();
        state.pointer_on = Some(state.me.id);
        assert_eq!(busy_reason(&state), None);
    }
}
