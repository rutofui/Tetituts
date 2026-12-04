//! `tetituts-selftest` (fitur `dev-hooks`): status/permintaan izin dan uji-diri tanpa UI.
//!
//! ```text
//! tetituts-selftest status [--report <berkas>]
//! tetituts-selftest request [post-events|listen-events|accessibility|all]
//! tetituts-selftest --self-test <input|capture|clipboard> --report <berkas>
//! tetituts-selftest --help | -h
//! ```
//! Tidak bergantung pada TTY (boleh diluncurkan lewat `open -n -W ... Tetituts.app --args ...`) dan
//! berjalan di thread utama. Kode keluar: 0 sukses, 1 ada kegagalan, 2 argumen salah, 3 laporan gagal ditulis.
//! Diisi WS-20/WS-21 lewat `platform_macos::selftest` tanpa mengubah berkas ini.

#[cfg(target_os = "macos")]
mod cli {
    use platform_macos::permissions::Os;
    use platform_macos::selftest::{self, Mode, Report};
    use std::path::PathBuf;
    use tetituts::ports::{OsPermissions, PermKind, PermState};

    const USAGE: &str = "\
pemakaian:
  tetituts-selftest status [--report <berkas>]
  tetituts-selftest request [post-events|listen-events|accessibility|all]
  tetituts-selftest --self-test <input|capture|clipboard> --report <berkas>
  tetituts-selftest --help
";

    fn usage_error(msg: &str) -> i32 {
        if !msg.is_empty() {
            eprintln!("tetituts-selftest: {msg}");
        }
        eprint!("{USAGE}");
        2
    }

    fn state_str(s: PermState) -> &'static str {
        match s {
            PermState::Granted => "granted",
            PermState::Denied => "denied",
            PermState::NotDetermined => "not_determined",
            PermState::NotApplicable => "not_applicable",
            PermState::Unknown => "unknown",
        }
    }

    pub fn main(args: Vec<String>) -> i32 {
        let Some(first) = args.first() else {
            return usage_error("Missing argument");
        };
        match first.as_str() {
            "--help" | "-h" => {
                print!("{USAGE}");
                0
            }
            "status" => status(&args[1..]),
            "request" => request(&args[1..]),
            "--self-test" => self_test(&args[1..]),
            other => usage_error(&format!("Unknown argument: {other}")),
        }
    }

    fn status(rest: &[String]) -> i32 {
        let report: Option<PathBuf> = match rest {
            [] => None,
            [flag, path] if flag == "--report" => Some(PathBuf::from(path)),
            _ => return usage_error("status: invalid argument"),
        };
        let os = match Os::new() {
            Ok(os) => os,
            Err(e) => {
                eprintln!("tetituts-selftest: {e}");
                return 1;
            }
        };
        let s = os.status();
        let rows = [
            ("post_events", "post-events", s.post_events),
            ("listen_events", "listen-events", s.listen_events),
            ("accessibility", "accessibility", s.accessibility),
            ("local_network", "local-network", s.local_network),
            ("bluetooth", "bluetooth", s.bluetooth),
            ("pasteboard", "pasteboard", s.pasteboard),
        ];
        for (label, _, st) in rows {
            println!("{label}: {}", state_str(st));
        }
        let Some(path) = report else { return 0 };
        let mut r = Report::new("status");
        for (_, name, st) in &rows[..3] {
            if *st == PermState::Granted {
                r.pass(name, "granted");
            } else {
                r.missing_permission(name, state_str(*st));
            }
        }
        if let Err(e) = r.write_atomic(&path) {
            eprintln!("Could not write the report to {}: {e}", path.display());
            return 3;
        }
        if r.has_fail() {
            1
        } else {
            0
        }
    }

    fn request(rest: &[String]) -> i32 {
        let which = match rest {
            [] => "all",
            [one] => one.as_str(),
            _ => return usage_error("request: argumen berlebih"),
        };
        let kinds: Vec<PermKind> = match which {
            "post-events" => vec![PermKind::PostEvents],
            "listen-events" => vec![PermKind::ListenEvents],
            "accessibility" => vec![PermKind::Accessibility],
            "all" => vec![
                PermKind::PostEvents,
                PermKind::ListenEvents,
                PermKind::Accessibility,
            ],
            other => return usage_error(&format!("request: unknown permission: {other}")),
        };
        let os = match Os::new() {
            Ok(os) => os,
            Err(e) => {
                eprintln!("tetituts-selftest: {e}");
                return 1;
            }
        };
        let mut code = 0;
        for k in kinds {
            if let Err(e) = os.request(k) {
                eprintln!("The {k:?} request failed: {e}");
                code = 1;
            }
        }
        let s = os.status();
        println!("post_events: {}", state_str(s.post_events));
        println!("listen_events: {}", state_str(s.listen_events));
        println!("accessibility: {}", state_str(s.accessibility));
        code
    }

    fn self_test(rest: &[String]) -> i32 {
        let (mut mode, mut report) = (None, None);
        let mut it = rest.iter();
        // Bentuk: <mode> [--report <berkas>] (urutan fleksibel); wajib ada keduanya.
        while let Some(a) = it.next() {
            if a == "--report" {
                match it.next() {
                    Some(p) if report.is_none() => report = Some(PathBuf::from(p)),
                    _ => return usage_error("--report requires one file path"),
                }
            } else if mode.is_none() && !a.starts_with('-') {
                mode = Some(a.clone());
            } else {
                return usage_error(&format!("--self-test: invalid argument: {a}"));
            }
        }
        let (Some(mode), Some(report)) = (mode, report) else {
            return usage_error("--self-test requires <mode> and --report <file>");
        };
        if mode == "ui" {
            eprintln!("tetituts-selftest: mode ui hanya di biner desktop");
            return 2;
        }
        match mode.parse::<Mode>() {
            Ok(m) => selftest::run(m, &report),
            Err(e) => usage_error(&e),
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(cli::main(args));
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("tetituts-selftest runs only on macOS");
    std::process::exit(2);
}
