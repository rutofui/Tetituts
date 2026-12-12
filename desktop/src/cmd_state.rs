//! Perintah status aplikasi dan izin OS: app_state, set_listening, set_controller, os_permissions_status, os_permissions_request.
//!
//! Perintah. Tiap perintah memakai
//! `tauri::State<'_, Rt>` (`app_rt.rs`) dan diteruskan ke engine lewat `Rt::call`;
//! perintah yang memanggil engine memakai `#[tauri::command(async)]` agar tidak
//! memblokir thread utama. Berkas ini juga memegang pembantu bersama `cmd_*.rs`
//! (`done`, `invalid`, `to_json`, `check_abs_path`) dan perangkat uji (`testkit`).
//!
//! `app_state` membaca snapshot `Rt::state()`; sebelum engine menerbitkan state
//! pertama hasilnya `belum_tersedia`.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe
//! argumen:
//! - `on`: `bool`; `which`: `ports::PermKind` (snake_case: `post_events`, `listen_events`,
//!   `accessibility`, `local_network`, `bluetooth`, `pasteboard`; nilai lain ditolak).
//! - Hasil: `serde_json::Value` (`AppState`/`PermStatus` diserialisasi WS-40) atau `()`.

use crate::app_rt::Rt;
use serde::Serialize;
use serde_json::Value;
use std::path::{Component, Path};
use tetituts::engine::api::{codes, EngineCommand, EngineError, Reply, SupportCell};
use tetituts::ports::{OsPermissions, PermKind};
use tetituts::proto::Os;

/// Matriks dukungan yang disematkan ke biner. Diteruskan ke
/// `EngineConfig.support` lewat [`support_matrix`] (`runtime.rs`).
pub const SUPPORT_MATRIX_JSON: &str = include_str!("../support-matrix.json");

/// Nilai `os` yang sah di `support-matrix.json`:
/// `macos`, `windows`, `linux` = nama serde `proto::Os` apa adanya (Linux = sesi X11,
/// backend Linux v1), ditambah `linux_wayland` untuk sesi Wayland (eksperimental).
#[allow(dead_code)]
pub const MATRIX_OS: [&str; 4] = ["macos", "windows", "linux", "linux_wayland"];

/// Fitur di `support-matrix.json`; `drag_native` = drag lintas layar native
/// (bendera `experimental.drag_native`), `drop_zone` = zona drop di panel.
#[allow(dead_code)]
pub const MATRIX_FEATURES: [(&str, &str); 8] = [
    ("controller", "capture"),
    ("target", "inject"),
    ("both", "clipboard_text"),
    ("both", "clipboard_files"),
    ("both", "file_transfer"),
    ("controller", "broadcast"),
    ("both", "drag_native"),
    ("both", "drop_zone"),
];

/// Rute di `support-matrix.json`.
#[allow(dead_code)]
pub const MATRIX_ROUTES: [&str; 3] = ["lan", "tailscale", "ble"];

/// Kunci `os` matriks untuk sebuah perangkat: `Os` apa adanya,
/// kecuali `Os::Linux` dengan sesi Wayland → `linux_wayland`. Untuk peer yang sesinya
/// tidak diketahui, panggil dengan `wayland_session = false` (sel `linux`).
#[allow(dead_code)]
pub fn matrix_os(os: Os, wayland_session: bool) -> &'static str {
    match os {
        Os::Macos => "macos",
        Os::Windows => "windows",
        Os::Linux if wayland_session => "linux_wayland",
        Os::Linux => "linux",
    }
}

/// Supported `code_status` values in `support-matrix.json` (decision M-6).
#[allow(dead_code)]
pub const CODE_STATUSES: [&str; 5] = [
    "verified-locally",
    "app-compiled",
    "adapter-compiled",
    "not-compiled",
    "not-implemented",
];

/// One evidence row in `support-matrix.json`. `code_status` records the implementation level.
/// `gate_status` records physical validation as `pending-validation` or `validation-passed <functional>+<route> <YYYY-MM-DD>`.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatrixEntry {
    pub os: String,
    pub role: String,
    pub feature: String,
    pub route: String,
    pub code_status: String,
    pub gate_status: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

impl MatrixEntry {
    fn key(&self) -> String {
        format!("{}/{}/{}/{}", self.os, self.role, self.feature, self.route)
    }

    fn required_gates(&self) -> Option<(&str, &str)> {
        let functional = match (self.os.as_str(), self.feature.as_str()) {
            ("linux_wayland", "drag_native") => return None,
            (_, "drag_native") => "GF-DRAG",
            ("macos", _) => "GF-MAC2",
            ("windows", _) => "GF-WIN",
            ("linux", _) => "GF-X11",
            ("linux_wayland", _) => "GF-WL",
            _ => return None,
        };
        let route = match self.route.as_str() {
            "lan" => "GF-LAN",
            "tailscale" => "GF-TS",
            "ble" => "GF-BLE",
            _ => return None,
        };
        Some((functional, route))
    }

    fn valid_gate(&self) -> bool {
        let pending = self.gate_status == "pending-validation";
        if self.evidence.is_empty() {
            return pending;
        }
        let Some((functional, route)) = self.required_gates() else {
            return false;
        };
        let Some(sha) = self.evidence[0].split('/').nth(2) else {
            return false;
        };
        if sha.len() != 40
            || !sha
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return false;
        }
        let sheets = [functional, route].map(|gate| format!("gerbang/hasil/{sha}/{gate}.md"));
        if self.evidence.len() > 2
            || (self.evidence.len() == 2 && self.evidence[0] == self.evidence[1])
            || !self.evidence.iter().all(|path| sheets.contains(path))
        {
            return false;
        }
        pending
            || (self.code_status != "not-implemented"
                && self
                    .gate_status
                    .strip_prefix(&format!("validation-passed {functional}+{route} "))
                    .is_some_and(valid_gate_date)
                && self.evidence.len() == 2
                && sheets.iter().all(|sheet| self.evidence.contains(sheet)))
    }

    /// Expose one support status per row. Unimplemented features take precedence over
    /// validation metadata. A recorded validation result takes precedence over build status.
    pub fn ipc_status(&self) -> &str {
        match self.code_status.as_str() {
            "not-implemented" => "not-implemented",
            _ if self.gate_status.starts_with("validation-passed ") => "passed",
            s @ ("adapter-compiled" | "not-compiled") => s,
            _ => "pending-validation",
        }
    }
}

fn valid_gate_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
    {
        return false;
    }
    let year: u32 = date[..4].parse().unwrap();
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match &date[5..7] {
        "04" | "06" | "09" | "11" => 30,
        "02" => {
            if leap {
                29
            } else {
                28
            }
        }
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&date[8..].parse::<u32>().unwrap())
}

/// `SupportCell.status` for a feature excluded from this build.
pub const STATUS_NOT_IN_BUILD: &str = "not-in-build";

/// Mengurai [`SUPPORT_MATRIX_JSON`] ke entri dua bidang.
#[allow(dead_code)]
pub fn support_entries() -> Result<Vec<MatrixEntry>, serde_json::Error> {
    parse_entries(SUPPORT_MATRIX_JSON)
}

fn parse_entries(json: &str) -> Result<Vec<MatrixEntry>, serde_json::Error> {
    use serde::de::Error;
    let entries: Vec<MatrixEntry> = serde_json::from_str(json)?;
    let mut keys = std::collections::HashSet::new();
    for entry in &entries {
        if !MATRIX_OS.contains(&entry.os.as_str())
            || !MATRIX_FEATURES.contains(&(entry.role.as_str(), entry.feature.as_str()))
            || !MATRIX_ROUTES.contains(&entry.route.as_str())
            || !CODE_STATUSES.contains(&entry.code_status.as_str())
            || !entry.valid_gate()
            || !keys.insert(entry.key())
        {
            return Err(serde_json::Error::custom(format!(
                "invalid or duplicate support row: {}",
                entry.key()
            )));
        }
    }
    if keys.len() != MATRIX_OS.len() * MATRIX_FEATURES.len() * MATRIX_ROUTES.len() {
        return Err(serde_json::Error::custom("incomplete support matrix"));
    }
    Ok(entries)
}

/// Mengurai [`SUPPORT_MATRIX_JSON`] ke tipe K-4 (bentuk IPC lama: satu `status` turunan).
#[allow(dead_code)]
pub fn support_matrix() -> Result<Vec<SupportCell>, serde_json::Error> {
    Ok(support_cells(support_entries()?))
}

fn support_cells(entries: Vec<MatrixEntry>) -> Vec<SupportCell> {
    entries
        .into_iter()
        .map(|e| {
            // BLE cells describe the radio build independently of the input backend.
            let omitted = if e.route == "ble" {
                !cfg!(feature = "ble")
            } else {
                e.os == "linux_wayland" && !cfg!(all(target_os = "linux", feature = "wayland"))
            };
            let status = if omitted {
                STATUS_NOT_IN_BUILD.to_owned()
            } else {
                e.ipc_status().to_owned()
            };
            SupportCell {
                os: e.os,
                role: e.role,
                feature: e.feature,
                route: e.route,
                status,
            }
        })
        .collect()
}

// ---------------------------------------------------------------- pembantu bersama

/// Argumen ditolak di batas IPC (`argumen_tidak_valid`); engine tidak dipanggil.
pub(crate) fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::new(codes::INVALID_ARGUMENT, message)
}

/// `Reply` yang tidak cocok dengan perintahnya (bug engine/kontrak): `belum_tersedia`.
pub(crate) fn unexpected() -> EngineError {
    EngineError::new(codes::NOT_AVAILABLE, "Unexpected response from the engine.")
}

/// Kirim perintah yang hasilnya `()` (`Reply::Done`).
pub(crate) fn done(rt: &Rt, cmd: EngineCommand) -> Result<(), EngineError> {
    match rt.call(cmd)? {
        Reply::Done => Ok(()),
        _ => Err(unexpected()),
    }
}

pub(crate) fn to_json<T: Serialize>(value: &T) -> Result<Value, EngineError> {
    serde_json::to_value(value).map_err(|e| {
        EngineError::new(
            "galat_serialisasi",
            format!("Could not serialize the response: {e}"),
        )
    })
}

/// Jalur dari webview: tidak kosong, panjang <= 4096, tanpa NUL, absolut, tanpa `..`.
pub(crate) fn check_abs_path(what: &str, path: &str) -> Result<(), EngineError> {
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err(invalid(format!(
            "{what}: the path is empty, too long, or contains a NUL character."
        )));
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(invalid(format!("{what}: the path must be absolute.")));
    }
    if p.components().any(|c| c == Component::ParentDir) {
        return Err(invalid(format!("{what}: the path must not contain '..'.")));
    }
    Ok(())
}

// ---------------------------------------------------------------- perintah

/// `AppState` terakhir. Notice sejak start dipancarkan saat jendela utama siap.
#[tauri::command(async, rename_all = "snake_case")]
pub fn app_state<R: tauri::Runtime>(
    window: tauri::Window<R>,
    rt: tauri::State<'_, Rt>,
) -> Result<Value, EngineError> {
    if window.label() == crate::tray::MAIN_LABEL {
        rt.flush_startup_notices();
    }
    snapshot(&rt)
}

fn snapshot(rt: &Rt) -> Result<Value, EngineError> {
    let mut state = rt.state().ok_or_else(|| {
        EngineError::new(
            codes::NOT_AVAILABLE,
            "The engine has not published its state yet.",
        )
    })?;
    // Snapshot tersimpan bisa sudah lama: jangan memperpanjang hitung mundur tawaran di UI.
    state.refresh_answer_times(std::time::Instant::now());
    to_json(&state)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn set_listening(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    done(&rt, EngineCommand::SetListening(on))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn set_controller(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    done(&rt, EngineCommand::SetController(on))
}

/// Status izin OS terkini. Bila berbeda dari `last_state.os_permissions`, state
/// diubah atomik lalu diterbitkan (`Rt::patch_state`) agar semua panel
/// konsisten.
#[tauri::command(async, rename_all = "snake_case")]
pub fn os_permissions_status(rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    let status = rt.perms.status();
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
/// Di Linux hanya dipakai untuk lokasi aplikasi sendiri; `transfer_reveal` tidak tersedia di sana.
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
        use std::os::windows::process::CommandExt;
        let raw = target.display().to_string();
        let clean = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
        };
        // Explorer mengembalikan kode keluar 1 walau berhasil; cukup pastikan prosesnya mulai.
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{clean}\""))
            .spawn()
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
pub fn app_reveal_location() -> Result<String, EngineError> {
    let exe = std::env::current_exe().map_err(|e| {
        EngineError::new(
            "buka_lokasi_gagal",
            format!("Could not read the application location: {e}"),
        )
    })?;
    let target = resolve_bundle_or_exe(&exe);
    reveal_path(&target, "buka_lokasi_gagal")?;
    Ok(target.display().to_string())
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn app_relaunch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    rt: tauri::State<'_, Rt>,
) -> Result<(), EngineError> {
    if rt.state().is_none() {
        return Err(EngineError::new(
            "belum_tersedia",
            "Device state is unavailable. Wait for the engine before restarting.",
        ));
    }
    crate::cmd_update::LifecyclePermit::acquire(&rt.engine)?.shutdown()?;
    app.restart();
    #[allow(unreachable_code)]
    Ok(())
}

/// Perangkat uji bersama semua `cmd_*.rs`: engine tiruan (thread yang menjawab `Call`
/// dan merekam `EngineCommand`), `Rt` dengan `emit` perekam dan izin OS palsu,
/// didaftarkan di aplikasi tiruan.
#[cfg(test)]
pub(crate) mod testkit {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tauri::test::{mock_app, MockRuntime};
    use tauri::Manager;
    use tetituts::engine::api::{AppState, EngineHandle};
    use tetituts::ports::PermStatus;

    type Replier = Box<dyn Fn(&EngineCommand) -> Result<Reply, EngineError> + Send>;

    pub struct FakePerms {
        pub status: Mutex<PermStatus>,
        pub requested: Mutex<Vec<PermKind>>,
        pub fail: Mutex<bool>,
    }

    struct PermsAdapter(Arc<FakePerms>);

    impl OsPermissions for PermsAdapter {
        fn status(&self) -> tetituts::ports::PermStatus {
            *self.0.status.lock().unwrap()
        }
        fn request(&self, which: PermKind) -> std::io::Result<()> {
            if *self.0.fail.lock().unwrap() {
                return Err(std::io::Error::other("ditolak"));
            }
            self.0.requested.lock().unwrap().push(which);
            Ok(())
        }
    }

    pub struct Harness {
        pub app: tauri::App<MockRuntime>,
        pub commands: Arc<Mutex<Vec<EngineCommand>>>,
        pub events: Arc<Mutex<Vec<(String, Value)>>>,
        pub perms: Arc<FakePerms>,
    }

    impl Harness {
        /// Engine tiruan yang menjawab `Reply::Done` untuk semua perintah.
        pub fn new() -> Self {
            Self::with_reply(|_| Ok(Reply::Done))
        }

        pub fn with_reply(
            f: impl Fn(&EngineCommand) -> Result<Reply, EngineError> + Send + 'static,
        ) -> Self {
            Self::build(Box::new(f), true)
        }

        /// Engine tiruan tanpa kait berbagi (jalur `belum_tersedia`).
        pub fn without_sharing() -> Self {
            Self::build(Box::new(|_| Ok(Reply::Done)), false)
        }

        fn build(f: Replier, sharing: bool) -> Self {
            let replier = f;
            let (engine, rx) = EngineHandle::channel();
            let commands = Arc::new(Mutex::new(Vec::new()));
            let rec = commands.clone();
            std::thread::spawn(move || {
                for call in rx {
                    rec.lock().unwrap().push(call.cmd.clone());
                    let _ = call.reply.send(replier(&call.cmd));
                }
            });
            let events = Arc::new(Mutex::new(Vec::new()));
            let ev = events.clone();
            let perms = Arc::new(FakePerms {
                status: Mutex::new(PermStatus::uniform(tetituts::ports::PermState::Granted)),
                requested: Mutex::new(Vec::new()),
                fail: Mutex::new(false),
            });
            let rt = Rt {
                engine,
                last_state: Arc::new(Mutex::new(None)),
                perms: crate::app_rt::SharedPerms::new(Box::new(PermsAdapter(perms.clone()))),
                emit: Arc::new(move |name, payload| {
                    ev.lock().unwrap().push((name.to_string(), payload))
                }),
                profile_dir: std::env::temp_dir(),
                sharing,
                startup_notices: Default::default(),
            };
            let app = mock_app();
            app.manage(rt);
            Harness {
                app,
                commands,
                events,
                perms,
            }
        }

        pub fn rt(&self) -> tauri::State<'_, Rt> {
            self.app.state::<Rt>()
        }

        /// Perintah engine yang terekam sejauh ini.
        pub fn sent(&self) -> Vec<EngineCommand> {
            self.commands.lock().unwrap().clone()
        }

        /// State contoh dari fixture beku, dipasang sebagai snapshot terakhir.
        pub fn set_state(&self) -> AppState {
            let state: AppState =
                serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json")).unwrap();
            *self.rt().last_state.lock().unwrap() = Some(state.clone());
            state
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn sheet_links_match(markdown: &str, expected: &[String]) -> bool {
        let mut links: Vec<_> = markdown
            .split("](")
            .skip(1)
            .filter_map(|link| link.split_once(')').map(|(target, _)| target))
            .filter(|target| target.contains("hasil/"))
            .collect();
        let mut expected: Vec<_> = expected.iter().map(String::as_str).collect();
        links.sort_unstable();
        expected.sort_unstable();
        links == expected
    }

    #[test]
    fn sheet_link_parity_rejects_missing_extra_and_duplicate() {
        let path = "gerbang/hasil/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/GF-MAC2.md";
        let link = format!("[sheet]({path})");
        let expected = vec![path.to_owned()];
        assert!(sheet_links_match(&link, &expected));
        assert!(!sheet_links_match("", &expected));
        assert!(!sheet_links_match(&link, &[]));
        assert!(!sheet_links_match(&format!("{link} {link}"), &expected));
    }

    #[test]
    fn table_a_matches_embedded_matrix() {
        let entries = support_entries().unwrap();
        let doc = include_str!("../../docs/matriks-kemampuan.md");
        let table = doc
            .split_once("## Table A.")
            .unwrap()
            .1
            .split_once("## Table B.")
            .unwrap()
            .0;
        let mut expected: std::collections::HashMap<_, _> =
            entries.iter().map(|e| (e.key(), e)).collect();
        for row in table.lines().filter(|line| line.starts_with("| `")) {
            let cols: Vec<_> = row
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().trim_matches('`'))
                .collect();
            assert_eq!(cols.len(), 5, "{row}");
            let entry = expected
                .remove(cols[0])
                .expect("unknown or duplicate Table A key");
            assert_eq!(cols[1], entry.code_status, "{row}");
            assert_eq!(cols[2], entry.gate_status, "{row}");
            if let Some((functional, route)) = entry.required_gates() {
                assert_eq!(cols[4], format!("{functional} + {route}"), "{row}");
            }
            assert!(sheet_links_match(cols[3], &entry.evidence), "{row}");
            for path in &entry.evidence {
                assert!(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../docs")
                        .join(path)
                        .is_file(),
                    "{path}"
                );
            }
        }
        assert!(
            expected.is_empty(),
            "missing Table A rows: {:?}",
            expected.keys()
        );
    }

    #[test]
    fn first_physical_pass_changes_only_its_ipc_cell() {
        let mut rows: serde_json::Value = serde_json::from_str(SUPPORT_MATRIX_JSON).unwrap();
        let before = support_cells(parse_entries(&rows.to_string()).unwrap());
        let status = "validation-passed GF-MAC2+GF-LAN 2028-02-29";
        rows[0]["gate_status"] = status.into();
        rows[0]["evidence"] = serde_json::json!([
            "gerbang/hasil/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/GF-MAC2.md",
            "gerbang/hasil/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/GF-LAN.md"
        ]);
        let after = support_cells(parse_entries(&rows.to_string()).unwrap());
        assert_eq!(after[0].status, "passed");
        assert_eq!(before[1..], after[1..]);
        for (field, value) in [
            ("gate_status", "validation-passed GF-LAN 2028-02-29"),
            ("gate_status", "validation-passed GF-WIN+GF-LAN 2028-02-29"),
            ("gate_status", "validation-passed GF-MAC2+GF-LAN 2027-02-29"),
            ("gate_status", "passed"),
            ("code_status", "not-implemented"),
            ("code_status", "unknown"),
        ] {
            let mut invalid = rows.clone();
            invalid[0][field] = value.into();
            assert!(parse_entries(&invalid.to_string()).is_err(), "{value}");
        }
        rows[0]["evidence"][1] = "gerbang/GF-LAN.md".into();
        assert!(parse_entries(&rows.to_string()).is_err());
        rows[0] = rows[1].clone();
        assert!(parse_entries(&rows.to_string()).is_err());
    }

    #[test]
    fn ble_cells_follow_the_ble_build_feature() {
        let cells = support_matrix().unwrap();
        let ble: Vec<_> = cells.iter().filter(|c| c.route == "ble").collect();
        assert!(!ble.is_empty(), "matriks memuat sel rute ble");
        for c in ble {
            assert_eq!(
                c.status == STATUS_NOT_IN_BUILD,
                !cfg!(feature = "ble"),
                "{c:?}"
            );
        }
        for c in cells.iter().filter(|c| c.route != "ble") {
            assert_eq!(
                c.status == STATUS_NOT_IN_BUILD,
                c.os == "linux_wayland" && !cfg!(all(target_os = "linux", feature = "wayland")),
                "{c:?}"
            );
        }
    }

    #[test]
    fn ipc_status_keeps_not_built_and_gate_wins() {
        let e = |code: &str, gate: &str| MatrixEntry {
            os: "windows".into(),
            role: "controller".into(),
            feature: "capture".into(),
            route: "lan".into(),
            code_status: code.into(),
            gate_status: gate.into(),
            evidence: Vec::new(),
        };
        let wait = "pending-validation";
        assert_eq!(e("adapter-compiled", wait).ipc_status(), "adapter-compiled");
        assert_eq!(e("not-compiled", wait).ipc_status(), "not-compiled");
        assert_eq!(e("app-compiled", wait).ipc_status(), wait);
        assert_eq!(e("verified-locally", wait).ipc_status(), wait);
        assert_eq!(e("not-implemented", wait).ipc_status(), "not-implemented");
        let passed = "validation-passed GF-WIN+GF-LAN 2026-12-01";
        assert_eq!(e("adapter-compiled", passed).ipc_status(), "passed");
    }

    #[test]
    fn matrix_os_maps_frozen_os_type() {
        for (os, name) in [
            (Os::Macos, "macos"),
            (Os::Windows, "windows"),
            (Os::Linux, "linux"),
        ] {
            // Nama serde Os = kunci matriks, sehingga `me.os`/`peer.os` langsung cocok.
            assert_eq!(serde_json::to_value(os).unwrap(), serde_json::json!(name));
            assert_eq!(matrix_os(os, false), name);
        }
        assert_eq!(matrix_os(Os::Linux, true), "linux_wayland");
        assert_eq!(matrix_os(Os::Macos, true), "macos");
        assert_eq!(matrix_os(Os::Windows, true), "windows");
    }

    #[test]
    fn frozen_app_state_fixture_uses_matrix_os_values() {
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json")).unwrap();
        let support = raw["support"].as_array().expect("support");
        assert!(!support.is_empty());
        for cell in support {
            let os = cell["os"].as_str().unwrap();
            assert!(MATRIX_OS.contains(&os), "fixture os {os}");
        }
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
    fn check_abs_path_rules() {
        let abs = if cfg!(windows) { "C:\\a\\b" } else { "/a/b" };
        assert!(check_abs_path("p", abs).is_ok());
        for bad in [
            "",
            "rel/x",
            "/a/../b",
            "/a\0b",
            &format!("/{}", "a".repeat(4096)),
        ] {
            assert_eq!(
                check_abs_path("p", bad).unwrap_err().code,
                "argumen_tidak_valid",
                "{bad:?}"
            );
        }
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
