use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use tauri::{Manager, WebviewWindow};
use tetituts::layout::{Availability, Geometry, Monitor, MonitorId, Rect};

mod cmd_control;
mod cmd_layout;
mod cmd_net;
mod cmd_pairing;
mod cmd_peers;
mod cmd_settings;
mod cmd_sharing;
mod cmd_state;
#[cfg(feature = "dev-hooks")]
#[allow(dead_code)]
mod dev_hooks;
mod hex_arg;
mod identify;
mod lan;
#[cfg(target_os = "macos")]
mod macos_input;
mod peer;
// Dipakai WS-40; sementara hanya `parse_args` yang dipanggil.
#[allow(dead_code)]
mod profile;
#[cfg(target_os = "windows")]
mod windows_input;
#[cfg(target_os = "linux")]
mod x11_input;

const MAP_WIDTH: i64 = 900;
const MAP_HEIGHT: i64 = 500;

#[derive(Serialize)]
struct ScreenCard {
    id: usize,
    pc: &'static str,
    name: String,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

#[derive(Serialize)]
struct Layout {
    topology: String,
    monitors: Vec<ScreenCard>,
}

#[derive(Deserialize, Serialize)]
struct Placement {
    topology: String,
    x: i64,
    y: i64,
}

fn config_path(window: &WebviewWindow) -> Result<PathBuf, String> {
    window
        .path()
        .app_config_dir()
        .map(|directory| directory.join("layout.json"))
        .map_err(|error| format!("Folder konfigurasi tidak tersedia: {error}"))
}

fn monitor_layout(window: &WebviewWindow) -> Result<Layout, String> {
    let screens: Vec<_> = identify::ordered_monitors(window)?
        .into_iter()
        .map(|monitor| {
            (
                i64::from(monitor.position().x),
                i64::from(monitor.position().y),
                i64::from(monitor.size().width),
                i64::from(monitor.size().height),
            )
        })
        .collect();
    let Some(left) = screens.first().map(|screen| screen.0) else {
        return Err("Tidak ada monitor aktif yang terdeteksi.".into());
    };
    let top = screens.iter().map(|screen| screen.1).min().unwrap();
    let right = screens.iter().map(|&(x, _, w, _)| x + w).max().unwrap();
    let bottom = screens.iter().map(|&(_, y, _, h)| y + h).max().unwrap();
    let scale = (700.0 / (right - left) as f64).min(360.0 / (bottom - top) as f64);
    let map = |coordinate: i64| (coordinate as f64 * scale).round() as i64;
    let topology = format!("{screens:?}");
    let monitors = screens
        .into_iter()
        .enumerate()
        .map(|(index, (x, y, w, h))| ScreenCard {
            id: index + 1,
            pc: "local",
            name: format!("{w} × {h} px"),
            x: map(x - left),
            y: map(y - top),
            w: map(x + w - left) - map(x - left),
            h: map(y + h - top) - map(y - top),
        })
        .collect();
    Ok(Layout { topology, monitors })
}

fn place(layout: &mut Layout, x: i64, y: i64) -> Result<(), String> {
    if !(0..MAP_WIDTH).contains(&x) || !(0..MAP_HEIGHT).contains(&y) {
        return Err("Posisi berada di luar area peta.".into());
    }
    let monitors = layout.monitors.iter().map(|card| Monitor {
        id: MonitorId {
            device: card.pc.into(),
            monitor: card.id.to_string(),
        },
        rect: Some(Rect {
            x: card.x + x,
            y: card.y + y,
            width: card.w,
            height: card.h,
        }),
        availability: Availability::Online,
    });
    if layout
        .monitors
        .iter()
        .any(|card| card.x + x + card.w > MAP_WIDTH || card.y + y + card.h > MAP_HEIGHT)
    {
        return Err("Sebagian monitor berada di luar area peta.".into());
    }
    Geometry::new(monitors.collect())
        .map_err(|error| format!("Tata letak tidak valid: {error:?}"))?;
    for card in &mut layout.monitors {
        card.x += x;
        card.y += y;
    }
    Ok(())
}

#[tauri::command]
fn get_layout(window: WebviewWindow) -> Result<Layout, String> {
    let mut layout = monitor_layout(&window)?;
    if let Ok(bytes) = fs::read(config_path(&window)?) {
        if let Ok(saved) = serde_json::from_slice::<Placement>(&bytes) {
            if saved.topology == layout.topology && place(&mut layout, saved.x, saved.y).is_ok() {
                eprintln!(
                    "Tetituts: {} monitor terdeteksi, posisi dipulihkan",
                    layout.monitors.len()
                );
                return Ok(layout);
            }
        }
    }
    place(&mut layout, 80, 70)?;
    eprintln!("Tetituts: {} monitor terdeteksi", layout.monitors.len());
    Ok(layout)
}

#[tauri::command]
fn save_layout(window: WebviewWindow, topology: String, x: i64, y: i64) -> Result<Layout, String> {
    let mut layout = monitor_layout(&window)?;
    if layout.topology != topology {
        return Err("Susunan monitor berubah. Klik Muat ulang monitor.".into());
    }
    place(&mut layout, x, y)?;
    let path = config_path(&window)?;
    let directory = path.parent().ok_or("Folder konfigurasi tidak tersedia.")?;
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &Placement { topology, x, y })?;
        file.flush()?;
        file.persist(&path)?;
        Ok(())
    };
    write().map_err(|error| format!("Tata letak gagal disimpan: {error}"))?;
    Ok(layout)
}

/// Seluruh perintah K-5 (kerangka) ditambah `$extra` (perintah lama yang terikat ke
/// runtime Wry, dan `dev_fixtures` pada build `dev-hooks`). Satu daftar K-5 untuk
/// aplikasi nyata dan tes runtime tiruan.
macro_rules! app_handler {
    ($($extra:path),*) => {
        tauri::generate_handler![
            cmd_state::app_state,
            cmd_state::set_listening,
            cmd_state::set_controller,
            cmd_state::os_permissions_status,
            cmd_state::os_permissions_request,
            cmd_pairing::pairing_open,
            cmd_pairing::pairing_close,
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
            cmd_control::broadcast_start,
            cmd_control::broadcast_stop,
            cmd_sharing::clipboard_send,
            cmd_sharing::clipboard_pause,
            cmd_sharing::files_send,
            cmd_sharing::transfer_answer,
            cmd_sharing::transfer_resolve,
            cmd_sharing::transfer_cancel,
            cmd_net::lan_browse,
            cmd_net::ble_browse,
            cmd_net::tailscale_probe,
            cmd_net::diagnose,
            cmd_settings::settings_get,
            cmd_settings::settings_set,
            cmd_settings::pick_receive_dir
            $(, $extra)*
        ]
    };
}

/// Plugin hanya didaftarkan (tanpa pintasan, tanpa autostart aktif, tanpa tray; WS-40).
fn with_plugins<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
}

/// Plugin dan invoke handler aplikasi nyata. Perintah lama (`get_layout`,
/// `save_layout`, `peer::*`, `lan::lan_devices`, `identify::identify_monitors`)
/// tidak berubah; `dev_fixtures` hanya ada pada build `dev-hooks`.
fn register(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let builder = with_plugins(builder);
    #[cfg(feature = "dev-hooks")]
    let builder = builder.invoke_handler(app_handler![
        get_layout,
        save_layout,
        peer::device_identity,
        peer::start_peer,
        peer::stop_peer,
        peer::peer_status,
        peer::send_test_input,
        lan::lan_devices,
        identify::identify_monitors,
        dev_hooks::dev_fixtures
    ]);
    #[cfg(not(feature = "dev-hooks"))]
    let builder = builder.invoke_handler(app_handler![
        get_layout,
        save_layout,
        peer::device_identity,
        peer::start_peer,
        peer::stop_peer,
        peer::peer_status,
        peer::send_test_input,
        lan::lan_devices,
        identify::identify_monitors
    ]);
    builder
}

/// Sama dengan [`register`] tetapi tanpa perintah lama (terikat ke runtime Wry)
/// dan tanpa plugin (global-shortcut membutuhkan event loop asli), agar dapat
/// diuji dengan runtime tiruan.
#[cfg(test)]
fn register_for_test<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    #[cfg(feature = "dev-hooks")]
    let builder = builder.invoke_handler(app_handler![dev_hooks::dev_fixtures]);
    #[cfg(not(feature = "dev-hooks"))]
    let builder = builder.invoke_handler(app_handler![]);
    builder
}

fn main() {
    // Argumen yang ditambahkan macOS/Tauri (mis. `-psn_...`) diabaikan oleh parse_args.
    let profile = match profile::parse_args(std::env::args().skip(1)) {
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
    register(tauri::Builder::default())
        .manage(peer::DeviceRuntime::default())
        .manage(lan::LanRuntime::default())
        .manage(profile.clone())
        .setup(move |app| {
            #[cfg(feature = "dev-hooks")]
            {
                let base = app.path().app_config_dir()?;
                let directory = profile.subdir(&base);
                let marker = dev_hooks::write_marker(&directory, std::process::id(), &hooks)?;
                eprintln!("Tetituts: kait uji aktif, penanda {}", marker.display());
            }
            #[cfg(target_os = "macos")]
            eprintln!(
                "Tetituts: izin pengiriman input macOS {}",
                if macos_input::can_post() {
                    "tersedia"
                } else {
                    "belum tersedia"
                }
            );
            let _ = app;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let runtime = window.state::<peer::DeviceRuntime>();
                if runtime.has_active_session() {
                    api.prevent_close();
                    let _ = runtime.request_stop();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("gagal menjalankan Tetituts")
        .run(|handle, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                let runtime = handle.state::<peer::DeviceRuntime>();
                if runtime.has_active_session() {
                    api.prevent_exit();
                    let _ = runtime.request_stop();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime};

    fn call(cmd: &str, args: Value) -> Result<Value, Value> {
        let app = register_for_test(mock_builder())
            .build(mock_context(noop_assets()))
            .expect("aplikasi tiruan");
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("jendela tiruan");
        get_ipc_response::<tauri::WebviewWindow<MockRuntime>>(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    fn not_available() -> Value {
        json!({ "code": "belum_tersedia", "message": "engine belum tersedia" })
    }

    #[test]
    fn app_state_returns_not_available() {
        assert_eq!(call("app_state", json!({})).unwrap_err(), not_available());
    }

    #[test]
    fn snake_case_arguments_are_accepted_and_camel_case_is_not() {
        let peer = "aa".repeat(32);
        let ok = json!({ "peer": peer, "auto_connect": true, "swap_ctrl_cmd": false });
        assert_eq!(call("peer_set_options", ok).unwrap_err(), not_available());
        let camel = json!({ "peer": peer, "autoConnect": true, "swapCtrlCmd": false });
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
        for bad in [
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
            assert_eq!(
                call("os_permissions_request", json!({ "which": ok })).unwrap_err(),
                not_available(),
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
            ("set_controller", json!({ "on": false })),
            ("os_permissions_status", json!({})),
            (
                "os_permissions_request",
                json!({ "which": "accessibility" }),
            ),
            ("pairing_open", json!({})),
            ("pairing_close", json!({})),
            ("pair_with", json!({ "endpoint": ip })),
            (
                "pairing_confirm",
                json!({ "attempt": 1, "accept": true, "perms": perms, "make_controller": false }),
            ),
            ("peer_connect", json!({ "peer": peer })),
            ("peer_disconnect", json!({ "peer": peer })),
            ("peer_forget", json!({ "peer": peer })),
            ("peer_set_perms", json!({ "peer": peer, "perms": perms })),
            (
                "peer_set_options",
                json!({ "peer": peer, "auto_connect": true, "swap_ctrl_cmd": false }),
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
            (
                "broadcast_start",
                json!({ "members": [{ "peer": peer, "monitor": 0 }], "mode": "both" }),
            ),
            ("broadcast_stop", json!({})),
            ("clipboard_send", json!({ "peer": peer })),
            ("clipboard_pause", json!({ "on": true })),
            ("files_send", json!({ "peer": peer, "paths": ["/tmp/a"] })),
            (
                "transfer_answer",
                json!({ "offer": "22".repeat(16), "accept": true }),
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
            ("settings_get", json!({})),
            (
                "settings_set",
                json!({ "settings": serde_json::to_value(tetituts::engine::api::Settings::default()).unwrap() }),
            ),
            ("pick_receive_dir", json!({})),
        ];
        assert_eq!(cases.len(), 34);
        for (cmd, args) in cases {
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
        assert_eq!(value["events"].as_object().unwrap().len(), 14);
    }

    #[test]
    fn group_placement_preserves_monitor_spacing_and_rejects_outside_map() {
        let mut layout = Layout {
            topology: "two monitors".into(),
            monitors: [0, 300]
                .into_iter()
                .enumerate()
                .map(|(index, x)| ScreenCard {
                    id: index + 1,
                    pc: "local",
                    name: format!("Monitor {}", index + 1),
                    x,
                    y: 0,
                    w: 300,
                    h: 200,
                })
                .collect(),
        };

        assert!(place(&mut layout, 301, 30).is_err());
        assert_eq!(layout.monitors[0].x, 0);
        assert_eq!(layout.monitors[1].x, 300);

        place(&mut layout, 80, 70).unwrap();
        assert_eq!((layout.monitors[0].x, layout.monitors[0].y), (80, 70));
        assert_eq!((layout.monitors[1].x, layout.monitors[1].y), (380, 70));
    }
}
