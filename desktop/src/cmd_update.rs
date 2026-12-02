//! Pembaruan aplikasi melalui artefak rilis yang diverifikasi oleh Tauri.

use serde::Serialize;
use tetituts::engine::api::{codes, EngineError};

#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::time::Duration;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use tauri_plugin_updater::{Updater, UpdaterExt};

#[derive(Serialize)]
pub struct UpdateInfo {
    version: String,
    enabled: bool,
}

#[tauri::command]
pub fn app_update_info<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> UpdateInfo {
    UpdateInfo {
        version: app.package_info().version.to_string(),
        enabled: enabled(&app),
    }
}

fn enabled<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
        && app.config().plugins.0.get("updater").is_some_and(|config| {
            config["pubkey"].as_str().is_some_and(|key| !key.is_empty())
                && config["endpoints"]
                    .as_array()
                    .is_some_and(|endpoints| !endpoints.is_empty())
        })
}

fn unavailable() -> EngineError {
    EngineError::new(
        codes::NOT_AVAILABLE,
        "Pembaruan tidak tersedia untuk build ini.",
    )
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn update_error(error: tauri_plugin_updater::Error) -> EngineError {
    EngineError::new("pembaruan_gagal", error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn updater<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<Updater, EngineError> {
    if !enabled(app) {
        return Err(unavailable());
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
            use tauri::Manager;
            use tetituts::engine::api::{EngineCommand, FocusTarget};
            if let Some(rt) = app.try_state::<crate::app_rt::Rt>() {
                let _ = rt.call(EngineCommand::TakeOver);
                let _ = rt.call(EngineCommand::Focus(FocusTarget::Local));
            }
        })
    };
    builder.build().map_err(update_error)
}

#[tauri::command]
pub async fn app_update_check<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Option<String>, EngineError> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        Ok(updater(&app)?
            .check()
            .await
            .map_err(update_error)?
            .map(|update| update.version))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app;
        Err(unavailable())
    }
}

#[tauri::command]
pub async fn app_update_install<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    version: String,
) -> Result<(), EngineError> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        static INSTALL: tauri::async_runtime::Mutex<()> =
            tauri::async_runtime::Mutex::const_new(());
        let _install = INSTALL
            .try_lock()
            .map_err(|_| EngineError::new("pembaruan_berjalan", "Pembaruan sedang dipasang."))?;
        let mut update = updater(&app)?
            .check()
            .await
            .map_err(update_error)?
            .filter(|update| update.version == version)
            .ok_or_else(|| {
                EngineError::new(
                    "versi_berubah",
                    "Versi rilis berubah. Periksa pembaruan kembali.",
                )
            })?;
        update.timeout = Some(Duration::from_secs(300));
        update
            .download_and_install(|_, _| {}, || {})
            .await
            .map_err(update_error)?;
        // macOS mengganti bundel tanpa menutup proses. Windows ditangani oleh installer.
        app.request_restart();
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, version);
        Err(unavailable())
    }
}
