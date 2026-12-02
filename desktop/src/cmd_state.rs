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

/// Nilai `code_status` yang sah di `support-matrix.json` (keputusan M-6).
#[allow(dead_code)]
pub const CODE_STATUSES: [&str; 5] = [
    "terverifikasi-lokal",
    "aplikasi-terkompilasi",
    "adaptor-terkompilasi",
    "belum dikompilasi",
    "belum dikerjakan",
];

/// Satu entri `support-matrix.json`: dua bidang status (keputusan M-6). `code_status` = tingkat
/// kode (bukti WS-80); `gate_status` = `menunggu-gerbang` atau `lulus-gerbang <ID> <tanggal>`.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct MatrixEntry {
    pub os: String,
    pub role: String,
    pub feature: String,
    pub route: String,
    pub code_status: String,
    pub gate_status: String,
}

impl MatrixEntry {
    /// Nilai `SupportCell.status` (bentuk IPC K-4 tidak berubah; `status` tetap string tunggal):
    /// `belum dikerjakan` bila tak ada kode; `lulus` hanya bila gerbang lulus;
    /// `adaptor-terkompilasi`/`belum dikompilasi` diteruskan apa adanya (UI: "Belum pernah
    /// dibangun untuk OS ini"); selain itu `menunggu-gerbang` (UI: "belum terverifikasi").
    pub fn ipc_status(&self) -> &str {
        match self.code_status.as_str() {
            "belum dikerjakan" => "belum dikerjakan",
            _ if self.gate_status.starts_with("lulus-gerbang ") => "lulus",
            s @ ("adaptor-terkompilasi" | "belum dikompilasi") => s,
            _ => "menunggu-gerbang",
        }
    }
}

/// `SupportCell.status` untuk sel yang fiturnya tidak dikompilasi di build ini.
pub const STATUS_NOT_IN_BUILD: &str = "tidak-ada-di-build";

/// Mengurai [`SUPPORT_MATRIX_JSON`] ke entri dua bidang.
#[allow(dead_code)]
pub fn support_entries() -> Result<Vec<MatrixEntry>, serde_json::Error> {
    serde_json::from_str(SUPPORT_MATRIX_JSON)
}

/// Mengurai [`SUPPORT_MATRIX_JSON`] ke tipe K-4 (bentuk IPC lama: satu `status` turunan).
#[allow(dead_code)]
pub fn support_matrix() -> Result<Vec<SupportCell>, serde_json::Error> {
    Ok(support_entries()?
        .into_iter()
        .map(|e| {
            // rute BLE tidak ikut di build tanpa fitur Cargo `ble`; UI menonaktifkan
            // sakelar `experimental.ble` dan menulis "Tidak disertakan di build ini".
            let status = if e.route == "ble" && !cfg!(feature = "ble") {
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
        .collect())
}

// ---------------------------------------------------------------- pembantu bersama

/// Argumen ditolak di batas IPC (`argumen_tidak_valid`); engine tidak dipanggil.
pub(crate) fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::new(codes::INVALID_ARGUMENT, message)
}

/// `Reply` yang tidak cocok dengan perintahnya (bug engine/kontrak): `belum_tersedia`.
pub(crate) fn unexpected() -> EngineError {
    EngineError::new(codes::NOT_AVAILABLE, "balasan engine tak terduga")
}

/// Kirim perintah yang hasilnya `()` (`Reply::Done`).
pub(crate) fn done(rt: &Rt, cmd: EngineCommand) -> Result<(), EngineError> {
    match rt.call(cmd)? {
        Reply::Done => Ok(()),
        _ => Err(unexpected()),
    }
}

pub(crate) fn to_json<T: Serialize>(value: &T) -> Result<Value, EngineError> {
    serde_json::to_value(value)
        .map_err(|e| EngineError::new("galat_serialisasi", format!("gagal menyerialkan: {e}")))
}

/// Jalur dari webview: tidak kosong, panjang <= 4096, tanpa NUL, absolut, tanpa `..`.
pub(crate) fn check_abs_path(what: &str, path: &str) -> Result<(), EngineError> {
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err(invalid(format!(
            "{what}: jalur kosong, terlalu panjang, atau berisi NUL"
        )));
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(invalid(format!("{what}: jalur harus absolut")));
    }
    if p.components().any(|c| c == Component::ParentDir) {
        return Err(invalid(format!("{what}: jalur tidak boleh memuat '..'")));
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
    let mut state = rt
        .state()
        .ok_or_else(|| EngineError::new(codes::NOT_AVAILABLE, "engine belum menerbitkan state"))?;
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
    rt.perms
        .request(which)
        .map_err(|e| EngineError::new("izin_os_gagal", format!("permintaan izin OS gagal: {e}")))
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
            .map_err(|e| EngineError::new(code, format!("gagal membuka Finder: {e}")))?;
        if !status.success() {
            return Err(EngineError::new(
                code,
                format!("Finder gagal menampilkan {}", target.display()),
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
            .map_err(|e| EngineError::new(code, format!("gagal membuka Explorer: {e}")))?;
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
            .map_err(|e| EngineError::new(code, format!("gagal membuka pengelola berkas: {e}")))?;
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
            format!("gagal membaca lokasi aplikasi: {e}"),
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
    crate::runtime::shutdown(&rt);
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

    #[test]
    fn support_matrix_deserializes_and_all_cells_wait_for_gate() {
        let entries = support_entries().expect("support-matrix.json harus sah");
        let cells = support_matrix().expect("support-matrix.json harus sah");
        assert_eq!(entries.len(), cells.len());
        assert!(!cells.is_empty());
        for (e, cell) in entries.iter().zip(&cells) {
            assert!(
                MATRIX_OS.contains(&cell.os.as_str()),
                "os tak dikenal: {cell:?}"
            );
            assert!(
                MATRIX_FEATURES.contains(&(cell.role.as_str(), cell.feature.as_str())),
                "peran/fitur tak dikenal: {cell:?}"
            );
            assert!(
                MATRIX_ROUTES.contains(&cell.route.as_str()),
                "rute tak dikenal: {cell:?}"
            );
            assert!(
                CODE_STATUSES.contains(&e.code_status.as_str()),
                "code_status tak sah: {e:?}"
            );
            // Tidak ada gerbang yang lulus (semua bukti lokal): L-17 mewajibkan label
            // "belum terverifikasi" untuk semua sel.
            assert_eq!(e.gate_status, "menunggu-gerbang", "{e:?}");
            // drag_native: WS-75 BERHENTI (Q-9 b), tak ada kode di OS mana pun. Adaptor yang
            // aplikasinya belum pernah dibangun diteruskan apa adanya; selain itu
            // `menunggu-gerbang`.
            let drag = e.feature == "drag_native";
            assert_eq!(e.code_status == "belum dikerjakan", drag, "{e:?}");
            let expect = match e.code_status.as_str() {
                _ if e.route == "ble" && !cfg!(feature = "ble") => STATUS_NOT_IN_BUILD,
                "belum dikerjakan" => "belum dikerjakan",
                s @ ("adaptor-terkompilasi" | "belum dikompilasi") => s,
                _ => "menunggu-gerbang",
            };
            assert_eq!(cell.status, expect, "{cell:?}");
            if !drag && e.os != "macos" {
                let status = if e.os == "windows" && e.route != "ble" {
                    "aplikasi-terkompilasi"
                } else {
                    "adaptor-terkompilasi"
                };
                assert_eq!(e.code_status, status, "{e:?}");
            }
        }
        let mut keys: Vec<_> = cells
            .iter()
            .map(|c| (&c.os, &c.role, &c.feature, &c.route))
            .collect();
        let total = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), total, "sel ganda di support-matrix.json");
        // Kisi lengkap: tiap OS × (peran, fitur) × rute tepat satu sel.
        assert_eq!(
            total,
            MATRIX_OS.len() * MATRIX_FEATURES.len() * MATRIX_ROUTES.len()
        );
        for feature in ["drag_native", "drop_zone"] {
            for os in MATRIX_OS {
                assert!(
                    cells.iter().any(|c| c.feature == feature && c.os == os),
                    "{feature}/{os} hilang"
                );
            }
        }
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
        assert!(cells
            .iter()
            .filter(|c| c.route != "ble")
            .all(|c| c.status != STATUS_NOT_IN_BUILD));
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
        };
        let wait = "menunggu-gerbang";
        assert_eq!(
            e("adaptor-terkompilasi", wait).ipc_status(),
            "adaptor-terkompilasi"
        );
        assert_eq!(
            e("belum dikompilasi", wait).ipc_status(),
            "belum dikompilasi"
        );
        assert_eq!(e("aplikasi-terkompilasi", wait).ipc_status(), wait);
        assert_eq!(e("terverifikasi-lokal", wait).ipc_status(), wait);
        assert_eq!(e("belum dikerjakan", wait).ipc_status(), "belum dikerjakan");
        let lulus = "lulus-gerbang GF-WIN 2026-12-01";
        assert_eq!(e("adaptor-terkompilasi", lulus).ipc_status(), "lulus");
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
