//! Perintah tata letak (K-5): layout_get, layout_preview, layout_apply.
//!
//! Kerangka perintah K-5 (WS-02). Semua perintah mengembalikan
//! `Err(EngineError::not_available())` (code `belum_tersedia`) tanpa state dan tanpa
//! efek samping; WS-40 mengganti badan fungsi dengan pemanggilan engine. Argumen
//! JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `doc`: `LayoutDoc` (K-6); `req`: `u64` (penghitung, angka JSON).
//! - Hasil: `Value` (`{ doc, detected, routes, conflicts }` / `{ doc, routes, conflicts }`) atau `()`.

use serde_json::Value;
use tetituts::engine::api::EngineError;
use tetituts::layout_doc::LayoutDoc;

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn layout_get() -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn layout_preview(req: u64, doc: LayoutDoc) -> Result<(), EngineError> {
    Err(EngineError::not_available())
}

#[tauri::command(rename_all = "snake_case")]
#[allow(unused_variables)]
pub fn layout_apply(doc: LayoutDoc) -> Result<Value, EngineError> {
    Err(EngineError::not_available())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_are_not_available() {
        assert_eq!(layout_get().unwrap_err().code, "belum_tersedia");
        assert_eq!(
            layout_preview(1, LayoutDoc::default()).unwrap_err().code,
            "belum_tersedia"
        );
        assert_eq!(
            layout_apply(LayoutDoc::default()).unwrap_err().code,
            "belum_tersedia"
        );
    }
}
