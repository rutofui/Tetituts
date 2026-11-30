//! Perintah pairing (K-5): pairing_open, pairing_close, pair_with, pairing_confirm.
//!
//! Perintah K-5 (WS-02 kerangka, WS-40 S2 badan): diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `endpoint`: `Endpoint` (`{type:"ip"|"ble", value}`, value tidak kosong, <= 255 karakter); `attempt`: `u64` (penghitung, angka JSON); `perms`: `Perms`.
//! - Hasil `pair_with`: `Reply::Attempt` -> `{ attempt }`.

use crate::app_rt::Rt;
use crate::cmd_state::{done, invalid, unexpected};
use serde_json::{json, Value};
use tetituts::engine::api::{Endpoint, EngineCommand, EngineError, Reply};
use tetituts::proto::Perms;

#[tauri::command(async, rename_all = "snake_case")]
pub fn pairing_open(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    done(&rt, EngineCommand::OpenPairing)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn pairing_close(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    done(&rt, EngineCommand::ClosePairing)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn pair_with(rt: tauri::State<'_, Rt>, endpoint: Endpoint) -> Result<Value, EngineError> {
    let (Endpoint::Ip(v) | Endpoint::Ble(v)) = &endpoint;
    if v.trim().is_empty() || v.len() > 255 {
        return Err(invalid("endpoint: kosong atau lebih dari 255 karakter"));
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
) -> Result<(), EngineError> {
    done(
        &rt,
        EngineCommand::ConfirmPairing {
            attempt,
            accept,
            perms,
            make_controller,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd_state::testkit::Harness;

    #[test]
    fn open_close_confirm_are_forwarded() {
        let h = Harness::new();
        pairing_open(h.rt()).unwrap();
        pairing_close(h.rt()).unwrap();
        pairing_confirm(h.rt(), 3, true, Perms::default(), true).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::OpenPairing,
                EngineCommand::ClosePairing,
                EngineCommand::ConfirmPairing {
                    attempt: 3,
                    accept: true,
                    perms: Perms::default(),
                    make_controller: true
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
    fn pair_with_rejects_bad_endpoint_without_calling_engine() {
        let h = Harness::with_reply(|_| Ok(Reply::Attempt { attempt: 1 }));
        for ep in [
            Endpoint::Ip(String::new()),
            Endpoint::Ble("  ".into()),
            Endpoint::Ip("a".repeat(256)),
        ] {
            assert_eq!(
                pair_with(h.rt(), ep).unwrap_err().code,
                "argumen_tidak_valid"
            );
        }
        assert!(h.sent().is_empty());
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
