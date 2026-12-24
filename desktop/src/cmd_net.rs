//! Perintah jaringan: lan_browse, ble_browse, tailscale_probe, diagnose.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `on`: `bool`.
//! - `request_id` (`diagnose`): optional positive JavaScript safe integer.
//! - `endpoint` (`diagnose`): `String` berisi host, IP, atau `host:port`, sama dengan
//!   `EngineCommand::Diagnose { endpoint: String }` dan `fixtures/ipc/event_diagnosis.json`
//!   (diagnostik bertahap nama -> TCP -> TLS butuh teks alamat, bukan `Endpoint`).
//!   Objek `{type, value}` ditolak deserialisasi (lihat tes di `main.rs`).

use crate::app_rt::Rt;
use crate::ipc::invalid;
use tetituts::engine::api::{EngineCommand, EngineError, DEFAULT_PORT};
use tetituts::routes::RouteTarget;

#[tauri::command(async, rename_all = "snake_case")]
pub fn lan_browse(
    rt: tauri::State<'_, Rt>,
    on: bool,
    refresh: Option<bool>,
) -> Result<(), EngineError> {
    browse_lan(&rt, on, refresh.unwrap_or(false), discovery_env_disabled())
}

fn browse_lan(rt: &Rt, on: bool, refresh: bool, disabled: bool) -> Result<(), EngineError> {
    if disabled {
        return Ok(());
    }
    if refresh {
        if !on {
            return Err(invalid("Turn on discovery before searching again."));
        }
        return rt.done(EngineCommand::RefreshLan);
    }
    rt.done(EngineCommand::BrowseLan(on))
}

#[cfg(feature = "dev-hooks")]
pub(crate) fn discovery_env_disabled() -> bool {
    discovery_disabled(std::env::var_os("TETITUTS_NO_DISCOVERY").as_deref())
}

#[cfg(not(feature = "dev-hooks"))]
pub(crate) fn discovery_env_disabled() -> bool {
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
    rt.done(EngineCommand::BrowseBle(on))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn tailscale_probe(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::ProbeTailscale)
}

/// Batas nama host berlaku sebelum penambahan port. Teruskan ejaan asli
/// karena UI mencocokkan endpoint dengan event hasil diagnosis.
pub(crate) fn validate_ip_endpoint(endpoint: &str) -> Result<(), EngineError> {
    RouteTarget::parse_input(endpoint, DEFAULT_PORT)
        .map(|_| ())
        .map_err(|e| invalid(e.to_string()))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn diagnose(
    rt: tauri::State<'_, Rt>,
    endpoint: String,
    request_id: Option<u64>,
) -> Result<(), EngineError> {
    validate_ip_endpoint(&endpoint)?;
    rt.done(match request_id {
        None => EngineCommand::Diagnose { endpoint },
        Some(request_id @ 1..=9_007_199_254_740_991) => EngineCommand::RequestDiagnosis {
            endpoint,
            request_id,
        },
        Some(_) => return Err(invalid("Invalid connection check ID.")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;

    #[test]
    fn commands_are_forwarded() {
        let h = Harness::new();
        lan_browse(h.rt(), true, None).unwrap();
        lan_browse(h.rt(), true, Some(true)).unwrap();
        assert!(lan_browse(h.rt(), false, Some(true)).is_err());
        ble_browse(h.rt(), false).unwrap();
        tailscale_probe(h.rt()).unwrap();
        diagnose(h.rt(), "192.0.2.1:24832".into(), None).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::BrowseLan(true),
                EngineCommand::RefreshLan,
                EngineCommand::BrowseBle(false),
                EngineCommand::ProbeTailscale,
                EngineCommand::Diagnose {
                    endpoint: "192.0.2.1:24832".into()
                },
            ]
        );
    }

    #[test]
    fn connection_check_ids_are_exact_and_optional() {
        let h = Harness::new();
        let endpoint = "mac.local:24832".to_owned();
        for invalid_id in [0, 1 << 53, u64::MAX] {
            assert!(diagnose(h.rt(), endpoint.clone(), Some(invalid_id)).is_err());
        }
        assert!(diagnose(h.rt(), String::new(), Some(1)).is_err());
        for id in [1, (1 << 53) - 1] {
            diagnose(h.rt(), endpoint.clone(), Some(id)).unwrap();
        }
        assert_eq!(
            h.sent(),
            [1, (1 << 53) - 1].map(|request_id| EngineCommand::RequestDiagnosis {
                endpoint: endpoint.clone(),
                request_id,
            })
        );
    }

    #[test]
    fn diagnose_and_pair_follow_the_manual_address_grammar() {
        use crate::cmd_pairing::pair_with;
        use tetituts::engine::api::{Endpoint, Reply};

        let h = Harness::with_reply(|cmd| match cmd {
            EngineCommand::PairWith { .. } => Ok(Reply::Attempt { attempt: 7 }),
            _ => Ok(Reply::Done),
        });
        let mut expected = Vec::new();
        let cases: Vec<(&str, u16, Option<&str>)> =
            serde_json::from_str(include_str!("../../fixtures/net/manual.json")).unwrap();
        for (input, port, canonical) in cases {
            if port != DEFAULT_PORT {
                continue;
            }
            let endpoint = Endpoint::Ip(input.into());
            let check = diagnose(h.rt(), input.into(), None);
            let pair = pair_with(h.rt(), endpoint.clone());
            if canonical.is_some() {
                check.unwrap();
                pair.unwrap();
                expected.push(EngineCommand::Diagnose {
                    endpoint: input.into(),
                });
                expected.push(EngineCommand::PairWith { endpoint });
            } else {
                assert_eq!(check.unwrap_err().code, "argumen_tidak_valid", "{input:?}");
                assert_eq!(pair.unwrap_err().code, "argumen_tidak_valid", "{input:?}");
            }
        }
        assert_eq!(h.sent(), expected);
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
        browse_lan(&h.rt(), true, true, true).unwrap();
        browse_lan(&h.rt(), false, false, true).unwrap();
        assert!(h.sent().is_empty());
        browse_lan(&h.rt(), true, false, false).unwrap();
        assert_eq!(h.sent(), vec![EngineCommand::BrowseLan(true)]);
    }
}
