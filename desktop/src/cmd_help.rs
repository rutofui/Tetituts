//! The troubleshooting guide inside the app. A connection problem is the most
//! common reason to open it, so it must not depend on a network.

/// The guide as written in `docs/`. The UI shows one section at a time.
#[tauri::command]
pub fn help_text() -> &'static str {
    include_str!("../../docs/troubleshooting.md")
}
