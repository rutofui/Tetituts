//! Perintah tata letak (K-5): layout_get, layout_preview, layout_apply.
//!
//! Perintah K-5 (WS-02 kerangka, WS-40 S2 badan): diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `doc`: `LayoutDoc` (K-6); `req`: `u64` (penghitung, angka JSON).
//! - Hasil: `Reply::Layout` -> `{ doc, detected, routes, conflicts }` (`layout_get`) /
//!   `{ doc, routes, conflicts }` (`layout_apply`); `layout_preview` -> `()`, hasilnya lewat event.

use crate::app_rt::Rt;
use crate::cmd_state::{done, to_json, unexpected};
use serde_json::{json, Value};
use tetituts::engine::api::{EngineCommand, EngineError, Reply};
use tetituts::layout_doc::LayoutDoc;

#[tauri::command(async, rename_all = "snake_case")]
pub fn layout_get(rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    match rt.call(EngineCommand::GetLayout)? {
        Reply::Layout {
            doc,
            detected,
            routes,
            conflicts,
        } => Ok(json!({
            "doc": to_json(&doc)?,
            "detected": to_json(&detected)?,
            "routes": to_json(&routes)?,
            "conflicts": to_json(&conflicts)?,
        })),
        _ => Err(unexpected()),
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn layout_preview(
    rt: tauri::State<'_, Rt>,
    req: u64,
    doc: LayoutDoc,
) -> Result<(), EngineError> {
    done(&rt, EngineCommand::PreviewLayout { req, doc })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn layout_apply(rt: tauri::State<'_, Rt>, doc: LayoutDoc) -> Result<Value, EngineError> {
    match rt.call(EngineCommand::ApplyLayout(doc))? {
        Reply::Layout {
            doc,
            routes,
            conflicts,
            ..
        } => Ok(json!({
            "doc": to_json(&doc)?,
            "routes": to_json(&routes)?,
            "conflicts": to_json(&conflicts)?,
        })),
        _ => Err(unexpected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd_state::testkit::Harness;
    use tetituts::engine::api::AppState;

    fn layout_reply() -> Reply {
        let state: AppState =
            serde_json::from_str(include_str!("../../fixtures/ipc/app_state.json")).unwrap();
        let l = state.layout;
        Reply::Layout {
            doc: l.doc,
            detected: l.detected,
            routes: l.routes,
            conflicts: l.conflicts,
        }
    }

    #[test]
    fn layout_get_has_four_keys() {
        let h = Harness::with_reply(|_| Ok(layout_reply()));
        let v = layout_get(h.rt()).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["conflicts", "detected", "doc", "routes"]);
        assert_eq!(h.sent(), vec![EngineCommand::GetLayout]);
    }

    #[test]
    fn layout_apply_has_three_keys_and_forwards_doc() {
        let h = Harness::with_reply(|_| Ok(layout_reply()));
        let doc = LayoutDoc::default();
        let v = layout_apply(h.rt(), doc.clone()).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["conflicts", "doc", "routes"]);
        assert_eq!(h.sent(), vec![EngineCommand::ApplyLayout(doc)]);
    }

    #[test]
    fn layout_preview_forwards_and_wrong_reply_is_error() {
        let h = Harness::new();
        layout_preview(h.rt(), 5, LayoutDoc::default()).unwrap();
        assert_eq!(
            h.sent(),
            vec![EngineCommand::PreviewLayout {
                req: 5,
                doc: LayoutDoc::default()
            }]
        );
        // Done bukan Layout
        assert_eq!(layout_get(h.rt()).unwrap_err().code, "belum_tersedia");
        assert_eq!(
            layout_apply(h.rt(), LayoutDoc::default()).unwrap_err().code,
            "belum_tersedia"
        );
    }
}
