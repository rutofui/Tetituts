//! Perintah pairing: pairing_open, pairing_close, pair_with, pairing_confirm.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `endpoint`: `Endpoint` (`{type:"ip"|"ble", value}`, IP atau ID BLE sesuai `routes`); `attempt`: `u64` (penghitung, angka JSON); `perms`: `Perms`.
//! - `request`: usulan opsional pemrakarsa untuk ditinjau di komputer penerima.
//! - Hasil `pair_with`: `Reply::Attempt` -> `{ attempt }`.

use crate::app_rt::Rt;
use crate::cmd_net::validate_ip_endpoint;
use crate::ipc::{invalid, unexpected};
use serde_json::{json, Value};
use tetituts::engine::api::{Endpoint, EngineCommand, EngineError, PairingRequest, Reply};
use tetituts::proto::Perms;
use tetituts::routes::{valid_ble_id, RouteParseError};

#[tauri::command(async, rename_all = "snake_case")]
pub fn pairing_open(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::OpenPairing)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn pairing_close(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::ClosePairing)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn pair_with(rt: tauri::State<'_, Rt>, endpoint: Endpoint) -> Result<Value, EngineError> {
    match &endpoint {
        Endpoint::Ip(input) => validate_ip_endpoint(input)?,
        Endpoint::Ble(id) if !valid_ble_id(id) => {
            return Err(invalid(RouteParseError::BadBleId.to_string()));
        }
        Endpoint::Ble(_) => {}
    }
    match rt.call(EngineCommand::PairWith { endpoint })? {
        Reply::Attempt { attempt } => Ok(json!({ "attempt": attempt })),
        _ => Err(unexpected()),
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn pairing_confirm(
    rt: tauri::State<'_, Rt>,
    attempt: u64,
    accept: bool,
    perms: Perms,
    make_controller: bool,
    request: Option<PairingRequest>,
) -> Result<(), EngineError> {
    rt.done(EngineCommand::ConfirmPairing {
        attempt,
        accept,
        perms,
        make_controller,
        request,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;

    #[test]
    fn open_close_confirm_are_forwarded() {
        let h = Harness::new();
        pairing_open(h.rt()).unwrap();
        pairing_close(h.rt()).unwrap();
        pairing_confirm(h.rt(), 3, true, Perms::default(), true, None).unwrap();
        let request = PairingRequest {
            control: true,
            ..PairingRequest::default()
        };
        pairing_confirm(h.rt(), 4, true, Perms::default(), true, Some(request)).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::OpenPairing,
                EngineCommand::ClosePairing,
                EngineCommand::ConfirmPairing {
                    attempt: 3,
                    accept: true,
                    perms: Perms::default(),
                    make_controller: true,
                    request: None,
                },
                EngineCommand::ConfirmPairing {
                    attempt: 4,
                    accept: true,
                    perms: Perms::default(),
                    make_controller: true,
                    request: Some(request),
                }
            ]
        );
    }

    #[test]
    fn pair_with_returns_attempt_object() {
        let h = Harness::with_reply(|_| Ok(Reply::Attempt { attempt: 7 }));
        let v = pair_with(h.rt(), Endpoint::Ip("192.0.2.1:24832".into())).unwrap();
        assert_eq!(v, json!({ "attempt": 7 }));
        assert_eq!(
            h.sent(),
            vec![EngineCommand::PairWith {
                endpoint: Endpoint::Ip("192.0.2.1:24832".into())
            }]
        );
    }

    #[test]
    fn pair_with_only_forwards_valid_ble_identifiers() {
        let h = Harness::with_reply(|_| Ok(Reply::Attempt { attempt: 1 }));
        let cases: Vec<(String, bool)> =
            serde_json::from_str(include_str!("../../fixtures/net/ble_ids.json")).unwrap();
        let mut expected = Vec::new();
        for (id, valid) in cases {
            let endpoint = Endpoint::Ble(id);
            let result = pair_with(h.rt(), endpoint.clone());
            if valid {
                result.unwrap();
                expected.push(EngineCommand::PairWith { endpoint });
            } else {
                assert_eq!(
                    result.unwrap_err().code,
                    "argumen_tidak_valid",
                    "{endpoint:?}"
                );
            }
        }
        assert_eq!(h.sent(), expected);
    }

    #[test]
    fn pair_with_unexpected_reply_is_an_error() {
        let h = Harness::new(); // Done, bukan Attempt
        assert_eq!(
            pair_with(h.rt(), Endpoint::Ip("x".into()))
                .unwrap_err()
                .code,
            "belum_tersedia"
        );
    }
}
