//! Perintah jaringan (K-5): lan_browse, ble_browse, tailscale_probe, diagnose.
//!
//! Perintah K-5 (WS-02 kerangka, WS-40 S2 badan): diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `on`: `bool`.
//! - `endpoint` (`diagnose`): `String` berisi host, IP, atau `host:port` (tidak kosong, <= 255 karakter), sama dengan
//!   `EngineCommand::Diagnose { endpoint: String }` dan `fixtures/ipc/event_diagnosis.json`
//!   (diagnostik bertahap nama -> TCP -> TLS butuh teks alamat, bukan `Endpoint`).
//!   Objek `{type, value}` ditolak deserialisasi (lihat tes di `main.rs`).

use crate::app_rt::Rt;
use crate::cmd_state::{done, invalid};
use tetituts::engine::api::{EngineCommand, EngineError};

#[tauri::command(async, rename_all = "snake_case")]
pub fn lan_browse(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    browse_lan(&rt, on, discovery_env_disabled())
}

fn browse_lan(rt: &Rt, on: bool, disabled: bool) -> Result<(), EngineError> {
    if disabled {
        return Ok(());
    }
    done(rt, EngineCommand::BrowseLan(on))
}

#[cfg(feature = "dev-hooks")]
fn discovery_env_disabled() -> bool {
    discovery_disabled(std::env::var_os("TETITUTS_NO_DISCOVERY").as_deref())
}

#[cfg(not(feature = "dev-hooks"))]
fn discovery_env_disabled() -> bool {
    false
}

/// Hanya build `dev-hooks`: nilai `TETITUTS_NO_DISCOVERY` yang mematikan penemuan LAN (uji tanpa
/// pengawasan, menghindari dialog Jaringan Lokal macOS). Aturan sama dengan `dev_hooks::parse_bool`:
/// persis `1` = mati; selain itu (kosong, `0`, `true`, tak diset) = penemuan tetap jalan.
/// `lan_browse` lalu membalas `Ok(())` tanpa mengirim `BrowseLan`. Literal nama env sengaja hanya
/// ada di balik cfg ini agar tidak masuk biner distribusi (penanda dev-hooks WS-77).
#[cfg(feature = "dev-hooks")]
fn discovery_disabled(v: Option<&std::ffi::OsStr>) -> bool {
    v.is_some_and(|s| s == "1")
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn ble_browse(rt: tauri::State<'_, Rt>, on: bool) -> Result<(), EngineError> {
    done(&rt, EngineCommand::BrowseBle(on))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn tailscale_probe(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    done(&rt, EngineCommand::ProbeTailscale)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn diagnose(rt: tauri::State<'_, Rt>, endpoint: String) -> Result<(), EngineError> {
    if endpoint.trim().is_empty() || endpoint.len() > 255 {
        return Err(invalid("endpoint: kosong atau lebih dari 255 karakter"));
    }
    done(&rt, EngineCommand::Diagnose { endpoint })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd_state::testkit::Harness;

    #[test]
    fn commands_are_forwarded() {
        let h = Harness::new();
        lan_browse(h.rt(), true).unwrap();
        ble_browse(h.rt(), false).unwrap();
        tailscale_probe(h.rt()).unwrap();
        diagnose(h.rt(), "192.0.2.1:24832".into()).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::BrowseLan(true),
                EngineCommand::BrowseBle(false),
                EngineCommand::ProbeTailscale,
                EngineCommand::Diagnose {
                    endpoint: "192.0.2.1:24832".into()
                },
            ]
        );
    }

    #[test]
    fn diagnose_rejects_empty_or_long_endpoint_without_calling_engine() {
        let h = Harness::new();
        for bad in [String::new(), "  ".into(), "a".repeat(256)] {
            assert_eq!(
                diagnose(h.rt(), bad).unwrap_err().code,
                "argumen_tidak_valid"
            );
        }
        assert!(h.sent().is_empty());
        diagnose(h.rt(), "a".repeat(255)).unwrap();
    }

    #[cfg(feature = "dev-hooks")]
    #[test]
    fn discovery_disabled_only_for_exactly_one() {
        use std::ffi::OsStr;
        assert!(discovery_disabled(Some(OsStr::new("1"))));
        for v in ["", "0", "true", "yes", " 1"] {
            assert!(!discovery_disabled(Some(OsStr::new(v))), "{v:?}");
        }
        assert!(!discovery_disabled(None));
    }

    #[cfg(feature = "dev-hooks")]
    #[test]
    fn browse_lan_skips_engine_when_disabled_and_forwards_otherwise() {
        let h = Harness::new();
        browse_lan(&h.rt(), true, true).unwrap();
        browse_lan(&h.rt(), false, true).unwrap();
        assert!(h.sent().is_empty());
        browse_lan(&h.rt(), true, false).unwrap();
        assert_eq!(h.sent(), vec![EngineCommand::BrowseLan(true)]);
    }
}
