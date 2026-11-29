//! Perintah status aplikasi dan izin OS (K-5): app_state, set_listening, set_controller, os_permissions_status, os_permissions_request.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe
//! argumen:
//! - `on`: `bool`; `which`: `ports::PermKind` (snake_case: `post_events`, `listen_events`,
//!   `accessibility`, `local_network`, `bluetooth`, `pasteboard`; nilai lain ditolak).
//! - Hasil: `serde_json::Value` (`AppState`/`PermStatus` diserialisasi WS-40) atau `()`.

use serde_json::Value;
use tetituts::engine::api::EngineError;
use tetituts::engine::api::SupportCell;
use tetituts::ports::PermKind;
use tetituts::proto::Os;

/// Matriks dukungan yang disematkan ke biner (K-7). Diteruskan ke
/// `EngineConfig.support` oleh WS-40; belum dipakai di kerangka ini.
#[allow(dead_code)]
pub const SUPPORT_MATRIX_JSON: &str = include_str!("../support-matrix.json");

/// Nilai `os` yang sah di `support-matrix.json` (KONTRAK WS-02, papan):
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

/// Kunci `os` matriks untuk sebuah perangkat (KONTRAK WS-02): `Os` apa adanya,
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

/// Mengurai [`SUPPORT_MATRIX_JSON`] ke tipe K-4.
#[allow(dead_code)]
pub fn support_matrix() -> Result<Vec<SupportCell>, serde_json::Error> {
    serde_json::from_str(SUPPORT_MATRIX_JSON)
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn app_state() -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn set_listening(on: bool) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn set_controller(on: bool) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn os_permissions_status() -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn os_permissions_request(which: PermKind) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_matrix_deserializes_and_all_cells_wait_for_gate() {
        let cells = support_matrix().expect("support-matrix.json harus sah");
        assert!(!cells.is_empty());
        for cell in &cells {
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
            // Plan WS-79: drag native Windows/X11 (dan Wayland, tak direncanakan)
            // `belum dikerjakan`; selain itu semua `menunggu-gerbang` (WS-02 sub-tugas 7).
            let expected = if cell.feature == "drag_native" && cell.os != "macos" {
                "belum dikerjakan"
            } else {
                "menunggu-gerbang"
            };
            assert_eq!(cell.status, expected, "{cell:?}");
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
    fn matrix_os_maps_frozen_os_type() {
        for (os, name) in [
            (Os::Macos, "macos"),
            (Os::Windows, "windows"),
            (Os::Linux, "linux"),
        ] {
            // Nama serde Os (K-4) = kunci matriks, sehingga `me.os`/`peer.os` langsung cocok.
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
    fn state_commands_are_not_available() {
        assert_eq!(app_state().unwrap_err().code, "belum_tersedia");
        assert_eq!(set_listening(true).unwrap_err().code, "belum_tersedia");
        assert_eq!(set_controller(false).unwrap_err().code, "belum_tersedia");
        assert_eq!(os_permissions_status().unwrap_err().code, "belum_tersedia");
        assert_eq!(
            os_permissions_request(PermKind::Accessibility)
                .unwrap_err()
                .code,
            "belum_tersedia"
        );
    }
}
