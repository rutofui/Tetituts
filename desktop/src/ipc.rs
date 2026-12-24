//! Validasi argumen dan serialisasi nilai yang melintasi batas IPC desktop.

use serde::Serialize;
use serde_json::Value;
use std::path::{Component, Path};
use tetituts::engine::api::{codes, AppState, EngineError};

pub(crate) fn unavailable(reason: &str) -> EngineError {
    EngineError::new(codes::NOT_AVAILABLE, reason)
}

pub(crate) fn state_unavailable() -> EngineError {
    unavailable("The engine has not published its state yet.")
}

pub(crate) fn state_json(state: &mut AppState) -> Result<Value, EngineError> {
    // Recompute from the original deadline on every delivery, including replay.
    state.refresh_answer_times(std::time::Instant::now());
    let mut value = to_json(state)?;
    if let Some(view) = state.backends {
        let keys = view.desktop.session.unsupported_return_keys();
        if !keys.is_empty() {
            value["backends"]["unsupported_return_keys"] = to_json(keys)?;
        }
    }
    Ok(value)
}

/// Argumen ditolak di batas IPC (`argumen_tidak_valid`); engine tidak dipanggil.
pub(crate) fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::new(codes::INVALID_ARGUMENT, message)
}

/// Session generations are decimal strings in WebView IPC so values above
/// JavaScript's integer precision limit survive a round trip.
pub(crate) fn session_id(value: &str) -> Option<u64> {
    value.parse::<u64>().ok().filter(|n| n.to_string() == value)
}

/// `Reply` yang tidak cocok dengan perintahnya (bug engine/kontrak): `belum_tersedia`.
pub(crate) fn unexpected() -> EngineError {
    EngineError::new(codes::NOT_AVAILABLE, "Unexpected response from the engine.")
}

pub(crate) fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<Value, EngineError> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
