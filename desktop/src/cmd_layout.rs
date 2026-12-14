//! Perintah tata letak: layout_get, layout_preview, layout_apply.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `doc`: `LayoutDoc`; `req`: `u64` (penghitung, angka JSON).
//! - `base`: dokumen lengkap saat edit dimulai. Editor menyertakannya agar mendapat
//!   `base_detected` opsional membandingkan monitor yang terdeteksi saat itu.
//!   Perubahan basis menghasilkan `layout_conflict`. Pemanggil lama tanpa basis tetap didukung.
//! - Hasil: `Reply::Layout` -> `{ doc, detected, routes, conflicts }` (`layout_get`) /
//!   `{ doc, routes, conflicts }` (`layout_apply`). Keduanya bisa menyertakan
//!   `profile` (ringkasan saja, tanpa dokumen lain). `layout_preview` -> `()`, hasilnya lewat event.

use crate::app_rt::Rt;
use crate::ipc::{invalid, to_json, unexpected};
use serde_json::{json, Value};
use tetituts::engine::api::{DetectedMonitors, EngineCommand, EngineError, Reply};
use tetituts::layout_doc::LayoutDoc;

#[tauri::command(async, rename_all = "snake_case")]
pub fn layout_get(rt: tauri::State<'_, Rt>) -> Result<Value, EngineError> {
    match rt.call(EngineCommand::GetLayout)? {
        Reply::Layout {
            profile,
            doc,
            detected,
            routes,
            conflicts,
        } => to_json(&tetituts::engine::api::LayoutView {
            profile,
            doc,
            detected,
            routes,
            conflicts,
        }),
        _ => Err(unexpected()),
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn layout_preview(
    rt: tauri::State<'_, Rt>,
    req: u64,
    doc: LayoutDoc,
) -> Result<(), EngineError> {
    rt.done(EngineCommand::PreviewLayout { req, doc })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn layout_apply(
    rt: tauri::State<'_, Rt>,
    doc: LayoutDoc,
    base: Option<LayoutDoc>,
    base_detected: Option<Vec<DetectedMonitors>>,
) -> Result<Value, EngineError> {
    let command = match base {
        Some(base) => EngineCommand::ApplyLayoutIfCurrent {
            base,
            base_detected,
            doc,
        },
        None if base_detected.is_some() => {
            return Err(invalid(
                "Monitor detection requires the editor base document.",
            ))
        }
        None => EngineCommand::ApplyLayout(doc),
    };
    match rt.call(command)? {
        Reply::Layout {
            profile,
            doc,
            routes,
            conflicts,
            ..
        } => {
            let mut result = json!({ "doc": to_json(&doc)?, "routes": to_json(&routes)?, "conflicts": to_json(&conflicts)? });
            if let Some(profile) = profile {
                result["profile"] = to_json(&profile)?;
            }
            Ok(result)
        }
        _ => Err(unexpected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;
    use tetituts::engine::api::AppState;

    fn layout_reply() -> Reply {
        let state: AppState = crate::testkit::fixture_state();
        let l = state.layout;
        Reply::Layout {
            profile: l.profile,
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
        let v = layout_apply(h.rt(), doc.clone(), None, None).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["conflicts", "doc", "routes"]);
        assert_eq!(h.sent(), vec![EngineCommand::ApplyLayout(doc)]);
    }

    #[test]
    fn layout_apply_forwards_editor_base_and_conflict_reason() {
        let h = Harness::with_reply(|_| Err(EngineError::new("layout_conflict", "Changed")));
        let doc = LayoutDoc::default();
        let base = LayoutDoc::empty();
        let result = layout_apply(h.rt(), doc.clone(), Some(base.clone()), Some(vec![]));
        assert_eq!(result.unwrap_err().code, "layout_conflict");
        assert_eq!(
            h.sent(),
            vec![EngineCommand::ApplyLayoutIfCurrent {
                base,
                base_detected: Some(vec![]),
                doc
            }]
        );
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
            layout_apply(h.rt(), LayoutDoc::default(), None, None)
                .unwrap_err()
                .code,
            "belum_tersedia"
        );
    }
}
