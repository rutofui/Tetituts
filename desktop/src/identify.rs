//! Identifikasi monitor. Nomor dan urutan monitor lokal berasal dari
//! model tata letak engine (`LayoutView.detected`, entri `self`, urutan `MonitorProvider`),
//! bukan dari urutan monitor Tauri; monitor Tauri hanya dicocokkan untuk menaruh jendela.
//! Nomor `i + 1` sama dengan label lokal `Identify` di engine (`identify_plan`), dan peer
//! menerima `EngineCommand::Identify` untuk lanjutan penomoran. Boleh berjalan saat terhubung.

use crate::app_rt::Rt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tetituts::engine::api::{DeviceRef, EngineCommand, EngineError, Reply};
use tetituts::proto::MonitorInfo;

const MAX_MONITORS: usize = 32;
const SHOW_FOR: Duration = Duration::from_secs(4);
/// Sisi jendela angka dalam piksel logis (dikali skala monitor).
const SIDE_LOGICAL: f64 = 180.0;
static IDENTIFYING: AtomicBool = AtomicBool::new(false);

struct IdentifyGuard;
impl Drop for IdentifyGuard {
    fn drop(&mut self) {
        IDENTIFYING.store(false, Ordering::Release);
    }
}

/// Monitor Tauri dalam piksel fisik.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub scale: f64,
}

fn physical_eq(m: &MonitorInfo, s: &Screen) -> bool {
    (m.x, m.y, m.w, m.h) == (s.x, s.y, s.w, s.h)
}

/// Ruang logis (macOS: titik) = fisik / skala; toleransi 1 karena pembulatan.
fn logical_eq(m: &MonitorInfo, s: &Screen) -> bool {
    let near = |a: f64, b: i64| (a - b as f64).abs() <= 1.0;
    near(f64::from(s.x) / s.scale, i64::from(m.x))
        && near(f64::from(s.y) / s.scale, i64::from(m.y))
        && near(f64::from(s.w) / s.scale, i64::from(m.w))
        && near(f64::from(s.h) / s.scale, i64::from(m.h))
}

/// Cadangan DPI campuran: cocokkan koordinat/ukuran logis terhadap skala layar atau model.
fn mixed_dpi_eq(m: &MonitorInfo, s: &Screen) -> bool {
    let scale = if m.scale_milli >= 500 {
        f64::from(m.scale_milli) / 1000.0
    } else {
        s.scale
    };
    let near = |a: f64, b: f64| (a - b).abs() <= 2.0;
    (near(f64::from(s.w), f64::from(m.w) * scale)
        && near(f64::from(s.h), f64::from(m.h) * scale)
        && near(f64::from(s.x), f64::from(m.x) * scale)
        && near(f64::from(s.y), f64::from(m.y) * scale))
        || (near(f64::from(s.w) / s.scale, f64::from(m.w))
            && near(f64::from(s.h) / s.scale, f64::from(m.h))
            && near(f64::from(s.x) / scale, f64::from(m.x))
            && near(f64::from(s.y) / scale, f64::from(m.y)))
}

fn size_eq(m: &MonitorInfo, s: &Screen) -> bool {
    (m.w, m.h) == (s.w, s.h)
        || ((f64::from(s.w) / s.scale - f64::from(m.w)).abs() <= 2.0
            && (f64::from(s.h) / s.scale - f64::from(m.h)).abs() <= 2.0)
        || (m.scale_milli >= 500
            && ((f64::from(s.w) - f64::from(m.w) * (f64::from(m.scale_milli) / 1000.0)).abs()
                <= 2.0
                && (f64::from(s.h) - f64::from(m.h) * (f64::from(m.scale_milli) / 1000.0)).abs()
                    <= 2.0))
}

/// Pasangan `(nomor 1..n menurut model, indeks screen)`. Tiap monitor model mengambil screen
/// yang belum terpakai: cocok fisik persis, lalu cocok logis, lalu hanya ukuran. Monitor yang
/// tak menemukan pasangan tidak mendapat jendela (nomornya tetap terhitung).
pub fn match_screens(model: &[MonitorInfo], screens: &[Screen]) -> Vec<(usize, usize)> {
    let mut used = vec![false; screens.len()];
    let mut out = Vec::new();
    for (i, m) in model.iter().take(MAX_MONITORS).enumerate() {
        let pick = |eq: &dyn Fn(&MonitorInfo, &Screen) -> bool, used: &[bool]| {
            screens
                .iter()
                .enumerate()
                .find(|(j, s)| !used[*j] && eq(m, s))
                .map(|(j, _)| j)
        };
        let found = pick(&physical_eq, &used)
            .or_else(|| pick(&logical_eq, &used))
            .or_else(|| pick(&mixed_dpi_eq, &used))
            .or_else(|| pick(&size_eq, &used));
        if let Some(j) = found {
            used[j] = true;
            out.push((i + 1, j));
        }
    }
    out
}

/// Persegi tengah monitor: `(x, y, sisi)` dalam piksel fisik, tidak melebihi monitor.
pub fn overlay_rect(s: &Screen) -> (i32, i32, u32) {
    let side = ((SIDE_LOGICAL * s.scale).round() as u32)
        .min(s.w)
        .min(s.h)
        .max(1);
    let x = i64::from(s.x) + i64::from((s.w - side) / 2);
    let y = i64::from(s.y) + i64::from((s.h - side) / 2);
    let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (clamp(x), clamp(y), side)
}

fn screens<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<Screen>, EngineError> {
    let monitors = app.available_monitors().map_err(|e| {
        EngineError::new(
            "monitor_gagal",
            format!("Could not read monitor information: {e}"),
        )
    })?;
    Ok(monitors
        .iter()
        .filter(|m| m.size().width > 0 && m.size().height > 0)
        .map(|m| Screen {
            x: m.position().x,
            y: m.position().y,
            w: m.size().width,
            h: m.size().height,
            scale: m.scale_factor().max(0.1),
        })
        .collect())
}

fn open_overlay<R: Runtime>(
    app: &AppHandle<R>,
    number: usize,
    screen: &Screen,
) -> tauri::Result<WebviewWindow<R>> {
    // Tanpa capability untuk label `identify-N`: jendela ini tidak dapat memanggil perintah apa pun.
    let overlay = WebviewWindowBuilder::new(
        app,
        format!("identify-{number}"),
        WebviewUrl::App(format!("identify.html?number={number}").into()),
    )
    .title("Identify monitors")
    .decorations(false)
    .resizable(false)
    .focused(false)
    .focusable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .build()?;
    let (x, y, side) = overlay_rect(screen);
    // macOS: posisi/ukuran fisik tao = titik x skala monitor ITU, tetapi set_size/set_position
    // membaginya dengan skala jendela saat ini (monitor lain pada DPI campuran). Kirim titik
    // (logis) memakai skala monitor tujuan supaya tidak dikonversi ulang.
    #[cfg(target_os = "macos")]
    let (size, position) = {
        let side = f64::from(side) / screen.scale;
        (
            tauri::LogicalSize::new(side, side),
            tauri::LogicalPosition::new(f64::from(x) / screen.scale, f64::from(y) / screen.scale),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (size, position) = (
        tauri::PhysicalSize::new(side, side),
        tauri::PhysicalPosition::new(x, y),
    );
    let setup = overlay
        .set_ignore_cursor_events(true)
        .and_then(|_| overlay.set_size(size))
        .and_then(|_| overlay.set_position(position))
        .and_then(|_| overlay.show());
    if let Err(error) = setup {
        let _ = overlay.destroy();
        return Err(error);
    }
    Ok(overlay)
}

/// Urai teks Notice(identify) format `"<detik>;<indeks>=<nomor>,..."` -> `(secs, [(idx, label)])`.
pub fn parse_notice(msg: &str) -> Option<(u64, Vec<(usize, usize)>)> {
    let (secs_str, body) = msg.split_once(';')?;
    let secs = secs_str.trim().parse::<u64>().ok()?.clamp(1, 10);
    let mut pairs = Vec::new();
    for item in body.split(',').filter(|s| !s.trim().is_empty()) {
        if pairs.len() >= MAX_MONITORS {
            break;
        }
        let (i_str, n_str) = item.split_once('=')?;
        let idx = i_str.trim().parse::<usize>().ok()?;
        let label = n_str.trim().parse::<usize>().ok()?;
        if label > 0 {
            pairs.push((idx, label));
        }
    }
    if pairs.is_empty() {
        None
    } else {
        Some((secs, pairs))
    }
}

fn show_numbered<R: Runtime>(
    app: &AppHandle<R>,
    duration: std::time::Duration,
    pairs: &[(usize, usize)],
    sc: &[Screen],
    guard: IdentifyGuard,
) -> Result<usize, EngineError> {
    let mut overlays: Vec<WebviewWindow<R>> = Vec::new();
    for &(number, j) in pairs {
        match open_overlay(app, number, &sc[j]) {
            Ok(o) => overlays.push(o),
            Err(error) => {
                for o in overlays {
                    let _ = o.destroy();
                }
                return Err(EngineError::new(
                    "identifikasi_gagal",
                    format!("Could not identify monitors: {error}"),
                ));
            }
        }
    }
    let count = overlays.len();
    std::thread::spawn(move || {
        std::thread::sleep(duration);
        for o in overlays {
            let _ = o.destroy();
        }
        drop(guard);
    });
    Ok(count)
}

/// Tampilkan jendela bernomor di monitor lokal (daftar model), lalu hancurkan setelah `SHOW_FOR`.
fn show_local<R: Runtime>(
    app: &AppHandle<R>,
    model: &[MonitorInfo],
    guard: IdentifyGuard,
) -> Result<usize, EngineError> {
    let sc = screens(app)?;
    let pairs = match_screens(model, &sc);
    show_numbered(app, SHOW_FOR, &pairs, &sc, guard)
}

/// Tampilkan overlay penandaan monitor dari `Notice(identify)` (terutama di perangkat remote).
/// Aman dipanggil pada thread utama UI; keluar segera bila identifikasi sudah berjalan.
pub fn show_from_notice<R: Runtime>(app: &AppHandle<R>, model: &[MonitorInfo], message: &str) {
    let Some((secs, idx_labels)) = parse_notice(message) else {
        return;
    };
    if IDENTIFYING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let guard = IdentifyGuard;
    let Ok(sc) = screens(app) else {
        return;
    };
    let mut model_to_screen = std::collections::HashMap::new();
    if !model.is_empty() {
        for (number_1based, si) in match_screens(model, &sc) {
            if let Some(mi) = number_1based.checked_sub(1) {
                model_to_screen.insert(mi, si);
            }
        }
    } else {
        for si in 0..sc.len() {
            model_to_screen.insert(si, si);
        }
    }
    let pairs: Vec<(usize, usize)> = idx_labels
        .into_iter()
        .filter_map(|(idx, label)| model_to_screen.get(&idx).copied().map(|si| (label, si)))
        .collect();
    if pairs.is_empty() {
        return;
    }
    let _ = show_numbered(
        app,
        std::time::Duration::from_secs(secs),
        &pairs,
        &sc,
        guard,
    );
}

pub(crate) fn local_monitors(rt: &Rt) -> Result<Vec<MonitorInfo>, EngineError> {
    match rt.call(EngineCommand::GetLayout)? {
        Reply::Layout { detected, .. } => Ok(detected
            .into_iter()
            .find(|d| d.device == DeviceRef::SelfDevice)
            .map(|d| d.monitors)
            .unwrap_or_default()),
        _ => Ok(Vec::new()),
    }
}

fn run<R: Runtime>(app: &AppHandle<R>, rt: &Rt) -> Result<Value, EngineError> {
    if IDENTIFYING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return Err(EngineError::new(
            "identifikasi_berjalan",
            "Monitor identification is already in progress.",
        ));
    }
    let guard = IdentifyGuard;
    let model = local_monitors(rt)?;
    // Engine: notice lokal + `Identify` ke peer terhubung; `count` = semua monitor (lokal + peer).
    let count = match rt.call(EngineCommand::Identify)? {
        Reply::Count { count } => count,
        _ => model.len() as u32,
    };
    if count == 0 {
        return Err(EngineError::new(
            "tidak_ada_monitor",
            "No active monitors were detected.",
        ));
    }
    show_local(app, &model, guard)?;
    Ok(json!({ "count": count }))
}

/// K-5 tambahan: `identify_monitors -> { count }`.
#[tauri::command(async)]
pub fn identify_monitors(app: AppHandle, rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    run(&app, &rt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mi(x: i32, y: i32, w: u32, h: u32) -> MonitorInfo {
        MonitorInfo {
            id: format!("m{x}{y}"),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary: x == 0 && y == 0,
        }
    }
    fn sc(x: i32, y: i32, w: u32, h: u32, scale: f64) -> Screen {
        Screen { x, y, w, h, scale }
    }

    #[test]
    fn numbering_follows_model_order_not_screen_order() {
        let model = [mi(1920, 0, 1920, 1080), mi(0, 0, 1920, 1080)];
        // Urutan Tauri terbalik dari model.
        let screens = [sc(0, 0, 1920, 1080, 1.0), sc(1920, 0, 1920, 1080, 1.0)];
        assert_eq!(match_screens(&model, &screens), vec![(1, 1), (2, 0)]);
    }

    #[test]
    fn logical_points_match_retina_physical() {
        let model = [mi(0, 0, 1728, 1117), mi(1728, 0, 1920, 1080)];
        let screens = [sc(3456, 0, 1920, 1080, 1.0), sc(0, 0, 3456, 2234, 2.0)];
        assert_eq!(match_screens(&model, &screens), vec![(1, 1), (2, 0)]);
    }

    #[test]
    fn identical_monitors_each_take_a_distinct_screen() {
        let model = [mi(0, 0, 1920, 1080), mi(5000, 0, 1920, 1080)];
        let screens = [sc(0, 0, 1920, 1080, 1.0), sc(1920, 0, 1920, 1080, 1.0)];
        assert_eq!(match_screens(&model, &screens), vec![(1, 0), (2, 1)]);
    }

    #[test]
    fn unmatched_model_monitor_keeps_its_number_but_gets_no_window() {
        let model = [mi(0, 0, 800, 600), mi(800, 0, 1920, 1080)];
        let screens = [sc(0, 0, 1920, 1080, 1.0)];
        assert_eq!(match_screens(&model, &screens), vec![(2, 0)]);
        assert!(match_screens(&[], &screens).is_empty());
        assert!(match_screens(&model, &[]).is_empty());
    }

    #[test]
    fn numbers_are_capped_at_max_monitors() {
        let model: Vec<_> = (0..40).map(|i| mi(i * 10, 0, 10, 10)).collect();
        let screens: Vec<_> = (0..40).map(|i| sc(i * 10, 0, 10, 10, 1.0)).collect();
        assert_eq!(match_screens(&model, &screens).len(), MAX_MONITORS);
    }

    #[test]
    fn overlay_is_centered_scaled_and_never_larger_than_the_monitor() {
        assert_eq!(overlay_rect(&sc(0, 0, 1920, 1080, 1.0)), (870, 450, 180));
        assert_eq!(
            overlay_rect(&sc(-1920, 0, 3840, 2160, 2.0)),
            (-1920 + 1740, 900, 360)
        );
        assert_eq!(overlay_rect(&sc(10, 20, 100, 50, 1.0)), (10 + 25, 20, 50));
        assert_eq!(overlay_rect(&sc(0, 0, 1, 1, 1.0)).2, 1);
    }

    #[test]
    fn guard_releases_the_flag_on_drop() {
        IDENTIFYING.store(true, Ordering::Release);
        assert!(IDENTIFYING.load(Ordering::Acquire));
        drop(IdentifyGuard);
        assert!(!IDENTIFYING.load(Ordering::Acquire));
    }
}

/// Tes capability/ACL. Daftar perintah = `permissions/commands.rs`, berkas yang
/// sama dengan yang dibaca `build.rs`; daftar handler diambil dari teks `app_handler!` di main.rs.
#[cfg(test)]
mod capability_tests {
    use serde_json::Value;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Sama dengan `APP_COMMANDS` di build.rs.
    const APP_COMMANDS: &[&str] = include!("../permissions/commands.rs");

    fn slug(cmd: &str) -> String {
        format!("allow-{}", cmd.replace('_', "-"))
    }
    fn json(rel: &str) -> Value {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
        serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap()
    }
    fn perms(cap: &Value) -> BTreeSet<String> {
        cap["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().to_string())
            .collect()
    }
    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn command_list_has_no_duplicates() {
        let unique: BTreeSet<_> = APP_COMMANDS.iter().collect();
        assert_eq!(unique.len(), APP_COMMANDS.len());
        assert!(APP_COMMANDS.contains(&"identify_monitors"));
        assert!(!APP_COMMANDS.contains(&"dev_fixtures"));
    }

    #[test]
    fn build_rs_reads_the_same_list() {
        let build = include_str!("../build.rs");
        assert!(build.contains(r#"include!("permissions/commands.rs")"#));
        let permissions = include_str!(concat!(env!("OUT_DIR"), "/profile-commands.toml"));
        for command in APP_COMMANDS {
            assert!(permissions.contains(&format!("commands.allow = [\"{command}\"]")));
        }
    }

    #[test]
    fn manifest_commands_equal_the_registered_handlers() {
        let main = include_str!("main.rs");
        let body = main
            .split("generate_handler![")
            .nth(1)
            .and_then(|r| r.split(']').next())
            .and_then(|r| r.split('$').next())
            .expect("app_handler! di main.rs");
        let mut handlers: BTreeSet<String> = body
            .split(',')
            .filter_map(|t| t.trim().strip_prefix("cmd_"))
            .filter_map(|t| t.split("::").nth(1))
            .map(|n| n.trim().to_string())
            .collect();
        // identify_monitors didaftarkan lewat `$extra` di register().
        assert!(main.contains("identify::identify_monitors"));
        handlers.insert("identify_monitors".into());
        let manifest: BTreeSet<String> = APP_COMMANDS.iter().map(|s| s.to_string()).collect();
        assert_eq!(manifest, handlers);
    }

    #[test]
    fn main_window_may_call_every_command_and_nothing_else() {
        let cap = json("capabilities/main.json");
        assert_eq!(cap["windows"], serde_json::json!(["main"]));
        let mut want: BTreeSet<String> = APP_COMMANDS.iter().map(|c| slug(c)).collect();
        want.extend(set(&[
            "core:event:allow-listen",
            "core:event:allow-unlisten",
        ]));
        assert_eq!(perms(&cap), want);
    }

    #[test]
    fn native_zoom_permission_is_limited_to_the_main_webkit_window() {
        let cap = json("capabilities/main-zoom.json");
        assert_eq!(cap["windows"], serde_json::json!(["main"]));
        assert_eq!(cap["platforms"], serde_json::json!(["macOS", "linux"]));
        assert_eq!(perms(&cap), set(&["core:webview:allow-set-webview-zoom"]));
    }

    #[test]
    fn identify_windows_and_wildcards_have_no_capability() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut seen = BTreeSet::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let cap: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            for w in cap["windows"].as_array().unwrap() {
                let w = w.as_str().unwrap();
                assert!(
                    !w.contains('*') && !w.starts_with("identify"),
                    "{path:?}: {w}"
                );
                seen.insert(w.to_string());
            }
            // dev-hooks.json (ditulis build.rs hanya pada fitur dev-hooks) hanya memberi dev_fixtures.
            if cap["identifier"] == "dev-hooks" {
                assert_eq!(perms(&cap), set(&["allow-dev-fixtures"]));
            }
        }
        assert_eq!(seen, set(&[crate::tray::MAIN_LABEL]));
    }

    /// Penegakan nyata: konteks asli (ACL hasil build.rs) di runtime tiruan, tiap jendela memanggil
    /// perintah lewat jalur IPC. Perintah yang lolos ACL berakhir `belum_tersedia` (engine tiruan
    /// kosong); yang ditolak ACL berakhir sebagai galat string dari Tauri.
    #[test]
    fn acl_is_enforced_per_window_label() {
        use tauri::test::{get_ipc_response, mock_builder, MockRuntime};
        let rt = crate::app_rt::Rt {
            engine: tetituts::engine::api::EngineHandle::disconnected(),
            last_state: Default::default(),
            perms: crate::app_rt::SharedPerms::new(Box::new(
                tetituts::testkit::GrantedPermissions::new(),
            )),
            emit: std::sync::Arc::new(|_, _| {}),
            profile_dir: std::path::PathBuf::new(),
            sharing: true,
            selections: Default::default(),
            diagnostics: Default::default(),
            startup_notices: Default::default(),
        };
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                crate::cmd_control::take_over,
                crate::cmd_state::app_state,
                crate::cmd_state::set_listening
            ])
            .manage(rt)
            .build(tauri::generate_context!(test = true))
            .expect("aplikasi tiruan");
        let call = |label: &str, cmd: &str| -> Result<Value, Value> {
            // `main` sudah dibuat dari tauri.conf.json (konteks asli).
            let webview = tauri::Manager::get_webview_window(&app, label).unwrap_or_else(|| {
                tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                    .build()
                    .expect("jendela tiruan")
            });
            get_ipc_response::<tauri::WebviewWindow<MockRuntime>>(
                &webview,
                tauri::webview::InvokeRequest {
                    cmd: cmd.into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: webview.url().unwrap(),
                    body: tauri::ipc::InvokeBody::Json(serde_json::json!({ "on": true })),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.to_string(),
                },
            )
            .map(|b| b.deserialize::<Value>().unwrap())
        };
        let passed = |r: Result<Value, Value>| r.unwrap_err()["code"] == "belum_tersedia";
        let denied = |r: Result<Value, Value>| r.unwrap_err().is_string();

        assert!(passed(call("main", "take_over")));
        assert!(passed(call("main", "set_listening")));
        assert!(denied(call("identify-1", "app_state")));
        assert!(denied(call("identify-1", "take_over")));
        assert!(denied(call("lain", "take_over")));
    }

    #[test]
    fn dev_fixtures_exists_only_with_dev_hooks() {
        let dev_cap = Path::new(env!("OUT_DIR")).join("profile-capabilities/dev-hooks.json");
        assert_eq!(dev_cap.exists(), cfg!(feature = "dev-hooks"));
    }

    #[test]
    fn tauri_conf_window_and_csp() {
        let conf = json("tauri.conf.json");
        let w = &conf["app"]["windows"][0];
        assert_eq!(w["label"], "main");
        assert_eq!(w["url"], "index.html");
        assert_eq!(w["dragDropEnabled"], true);
        assert_eq!(w["zoomHotkeysEnabled"], true);
        assert_eq!(
            conf["app"]["windows"].as_array().unwrap().len(),
            1,
            "overlay dibuat dinamis"
        );
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        assert!(csp.contains("script-src 'self'") && !csp.contains("unsafe-eval"));
        assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));
    }
}
