//! Aplikasi desktop Tetituts: runtime engine + adaptor OS + perintah +
//! tray. `runtime.rs` merakit engine, `store.rs` menyimpan konfigurasi dan identitas,
//! `cmd_*.rs` adalah perintah IPC (`tauri::State<'_, Rt>`), `tray.rs` menu bar/tray.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use diagnostics::report as cmd_diagnostics;
use tauri::{generate_handler, Manager};

mod app_rt;
mod cmd_control;
mod cmd_drag;
mod cmd_help;
mod cmd_layout;
mod cmd_net;
mod cmd_pairing;
mod cmd_peers;
mod cmd_settings;
mod cmd_sharing;
mod cmd_state;
mod cmd_update;
#[cfg(feature = "dev-hooks")]
mod dev_hooks;
mod diagnostics;
mod dialogs;
#[cfg(any(windows, target_os = "macos"))]
mod edge_send;
mod hex_arg;
mod identify;
mod ipc;
#[cfg(test)]
mod it_two_runtimes;
mod lifecycle;
mod login;
mod profile;
mod runtime;
#[cfg(feature = "dev-hooks")]
mod selftest_ui;
mod startup;
mod store;
mod support;
#[cfg(test)]
mod testkit;
mod tray;
#[cfg(target_os = "windows")]
mod windows_update;

/// Tauri dan tes izin memakai daftar handler yang sama. `desktop` menambahkan
/// identifikasi monitor untuk Wry. Pemanggil dapat menambahkan perintah dev-hooks.
macro_rules! app_handler {
    (desktop, $emit:ident $(, $extra:path)*) => {
        app_handler!(shared, $emit, identify::identify_monitors $(, $extra)*)
    };
    (shared, $emit:ident $(, $extra:path)*) => {
        $emit![
            cmd_state::app_state,
            cmd_diagnostics::copy_diagnostics,
            cmd_diagnostics::open_log_folder,
            cmd_help::help_text,
            cmd_state::set_listening,
            cmd_state::retry_listening,
            cmd_state::set_controller,
            cmd_state::os_permissions_status,
            cmd_state::os_permissions_request,
            cmd_state::app_reveal_location,
            cmd_state::app_relaunch,
            cmd_update::app_update_info,
            cmd_update::app_open_downloads,
            cmd_update::app_update_check,
            cmd_update::app_update_install,
            cmd_pairing::pairing_open,
            cmd_pairing::pairing_close,
            cmd_pairing::pairing_refresh,
            cmd_pairing::pair_with,
            cmd_pairing::pairing_confirm,
            cmd_peers::peer_connect,
            cmd_peers::peer_disconnect,
            cmd_peers::peer_forget,
            cmd_peers::peer_set_perms,
            cmd_peers::peer_set_options,
            cmd_layout::layout_get,
            cmd_layout::layout_preview,
            cmd_layout::layout_apply,
            cmd_control::focus_set,
            cmd_control::take_over,
            tray::recover_control,
            cmd_control::retry_capture,
            cmd_control::retry_remote_input,
            cmd_control::broadcast_start,
            cmd_control::broadcast_stop,
            cmd_sharing::clipboard_send,
            cmd_sharing::clipboard_pause,
            cmd_sharing::pick_send_files,
            cmd_sharing::files_send,
            cmd_sharing::transfer_answer,
            cmd_sharing::transfer_resolve,
            cmd_sharing::transfer_cancel,
            cmd_net::lan_browse,
            cmd_net::ble_browse,
            cmd_net::tailscale_probe,
            cmd_net::diagnose,
            cmd_settings::retry_autostart,
            cmd_settings::settings_get,
            cmd_settings::settings_set,
            cmd_settings::pick_receive_dir,
            cmd_drag::transfer_drag,
            cmd_sharing::transfer_reveal
            $(, $extra)*
        ]
    };
}

#[cfg(test)]
fn release_command_paths() -> &'static [&'static str] {
    macro_rules! names {
        ($($command:path),+ $(,)?) => {
            &[$(stringify!($command)),+]
        };
    }
    app_handler!(desktop, names)
}

/// Plugin hanya didaftarkan (tanpa pintasan, tanpa autostart aktif, tanpa tray; WS-40).
fn with_plugins<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
}

/// Plugin dan invoke handler aplikasi nyata: perintah, `identify_monitors`, dan
/// `dev_fixtures` (hanya build `dev-hooks`).
fn register(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let builder = with_plugins(builder);
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(feature = "dev-hooks")]
    let builder = builder.invoke_handler(app_handler!(
        desktop,
        generate_handler,
        dev_hooks::dev_fixtures
    ));
    #[cfg(not(feature = "dev-hooks"))]
    let builder = builder.invoke_handler(app_handler!(desktop, generate_handler));
    builder
}

/// Sama dengan [`register`] tetapi tanpa `identify_monitors` (terikat ke runtime Wry)
/// dan tanpa plugin (global-shortcut membutuhkan event loop asli), agar dapat
/// diuji dengan runtime tiruan.
#[cfg(test)]
fn register_for_test<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    #[cfg(feature = "dev-hooks")]
    let builder = builder.invoke_handler(app_handler!(
        shared,
        generate_handler,
        dev_hooks::dev_fixtures
    ));
    #[cfg(not(feature = "dev-hooks"))]
    let builder = builder.invoke_handler(app_handler!(shared, generate_handler));
    builder
}

/// `--self-test <mode> [--report <berkas>]`. Mengembalikan kode keluar bila argumen
/// itu ada (proses harus langsung keluar, tanpa membuka aplikasi); `None` bila tidak ada.
/// Tanpa fitur `dev-hooks`, `--self-test` DITOLAK (kode 2) dan tidak menjalankan apa pun.
fn self_test(args: &[String]) -> Option<i32> {
    let at = args
        .iter()
        .position(|a| a == "--self-test" || a.starts_with("--self-test="))?;
    let (mode, rest) = match args[at].split_once('=') {
        Some((_, mode)) => (Some(mode.to_string()), &args[at + 1..]),
        None => (args.get(at + 1).cloned(), args.get(at + 2..).unwrap_or(&[])),
    };
    #[cfg(not(feature = "dev-hooks"))]
    {
        let _ = (mode, rest);
        eprintln!("Tetituts: --self-test is only available in builds with the dev-hooks feature");
        Some(2)
    }
    #[cfg(feature = "dev-hooks")]
    {
        let report = args
            .iter()
            .position(|a| a == "--report")
            .and_then(|i| args.get(i + 1))
            .map(std::path::PathBuf::from);
        let _ = rest;
        Some(run_self_test(mode.as_deref(), report))
    }
}

#[cfg(feature = "dev-hooks")]
fn run_self_test(mode: Option<&str>, report: Option<std::path::PathBuf>) -> i32 {
    match mode {
        // Webview nyata di thread utama (main), backend palsu dari dev_fixtures; lihat selftest_ui.rs.
        Some("ui") => selftest_ui::run(report, context()),
        Some(mode @ ("input" | "capture" | "clipboard")) => native_self_test(mode, report),
        Some(other) => {
            eprintln!("Tetituts: unknown --self-test mode: {other}");
            2
        }
        None => {
            eprintln!("Tetituts: --self-test requires a mode (input|capture|clipboard|ui)");
            2
        }
    }
}

#[cfg(all(feature = "dev-hooks", target_os = "macos"))]
fn native_self_test(mode: &str, report: Option<std::path::PathBuf>) -> i32 {
    let mode: platform_macos::selftest::Mode = match mode.parse() {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("Tetituts: {message}");
            return 2;
        }
    };
    let report = report.unwrap_or_else(|| {
        std::env::temp_dir().join(format!("tetituts-selftest-{}.json", mode.as_str()))
    });
    platform_macos::selftest::run(mode, &report)
}

#[cfg(all(feature = "dev-hooks", not(target_os = "macos")))]
fn native_self_test(mode: &str, _report: Option<std::path::PathBuf>) -> i32 {
    eprintln!("Tetituts: --self-test {mode} is currently available only on macOS");
    2
}

/// `generate_context!` hanya boleh dipakai sekali per biner (menanam Info.plist); aplikasi dan
/// `--self-test ui` memakai fungsi ini.
fn context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

/// Pelepasan lease dan capture sebelum proses keluar: sekali saja.
fn shutdown_once<R: tauri::Runtime>(handle: &tauri::AppHandle<R>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if let Some(first) = handle.try_state::<startup::FirstWindow>() {
        first.cancel();
    }
    if let Some(lock) = handle.try_state::<profile::ProfileLock>() {
        lock.stop_listening();
    }
    if let Some(rt) = handle.try_state::<app_rt::Rt>() {
        if !DONE.swap(true, Ordering::SeqCst) {
            runtime::shutdown(&rt);
        }
    }
}

fn profile_error(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        error.to_string()
    } else {
        format!("Check that the Tetituts configuration folder is writable, then reopen Tetituts.\n\n{error}")
    }
}

/// Start gagal (keyring ditolak/rusak, folder profil, engine): tampilkan dialog native lalu
/// keluar dengan kode 1, tanpa panik. Bundel tidak punya terminal, jadi pesan harus terlihat.
fn fail_start(app: &tauri::AppHandle, detail: &str) {
    eprintln!("Tetituts: could not start: {detail}");
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    let message = runtime::fatal_message(detail);
    #[cfg(target_os = "linux")]
    dialogs::startup_error(app, &message);
    #[cfg(not(target_os = "linux"))]
    {
        use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
        let handle = app.clone();
        app.dialog()
            .message(message)
            .title("Tetituts")
            .kind(MessageDialogKind::Error)
            .show(move |_| handle.exit(1));
    }
}

// Wry sends a WebviewWindow's native drops as WindowEvent, not the
// WebviewEvent used for child webviews. Only a completed native drop on
// the workspace grants the paths, independently of the JS review event.
fn grant_native_drop<R: tauri::Runtime>(window: &tauri::Window<R>, event: &tauri::WindowEvent) {
    let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event else {
        return;
    };
    if window.label() != tray::MAIN_LABEL {
        return;
    }
    if let Some(rt) = window.try_state::<app_rt::Rt>() {
        rt.selections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_files(paths);
    }
}

/// Drag positions use window units, and the page divides them by its zoom. On
/// macOS WebKit reports a window width of zero, so the page cannot tell that
/// zoom on its own. Send the width at the start of every drag.
fn report_drag_window<R: tauri::Runtime>(window: &tauri::Window<R>, event: &tauri::WindowEvent) {
    use tauri::Emitter;
    let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Enter { .. }) = event else {
        return;
    };
    if window.label() != tray::MAIN_LABEL {
        return;
    }
    if let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
        let width = size.to_logical::<f64>(scale).width;
        let _ = window.emit_to(
            tray::MAIN_LABEL,
            "tetituts://drag-window",
            serde_json::json!({ "width": width }),
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "windows")]
    if let Some(code) = platform_windows::cursor::desktop_process(&args) {
        std::process::exit(code);
    }
    #[cfg(target_os = "windows")]
    if let Some((transaction, repair)) = windows_update::helper_args(&args) {
        match windows_update::run_helper(transaction, repair) {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("Tetituts Windows update helper: {error}");
                std::process::exit(1);
            }
        }
    }
    if let Some(code) = self_test(&args) {
        std::process::exit(code);
    }
    #[cfg(target_os = "windows")]
    let qa_version = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--qa-update-version="))
        .map(str::to_owned);
    #[cfg(target_os = "windows")]
    if qa_version.is_some() && !windows_update::qa_host() {
        eprintln!("Tetituts: Windows updater QA commands require a disposable QA build.");
        std::process::exit(2);
    }
    #[cfg(target_os = "windows")]
    let update_successor = args.iter().any(|arg| arg == windows_update::SUCCESSOR_ARG);
    #[cfg(target_os = "windows")]
    let manual_repair = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--reconcile-windows-manual-install="))
        .map(str::to_owned);
    // Argumen yang ditambahkan macOS/Tauri (mis. `-psn_...`) diabaikan oleh parse_args.
    let allow_raise = !args
        .iter()
        .any(|arg| arg == "--port" || arg.starts_with("--port=") || arg == "--bluetooth-control");
    #[cfg(target_os = "windows")]
    let allow_raise = allow_raise && !update_successor && qa_version.is_none();
    let profile = match profile::parse_args(args) {
        Ok(profile) => profile,
        Err(message) => {
            eprintln!("Tetituts: {message}");
            std::process::exit(2);
        }
    };
    #[cfg(feature = "dev-hooks")]
    let hooks = match dev_hooks::DevHooksEnv::from_env() {
        Ok(hooks) => hooks,
        Err(message) => {
            eprintln!("Tetituts: {message}");
            std::process::exit(2);
        }
    };
    let mut context = context();
    let (first, wait) = startup::FirstWindow::prepare(context.config_mut());
    let builder = startup::with_profile(register(tauri::Builder::default()), profile.clone())
        .manage(first)
        .on_page_load(|view, page| {
            if view.label() == tray::MAIN_LABEL
                && page.url().scheme() != "about"
                && page.event() == tauri::webview::PageLoadEvent::Finished
            {
                view.state::<startup::FirstWindow>().loaded();
            }
        })
        .setup(move |app| {
            let Ok(config_root) = app.path().app_config_dir() else {
                fail_start(app.handle(), "Could not locate the configuration folder. Check your home folder and reopen Tetituts.");
                return Ok(());
            };
            let package = match startup::package(&app.env()) {
                Ok(path) => path,
                Err(message) => {
                    fail_start(app.handle(), message);
                    return Ok(());
                }
            };
            #[cfg(target_os = "windows")]
            {
                let version = app.package_info().version.to_string();
                if let Some(repair_version) = &manual_repair {
                    let status = match windows_update::reconcile_manual(
                        app.handle(),
                        &config_root,
                        &package,
                        repair_version,
                    ) {
                        Ok(()) => 0,
                        Err(error) => {
                            eprintln!(
                                "Tetituts could not reconcile the manual installation: {error}"
                            );
                            2
                        }
                    };
                    app.handle().exit(status);
                    return Ok(());
                }
                match windows_update::startup(
                    app.handle(),
                    &config_root,
                    &package,
                    update_successor,
                ) {
                    Ok(windows_update::Startup::Continue) => {}
                    Ok(windows_update::Startup::Repairing) => {
                        app.handle().exit(0);
                        return Ok(());
                    }
                    Ok(windows_update::Startup::Busy) => {
                        windows_update::qa_report("busy", &version);
                        eprintln!("Tetituts is updating. Wait and try again.");
                        app.handle().exit(2);
                        return Ok(());
                    }
                    Err(error) => {
                        if windows_update::qa_host() {
                            windows_update::qa_report("error", &error.to_string());
                            app.handle().exit(2);
                        } else {
                            fail_start(app.handle(), &error.to_string());
                        }
                        return Ok(());
                    }
                }
            }
            match profile::PackageUse::acquire(
                &config_root,
                &package,
                std::time::Duration::from_secs(2),
            ) {
                Ok(usage) => app.manage(usage),
                Err(e) => {
                    #[cfg(target_os = "windows")]
                    if e.kind() == std::io::ErrorKind::WouldBlock {
                        windows_update::qa_report("busy", &app.package_info().version.to_string());
                        eprintln!("Tetituts is updating. Wait and try again.");
                        app.handle().exit(2);
                        return Ok(());
                    }
                    fail_start(app.handle(), &profile_error(&e));
                    return Ok(());
                }
            };
            let directory = profile.subdir(&config_root);
            let handle = app.handle().clone();
            match profile::ProfileLock::open(
                &directory,
                std::time::Duration::from_secs(2),
                allow_raise,
                move || {
                    let h = handle.clone();
                    let _ = handle.run_on_main_thread(move || startup::FirstWindow::reopen(&h));
                },
            ) {
                Ok(Some(lock)) => app.manage(lock),
                Ok(None) => {
                    if let Some(window) = app.get_webview_window(tray::MAIN_LABEL) {
                        let _ = window.hide();
                    }
                    app.handle().exit(0);
                    return Ok(());
                }
                Err(e) => {
                    fail_start(app.handle(), &profile_error(&e));
                    return Ok(());
                }
            };
            #[cfg(feature = "dev-hooks")]
            {
                let marker = dev_hooks::write_marker(&directory, std::process::id(), &hooks)?;
                eprintln!("Tetituts: test hooks enabled, marker {}", marker.display());
            }
            if profile.name.is_none() {
                app.manage(login::LoginItem(package));
            }
            diagnostics::set_version(&app.package_info().version.to_string());
            #[cfg(feature = "dev-hooks")]
            let started = runtime::start(app.handle(), &profile, &hooks);
            #[cfg(not(feature = "dev-hooks"))]
            let started = runtime::start(app.handle(), &profile);
            if let Err(detail) = started {
                fail_start(app.handle(), &detail);
                return Ok(());
            }
            #[cfg(target_os = "linux")]
            if let Some(window) = app.get_webview_window(tray::MAIN_LABEL) {
                cmd_drag::exclude_own_copies(&window)?;
            }
            #[cfg(target_os = "windows")]
            {
                windows_update::qa_after_start(app.handle().clone(), qa_version.clone());
            }
            // A missing tray must not prevent the window from starting.
            if let Err(e) = tray::install(app.handle()) {
                eprintln!("Tetituts: system tray icon unavailable: {e}");
                if let Some(rt) = app.try_state::<app_rt::Rt>() {
                    rt.startup_notices
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((NOTICE_NO_TRAY, NO_TRAY_MESSAGE.into()));
                }
            }
            if let Some(wait) = wait {
                startup::FirstWindow::show_when_ready(app.handle(), wait);
            }
            Ok(())
        })
        .on_window_event(grant_native_drop)
        .on_window_event(report_drag_window)
        .on_window_event(|window, event| {
            let tauri::WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };
            let app = window.app_handle();
            if window.label() != tray::MAIN_LABEL || app.try_state::<app_rt::Rt>().is_none() {
                return;
            }
            api.prevent_close();
            app.state::<startup::FirstWindow>().cancel();
            if tray::can_reopen(app) {
                if let Err(err) = window.hide() {
                    eprintln!("Tetituts: could not hide the window: {err}");
                } else {
                    #[cfg(target_os = "macos")]
                    let _ = app.set_dock_visibility(false);
                }
            } else {
                // A Linux desktop without a tray can leave the user with
                // no way to quit. Release inputs through the normal Quit path.
                #[cfg(target_os = "linux")]
                app.exit(0);
                #[cfg(not(target_os = "linux"))]
                let _ = window.minimize();
            }
        });
    // Galat setup (mis. jendela config gagal dibuat): pesan + kode keluar 1, tanpa panik.
    let app = match builder.build(context) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("Tetituts: could not run the application: {e}");
            std::process::exit(1);
        }
    };
    app.run(|handle, event| match event {
        // Release active leases and capture once on every exit path.
        tauri::RunEvent::ExitRequested { .. } => shutdown_once(handle),
        tauri::RunEvent::Exit => shutdown_once(handle),
        // Klik ikon Dock saat jendela utama tersembunyi (ditutup = disembunyikan). Tidak
        // saat dialog fatal terbuka (`fail_start`, tanpa `Rt`): jendela itu tak berfungsi.
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => startup::FirstWindow::reopen(handle),
        _ => {}
    });
}

const APP_ID: &str = "local.tetituts.desktop";
const QA_ID: &str = "local.tetituts.desktop.qa";
const QA_TITLE: &str = "Tetituts QA";

fn app_title(identifier: &str) -> &'static str {
    if identifier == QA_ID {
        QA_TITLE
    } else {
        "Tetituts"
    }
}

/// Kode dan pesan Notice bila ikon tray gagal dipasang (khusus desktop).
const NOTICE_NO_TRAY: &str = "tray";
#[cfg(target_os = "linux")]
const NO_TRAY_MESSAGE: &str =
    "The system tray is unavailable. Closing the window quits Tetituts. Leave it open to keep sharing.";
#[cfg(not(target_os = "linux"))]
const NO_TRAY_MESSAGE: &str =
    "The system tray icon is unavailable. Reopen Tetituts from the Dock or taskbar.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime};

    #[test]
    fn package_update_policy_uses_the_active_profile_from_first_launch() {
        for (args, expected) in [
            (vec![], "default"),
            (vec!["--profile=Office".to_owned()], "office"),
        ] {
            let profile = profile::parse_args(args).unwrap();
            let app = startup::with_profile(register_for_test(mock_builder()), profile)
                .build(mock_context(noop_assets()))
                .unwrap();
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();
            let info = invoke(&webview, "app_update_info", json!({})).unwrap();
            assert_eq!(info["profile"], expected);
        }
    }

    #[test]
    fn public_downloads_are_only_available_to_regular_manual_installations() {
        for identifier in [APP_ID, QA_ID, "other"] {
            let mut context = mock_context(noop_assets());
            context.config_mut().identifier = identifier.into();
            let app = startup::with_profile(register_for_test(mock_builder()), Default::default())
                .build(context)
                .unwrap();
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();
            let info = invoke(&webview, "app_update_info", json!({})).unwrap();
            assert_eq!(info["enabled"], false);
            if identifier == APP_ID {
                assert_eq!(
                    info["download_page"],
                    "https://github.com/rutofui/Tetituts/releases/latest"
                );
            } else {
                assert!(info.get("download_page").is_none());
                let error = invoke(&webview, "app_open_downloads", json!({})).unwrap_err();
                assert_eq!(error, not_available());
            }
        }
    }

    #[cfg(not(feature = "dev-hooks"))]
    #[test]
    fn packaged_ui_contains_main_assets_and_excludes_selftest() {
        let context = context();
        let assets = context.assets();
        for path in ["index.html", "app.js", "style/base.css"] {
            assert!(
                assets
                    .get(&path.into())
                    .is_some_and(|data| !data.is_empty()),
                "aset UI kosong atau hilang: {path}"
            );
        }
        for (key, _) in assets.iter() {
            let path = key.trim_start_matches('/');
            assert!(!path.starts_with("selftest."), "self-test page in release");
            assert_ne!(path, "lib/fixtures.js", "UI fixtures in release");
            assert_ne!(
                path, "lib/native-ipc.js",
                "native transport must ship only at lib/ipc.js"
            );
        }
        let ipc = assets
            .get(&"lib/ipc.js".into())
            .expect("missing IPC module");
        let source = std::str::from_utf8(&ipc).unwrap();
        assert_eq!(source, include_str!("../ui/lib/native-ipc.js"));
        for test_api in [
            "useFake",
            "useReal",
            "fake.listeners",
            "dev_fixtures",
            "function emit(",
        ] {
            assert!(
                !source.contains(test_api),
                "test transport in release: {test_api}"
            );
        }
        assert!(assets.get(&"indicator.html".into()).is_none());
    }

    /// Runtime tanpa engine: semua `Rt::call` menghasilkan `belum_tersedia`.
    fn idle_rt() -> app_rt::Rt {
        app_rt::Rt {
            engine: tetituts::engine::api::EngineHandle::disconnected(),
            last_state: Default::default(),
            perms: app_rt::SharedPerms::new(Box::new(tetituts::testkit::GrantedPermissions::new())),
            emit: std::sync::Arc::new(|_, _| {}),
            profile_dir: std::path::PathBuf::new(),
            sharing: true,
            selections: Default::default(),
            diagnostics: Default::default(),
            startup_notices: Default::default(),
        }
    }

    #[test]
    fn only_the_completed_main_window_drop_grants_exact_paths_once() {
        use tauri::{DragDropEvent, PhysicalPosition, WindowEvent};
        let app = mock_builder()
            .manage(idle_rt())
            .build(mock_context(noop_assets()))
            .unwrap();
        let make_window = |label| {
            tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .unwrap()
                .as_ref()
                .window()
        };
        let window = make_window("main");
        let other = make_window("indicator");
        let paths = vec![std::env::temp_dir().join("Téti #1 %20 — 仕事.txt")];
        let take = || {
            app.state::<app_rt::Rt>()
                .selections
                .lock()
                .unwrap()
                .take_files(&paths)
        };
        let position = PhysicalPosition::new(42.0, 24.0);
        let drop = WindowEvent::DragDrop(DragDropEvent::Drop {
            paths: paths.clone(),
            position,
        });
        grant_native_drop(&other, &drop);
        grant_native_drop(
            &window,
            &WindowEvent::DragDrop(DragDropEvent::Enter {
                paths: paths.clone(),
                position,
            }),
        );
        grant_native_drop(
            &window,
            &WindowEvent::DragDrop(DragDropEvent::Over { position }),
        );
        grant_native_drop(&window, &WindowEvent::DragDrop(DragDropEvent::Leave));
        assert!(take().is_none());
        grant_native_drop(
            &window,
            &WindowEvent::DragDrop(DragDropEvent::Drop {
                paths: vec![paths[0].clone(), "relative".into()],
                position,
            }),
        );
        assert!(take().is_none());
        grant_native_drop(&window, &drop);
        assert!(take().is_some());
        assert!(take().is_none());
    }

    #[test]
    fn every_drag_over_the_main_window_reports_its_width_once() {
        use tauri::{DragDropEvent, Listener, PhysicalPosition, WindowEvent};
        let app = mock_builder().build(mock_context(noop_assets())).unwrap();
        let make_window = |label| {
            tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .unwrap()
                .as_ref()
                .window()
        };
        let (window, other) = (make_window("main"), make_window("indicator"));
        let (tx, rx) = std::sync::mpsc::channel();
        app.listen_any("tetituts://drag-window", move |event| {
            tx.send(serde_json::from_str::<Value>(event.payload()).unwrap())
                .unwrap();
        });
        let position = PhysicalPosition::new(42.0, 24.0);
        let enter = || {
            WindowEvent::DragDrop(DragDropEvent::Enter {
                paths: Vec::new(),
                position,
            })
        };
        report_drag_window(&other, &enter());
        report_drag_window(
            &window,
            &WindowEvent::DragDrop(DragDropEvent::Over { position }),
        );
        report_drag_window(&window, &WindowEvent::DragDrop(DragDropEvent::Leave));
        assert!(rx.try_recv().is_err());
        report_drag_window(&window, &enter());
        let expected = window
            .inner_size()
            .unwrap()
            .to_logical::<f64>(window.scale_factor().unwrap());
        assert_eq!(rx.try_recv().unwrap()["width"], expected.width);
        assert!(rx.try_recv().is_err());
    }

    fn call(cmd: &str, args: Value) -> Result<Value, Value> {
        let rt = idle_rt();
        rt.selections
            .lock()
            .unwrap()
            .add_files(&[std::env::temp_dir().join("a")]);
        rt.selections
            .lock()
            .unwrap()
            .choose_dir(std::env::temp_dir().join("r"));
        let app = register_for_test(mock_builder())
            .manage(rt)
            .build(mock_context(noop_assets()))
            .expect("aplikasi tiruan");
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("jendela tiruan");
        invoke(&webview, cmd, args)
    }

    fn invoke(
        webview: &tauri::WebviewWindow<MockRuntime>,
        cmd: &str,
        args: Value,
    ) -> Result<Value, Value> {
        get_ipc_response::<tauri::WebviewWindow<MockRuntime>>(
            webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: webview.url().unwrap(),
                body: tauri::ipc::InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
        .map_err(|mut err| {
            // Pesan `belum_tersedia` berbeda per perintah; yang dibandingkan adalah kodenya.
            if err["code"] == "belum_tersedia" {
                err["message"] = json!("The engine is unavailable.");
            }
            err
        })
    }

    #[test]
    fn startup_notices_reach_only_the_main_window_once() {
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
        let rec = events.clone();
        let rt = app_rt::Rt {
            emit: std::sync::Arc::new(move |name, payload| {
                rec.lock().unwrap().push((name.to_string(), payload))
            }),
            ..idle_rt()
        };
        rt.startup_notices
            .lock()
            .unwrap()
            .push((NOTICE_NO_TRAY, NO_TRAY_MESSAGE.into()));
        let app = register_for_test(mock_builder())
            .manage(rt)
            .build(mock_context(noop_assets()))
            .expect("aplikasi tiruan");
        let window = |label: &str| {
            tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .expect("jendela tiruan")
        };
        let notices = || events.lock().unwrap().clone();
        let _ = invoke(&window("auxiliary"), "app_state", json!({}));
        assert!(notices().is_empty());
        let main = window(tray::MAIN_LABEL);
        let _ = invoke(&main, "app_state", json!({}));
        let _ = invoke(&main, "app_state", json!({}));
        let got = notices();
        assert_eq!(got.len(), 1, "sekali saja: {got:?}");
        assert_eq!(got[0].0, app_rt::EV_NOTICE);
        assert_eq!(got[0].1["type"], "notice");
        assert_eq!(got[0].1["code"], "tray");
        assert_eq!(got[0].1["message"], NO_TRAY_MESSAGE);
    }

    fn not_available() -> Value {
        json!({ "code": "belum_tersedia", "message": "The engine is unavailable." })
    }

    #[test]
    fn app_state_returns_not_available() {
        assert_eq!(call("app_state", json!({})).unwrap_err(), not_available());
    }

    #[test]
    fn snake_case_arguments_are_accepted_and_camel_case_is_not() {
        let peer = "aa".repeat(32);
        let before = json!({ "auto_connect": false, "swap_ctrl_cmd": false });
        let ok = json!({
            "peer": peer, "auto_connect": true, "swap_ctrl_cmd": false, "before": before
        });
        assert_eq!(call("peer_set_options", ok).unwrap_err(), not_available());
        let files = json!({
            "peer": peer, "files": { "edge_send": true, "accept_direct": false },
            "before": { "files": {} }
        });
        assert_eq!(
            call("peer_set_options", files).unwrap_err(),
            not_available()
        );
        let camel = json!({
            "peer": peer, "autoConnect": true, "swapCtrlCmd": false, "before": before
        });
        let err = call("peer_set_options", camel).unwrap_err();
        assert_ne!(
            err,
            not_available(),
            "argumen camelCase harus ditolak: {err}"
        );
        let missing = call("peer_set_options", json!({ "peer": peer })).unwrap_err();
        assert_ne!(missing, not_available());
    }

    #[test]
    fn peer_writes_without_the_reviewed_group_never_reach_the_actor() {
        let peer = "aa".repeat(32);
        let perms = tetituts::proto::Perms::default();
        for (command, args) in [
            ("peer_set_perms", json!({ "peer": peer, "perms": perms })),
            (
                "peer_set_perms",
                json!({ "peer": peer, "perms": perms, "before": { "control": true } }),
            ),
            (
                "peer_set_options",
                json!({ "peer": peer, "auto_connect": true, "swap_ctrl_cmd": false }),
            ),
            (
                "peer_set_options",
                json!({ "peer": peer, "files": {}, "before": { "auto_connect": true, "swap_ctrl_cmd": false } }),
            ),
        ] {
            assert_ne!(call(command, args).unwrap_err(), not_available());
        }
    }

    #[test]
    fn diagnose_takes_a_string_endpoint_not_an_endpoint_object() {
        // Kontrak beku: EngineCommand::Diagnose { endpoint: String }, event_diagnosis.json.
        for ok in [
            "192.0.2.1:24832",
            "192.0.2.1",
            "mac-mini.local",
            "host.tailnet.ts.net:24832",
        ] {
            assert_eq!(
                call("diagnose", json!({ "endpoint": ok })).unwrap_err(),
                not_available(),
                "{ok}"
            );
        }
        assert_eq!(
            call(
                "diagnose",
                json!({ "endpoint": "mac.local", "request_id": 17 })
            )
            .unwrap_err(),
            not_available()
        );
        for bad in [
            json!({ "endpoint": "mac.local", "request_id": 0 }),
            json!({ "endpoint": "mac.local", "request_id": 1u64 << 53 }),
            json!({ "endpoint": "mac.local", "request_id": "17" }),
            json!({ "endpoint": { "type": "ip", "value": "192.0.2.1" } }),
            json!({ "endpoint": { "type": "ble", "value": "aa" } }),
            json!({ "endpoint": 24832 }),
            json!({}),
        ] {
            let err = call("diagnose", bad.clone()).unwrap_err();
            assert_ne!(err, not_available(), "harus ditolak: {bad}");
        }
    }

    #[test]
    fn peer_and_offer_ids_are_validated_hex() {
        let peer = "ab".repeat(32);
        let offer = "cd".repeat(16);
        assert_eq!(
            call("peer_connect", json!({ "peer": peer })).unwrap_err(),
            not_available()
        );
        assert_eq!(
            call("transfer_cancel", json!({ "offer": offer })).unwrap_err(),
            not_available()
        );
        for bad in [
            "aa",
            "AB".repeat(32).as_str(),
            "zz".repeat(32).as_str(),
            offer.as_str(),
        ] {
            for cmd in ["peer_connect", "peer_forget", "clipboard_send"] {
                let err = call(cmd, json!({ "peer": bad })).unwrap_err();
                assert_ne!(err, not_available(), "{cmd} harus menolak peer {bad:?}");
            }
        }
        for bad in ["aa", peer.as_str(), "CD".repeat(16).as_str()] {
            let err = call("transfer_cancel", json!({ "offer": bad })).unwrap_err();
            assert_ne!(err, not_available(), "harus menolak offer {bad:?}");
        }
    }

    #[test]
    fn os_permissions_request_validates_perm_kind() {
        for ok in [
            "post_events",
            "listen_events",
            "accessibility",
            "local_network",
            "bluetooth",
            "pasteboard",
        ] {
            // Izin OS dilayani adaptor bersama (`Rt.perms`), bukan engine: berhasil.
            assert_eq!(
                call("os_permissions_request", json!({ "which": ok })).unwrap(),
                Value::Null,
                "{ok}"
            );
        }
        for bad in ["Accessibility", "camera", ""] {
            let err = call("os_permissions_request", json!({ "which": bad })).unwrap_err();
            assert_ne!(err, not_available(), "harus ditolak: {bad}");
        }
    }

    #[test]
    fn every_k5_command_is_registered_and_not_available() {
        let peer = "11".repeat(32);
        let perms = json!({ "control": false, "broadcast": false, "clip_read": false,
            "clip_write": false, "files_send": false, "files_receive": false });
        let ip = json!({ "type": "ip", "value": "192.0.2.1" });
        let cases: Vec<(&str, Value)> = vec![
            ("app_state", json!({})),
            ("set_listening", json!({ "on": true })),
            ("retry_listening", json!({ "target": { "port": 25101 } })),
            ("retry_listening", json!({ "target": "bluetooth" })),
            ("set_controller", json!({ "on": false })),
            ("os_permissions_status", json!({})),
            (
                "os_permissions_request",
                json!({ "which": "accessibility" }),
            ),
            ("app_reveal_location", json!({})),
            ("app_relaunch", json!({})),
            ("pairing_open", json!({})),
            ("pairing_close", json!({})),
            ("pairing_refresh", json!({})),
            ("pair_with", json!({ "endpoint": ip })),
            (
                "pairing_confirm",
                json!({ "attempt": 1, "accept": true, "perms": perms, "make_controller": false }),
            ),
            ("peer_connect", json!({ "peer": peer })),
            ("peer_disconnect", json!({ "peer": peer })),
            ("peer_forget", json!({ "peer": peer })),
            (
                "peer_set_perms",
                json!({ "peer": peer, "perms": perms, "before": perms }),
            ),
            (
                "peer_set_options",
                json!({
                    "peer": peer, "auto_connect": true, "swap_ctrl_cmd": false,
                    "before": { "auto_connect": false, "swap_ctrl_cmd": false }
                }),
            ),
            ("layout_get", json!({})),
            (
                "layout_preview",
                json!({ "req": 1, "doc": serde_json::to_value(tetituts::layout_doc::LayoutDoc::default()).unwrap() }),
            ),
            (
                "layout_apply",
                json!({ "doc": serde_json::to_value(tetituts::layout_doc::LayoutDoc::default()).unwrap() }),
            ),
            ("focus_set", json!({ "target": { "type": "local" } })),
            ("take_over", json!({})),
            ("recover_control", json!({})),
            ("retry_capture", json!({})),
            ("retry_remote_input", json!({})),
            (
                "broadcast_start",
                json!({ "members": [{ "peer": peer, "monitor": 0 }], "mode": "both" }),
            ),
            ("broadcast_stop", json!({})),
            ("clipboard_send", json!({ "peer": peer })),
            ("clipboard_pause", json!({ "on": true })),
            (
                "files_send",
                json!({ "peer": peer, "paths": [std::env::temp_dir().join("a")] }),
            ),
            (
                "transfer_answer",
                json!({ "offer": "22".repeat(16), "accept": true, "token": "1" }),
            ),
            (
                "transfer_resolve",
                json!({ "offer": "22".repeat(16), "actions": [{ "entry": "a", "action": { "type": "skip" } }] }),
            ),
            ("transfer_cancel", json!({ "offer": "22".repeat(16) })),
            ("lan_browse", json!({ "on": true })),
            ("ble_browse", json!({ "on": true })),
            ("tailscale_probe", json!({})),
            ("diagnose", json!({ "endpoint": "192.0.2.1:24832" })),
            ("retry_autostart", json!({})),
            ("settings_get", json!({})),
            (
                "settings_set",
                json!({ "settings": serde_json::to_value(tetituts::engine::api::Settings::secure_defaults("Uji", 24832, std::env::temp_dir().join("r"))).unwrap() }),
            ),
            ("pick_send_files", json!({})),
            ("pick_receive_dir", json!({})),
            ("transfer_reveal", json!({ "offer": "22".repeat(16) })),
            (
                "transfer_drag",
                json!({ "offer": "22".repeat(16), "peer": "11".repeat(32), "entry": "a" }),
            ),
        ];
        assert_eq!(cases.len(), 46);
        for (cmd, args) in cases {
            if cmd.starts_with("os_permissions_") {
                continue; // dilayani adaptor izin bersama (Rt.perms), bukan engine
            }
            if matches!(
                cmd,
                "pick_send_files"
                    | "pick_receive_dir"
                    | "transfer_reveal"
                    | "transfer_drag"
                    | "app_reveal_location"
                    | "app_relaunch"
            ) {
                continue; // memanggil dialog/aksi OS atau AppHandle di luar runtime tiruan
            }
            assert_eq!(call(cmd, args).unwrap_err(), not_available(), "{cmd}");
        }
    }

    #[cfg(not(feature = "dev-hooks"))]
    #[test]
    fn dev_fixtures_is_not_registered_without_dev_hooks() {
        let err = call("dev_fixtures", json!({})).unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }

    #[cfg(feature = "dev-hooks")]
    #[test]
    fn dev_fixtures_is_registered_with_dev_hooks() {
        let value = call("dev_fixtures", json!({})).unwrap();
        assert_eq!(value["state"]["me"]["port"], 24832);
        let events = value["events"].as_object().unwrap();
        assert!(events.contains_key("diagnosis_failed"));
        assert!(events.contains_key("event_state"));
    }

    #[cfg(not(feature = "dev-hooks"))]
    #[test]
    fn self_test_is_rejected_without_dev_hooks() {
        for mode in ["input", "capture", "clipboard", "ui", "bogus"] {
            let args = vec!["--self-test".to_string(), mode.to_string()];
            assert_eq!(self_test(&args), Some(2), "{mode}");
        }
        assert_eq!(self_test(&["--self-test=input".to_string()]), Some(2));
    }

    #[test]
    fn self_test_is_absent_without_the_flag() {
        assert_eq!(self_test(&["--profile".to_string(), "a".to_string()]), None);
        assert_eq!(self_test(&[]), None);
    }

    #[cfg(feature = "dev-hooks")]
    #[test]
    fn self_test_rejects_bad_modes_with_dev_hooks() {
        assert_eq!(self_test(&["--self-test".to_string()]), Some(2));
        assert_eq!(self_test(&["--self-test".into(), "bogus".into()]), Some(2));
    }

    #[cfg(not(feature = "dev-hooks"))]
    #[test]
    fn selftest_ui_report_is_not_registered_without_dev_hooks() {
        let err = call("selftest_ui_report", json!({ "report": {} })).unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }
}
