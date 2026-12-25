//! `--self-test ui`, hanya build `dev-hooks`. Satu jendela `main` memuat `selftest.html`
//! (backend palsu dari `dev_fixtures`; tanpa engine, jaringan, capture, atau keyring nyata). Halaman
//! mengirim hasil lewat `selftest_ui_report`; di sini hasil divalidasi, ditulis sebagai laporan
//! K-LAPORAN (atomik: `<berkas>.tmp` lalu rename), dan proses keluar: 0 semua `pass`, 1 ada `fail`
//! (termasuk laporan kosong/tidak valid, galat konsol, jendela ditutup, batas waktu), 4 hanya `skip`.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::Manager;

// Offscreen WKWebView throttles timers even with a responsive page. Allow
// the entire mock-IPC sequence to finish without changing any action checks.
const TIMEOUT: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 95 } else { 30 });
const MAX_ACTIONS: usize = 200;
const MAX_TEXT: usize = 2000;

fn clip(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}

/// Laporan K-LAPORAN yang sudah dinormalkan + kode keluar dari laporan mentah halaman.
/// Murni (tanpa GUI): dipakai tes.
pub fn finalize(raw: &Value) -> (Value, i32) {
    let mut actions: Vec<Value> = Vec::new();
    for a in raw["actions"]
        .as_array()
        .map(|v| v.as_slice())
        .unwrap_or(&[])
        .iter()
        .take(MAX_ACTIONS)
    {
        let name = a["name"].as_str().filter(|n| !n.is_empty());
        let status = a["status"]
            .as_str()
            .filter(|s| matches!(*s, "pass" | "fail" | "skip"));
        let detail = a["detail"].as_str().unwrap_or("");
        actions.push(match (name, status) {
            (Some(n), Some(s)) => json!({"name": clip(n), "status": s, "detail": clip(detail)}),
            _ => json!({"name": "report", "status": "fail", "detail": format!("Invalid action: {}", clip(&a.to_string()))}),
        });
    }
    let console_errors: Vec<String> = raw["console_errors"]
        .as_array()
        .map(|v| {
            v.iter()
                .filter_map(|e| e.as_str())
                .take(50)
                .map(clip)
                .collect()
        })
        .unwrap_or_default();
    if actions.is_empty() {
        actions.push(json!({"name": "report", "status": "fail", "detail": "The report is empty or invalid."}));
    }
    // Galat konsol selalu menggagalkan, walau halaman lupa menandainya.
    if !console_errors.is_empty()
        && !actions
            .iter()
            .any(|a| a["name"] == "console-errors" && a["status"] == "fail")
    {
        actions
            .push(json!({"name": "console-errors", "status": "fail", "detail": console_errors[0]}));
    }
    let any = |s: &str| actions.iter().any(|a| a["status"] == s);
    let code = if any("fail") {
        1
    } else if any("skip") {
        4
    } else {
        0
    };
    (
        json!({"version": 1, "mode": "ui", "actions": actions, "console_errors": console_errors}),
        code,
    )
}

/// Tulis laporan: ke `path` secara atomik, atau ke stdout bila `None`.
pub fn write_report(path: Option<&Path>, report: &Value) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(report).expect("self-test report can be serialized");
    let Some(path) = path else {
        println!("{text}");
        return Ok(());
    };
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, format!("{text}\n"))?;
    std::fs::rename(&tmp, path)
}

/// State terkelola: hanya ada di proses `--self-test ui`, sehingga perintah laporan tidak berguna
/// (dan tidak terdaftar) di aplikasi biasa.
pub struct Sink {
    report: Option<PathBuf>,
    done: AtomicBool,
}

impl Sink {
    /// Sekali saja: tulis laporan lalu minta keluar dengan kodenya.
    fn finish(&self, app: &tauri::AppHandle, raw: &Value) {
        if self.done.swap(true, Ordering::SeqCst) {
            return;
        }
        let (report, mut code) = finalize(raw);
        if let Err(e) = write_report(self.report.as_deref(), &report) {
            eprintln!("Tetituts: could not write the report: {e}");
            code = code.max(1);
        }
        app.exit(code);
    }
}

fn failure(name: &str, detail: &str) -> Value {
    json!({"actions": [{"name": name, "status": "fail", "detail": detail}]})
}

#[tauri::command(rename_all = "snake_case")]
pub fn selftest_ui_report(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    report: Value,
) -> Result<(), String> {
    let sink = app
        .try_state::<Sink>()
        .ok_or("This process is not running --self-test ui.")?;
    if window.label() != "main" {
        return Err("The window is not authorized.".into());
    }
    sink.finish(&app, &report);
    Ok(())
}

/// The saved Theme setting, applied the way the app does. The page then checks
/// that the native theme reaches its styles.
#[tauri::command(rename_all = "snake_case")]
pub fn selftest_ui_theme(app: tauri::AppHandle, theme: tetituts::engine::api::Theme) {
    app.set_theme(crate::tray::native_theme(theme));
}

/// Jalankan jendela uji di thread utama; mengembalikan kode keluar.
pub fn run(report: Option<PathBuf>, mut context: tauri::Context<tauri::Wry>) -> i32 {
    // Satu-satunya jendela: `main` (capability dev-selftest) memuat halaman self-test, bukan UI aplikasi.
    if let Some(w) = context.config_mut().app.windows.first_mut() {
        w.url = tauri::WebviewUrl::App("selftest.html".into());
        w.title = "Tetituts self-test ui".into();
        w.width = w.min_width.unwrap_or(w.width);
        w.height = w.min_height.unwrap_or(w.height);
    }
    let sink = Sink {
        report,
        done: AtomicBool::new(false),
    };
    let app = match tauri::Builder::default()
        .manage(sink)
        .invoke_handler(tauri::generate_handler![
            crate::dev_hooks::dev_fixtures,
            selftest_ui_report,
            selftest_ui_theme
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(TIMEOUT);
                let sink = handle.state::<Sink>();
                sink.finish(
                    &handle,
                    &failure(
                        "timeout",
                        &format!(
                            "The self-test page did not report within {} seconds.",
                            TIMEOUT.as_secs()
                        ),
                    ),
                );
            });
            Ok(())
        })
        .build(context)
    {
        Ok(app) => app,
        Err(e) => {
            eprintln!("Tetituts: could not open the UI self-test window: {e}");
            return 1;
        }
    };
    app.run(|handle, event| {
        // WebView2 owns child HWNDs. Release the view on the UI thread after
        // the report callback returns, before the event loop is torn down.
        #[cfg(windows)]
        if matches!(&event, tauri::RunEvent::ExitRequested { code: Some(_), .. }) {
            if let Some(window) = handle.get_webview_window("main") {
                let view: &tauri::Webview<_> = window.as_ref();
                let _ = view.close();
            }
        }
        // Jendela ditutup sebelum melapor: gagal, jangan keluar 0.
        if let tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
            handle.state::<Sink>().finish(
                handle,
                &failure(
                    "window",
                    "The window closed before the test reported its results.",
                ),
            );
        }
    });
    0 // tidak tercapai: run() keluar lewat std::process::exit(kode)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(name: &str, status: &str) -> Value {
        json!({"name": name, "status": status, "detail": "d"})
    }

    #[test]
    fn all_pass_exits_zero_and_has_k_laporan_shape() {
        let (r, code) = finalize(&json!({"actions": [act("a", "pass"), act("b", "pass")]}));
        assert_eq!(code, 0);
        assert_eq!(r["version"], 1);
        assert_eq!(r["mode"], "ui");
        assert_eq!(r["actions"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn fail_skip_empty_and_invalid_map_to_exit_codes() {
        assert_eq!(
            finalize(&json!({"actions": [act("a", "pass"), act("b", "fail")]})).1,
            1
        );
        assert_eq!(
            finalize(&json!({"actions": [act("a", "pass"), act("b", "skip")]})).1,
            4
        );
        assert_eq!(
            finalize(&json!({"actions": [act("b", "skip"), act("c", "fail")]})).1,
            1
        );
        assert_eq!(finalize(&json!({})).1, 1);
        assert_eq!(finalize(&json!({"actions": []})).1, 1);
        assert_eq!(
            finalize(&json!({"actions": [{"name": "x", "status": "ok"}]})).1,
            1
        );
        assert_eq!(finalize(&json!({"actions": [{"status": "pass"}]})).1, 1);
        assert_eq!(finalize(&json!("bukan objek")).1, 1);
    }

    #[test]
    fn console_errors_force_failure_even_if_actions_pass() {
        let (r, code) = finalize(
            &json!({"actions": [act("a", "pass")], "console_errors": ["console.error: x"]}),
        );
        assert_eq!(code, 1);
        assert!(r["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "console-errors" && a["status"] == "fail"));
    }

    #[test]
    fn long_text_and_many_actions_are_bounded() {
        let many: Vec<Value> = (0..500).map(|i| act(&format!("a{i}"), "pass")).collect();
        assert_eq!(
            finalize(&json!({"actions": many})).0["actions"]
                .as_array()
                .unwrap()
                .len(),
            MAX_ACTIONS
        );
        let long = "x".repeat(10_000);
        let (r, _) =
            finalize(&json!({"actions": [{"name": "a", "status": "pass", "detail": long}]}));
        assert_eq!(r["actions"][0]["detail"].as_str().unwrap().len(), MAX_TEXT);
    }

    #[test]
    fn report_is_written_atomically_to_the_file() {
        let dir = std::env::temp_dir().join(format!("tetituts-selftest-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ui.json");
        let (r, _) = finalize(&json!({"actions": [act("a", "pass")]}));
        write_report(Some(&path), &r).unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back, r);
        assert!(!dir.join("ui.json.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
