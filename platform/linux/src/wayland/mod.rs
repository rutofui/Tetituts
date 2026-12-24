//! Adaptor Wayland (portal InputCapture/RemoteDesktop/Clipboard lewat ashpd, libei lewat reis,
//! data-control lewat wayland-client). Fitur Cargo `wayland` disertakan oleh desktop.
//! Validasi perangkat GF-WL masih diperlukan. Kode ber-API OS digerbangi
//! `cfg(target_os = "linux")`; logika murni
//! (keymap, mesin keadaan capture, penerjemah inject, uri-list, perakitan monitor) dites di host.
//! Di luar Linux tiap komponen berperilaku seperti kerangka (caps kosong / `Unsupported`).
//! Catatan: merakit adaptor di Linux memulai sesi portal RemoteDesktop di latar (dialog izin),
//! jadi pemilih backend (`lib.rs`, WS-71) memanggil `adapters` hanya bila `integrations.wayland`.
//!
//! KONSTRUKTOR BEKU: `wayland::available() -> bool`,
//! `wayland::adapters(opts: &AdapterOpts) -> io::Result<Adapters>`.

pub mod capture;
pub mod clipboard;
#[cfg(target_os = "linux")]
mod connection;
#[cfg(target_os = "linux")]
mod ei_io;
pub mod inject;
pub mod keymap;
pub mod monitors;
pub mod permissions;
#[cfg(target_os = "linux")]
mod portal_wait;
#[cfg(all(test, target_os = "linux"))]
mod test_bus;
#[cfg(target_os = "linux")]
pub use portal_wait::{defer_input_dialogs, set_input_dialog_parent};

use crate::AdapterOpts;
use std::io;
use tetituts::ports::Adapters;

/// ConnectToEIS was added in version 2 of the RemoteDesktop portal.
const REMOTE_DESKTOP_MIN_VERSION: u32 = 2;

/// Sesi Wayland terdeteksi (jenis sesi Wayland, `WAYLAND_DISPLAY` terisi bila `XDG_SESSION_TYPE` kosong).
pub fn available() -> bool {
    crate::detect_backend_from_env() == crate::Backend::Wayland
}

/// Merakit adaptor Wayland; komponen yang gagal dibuat diganti komponen nol.
/// Session dan power di-overwrite dari akar oleh `crate::adapters`.
pub fn adapters(opts: &AdapterOpts) -> io::Result<Adapters> {
    let clipboard = clipboard::System::new(opts)?;
    #[cfg(target_os = "linux")]
    let mut clipboard = clipboard;
    #[cfg(target_os = "linux")]
    let sink = inject::Sink::arm_with_clipboard(clipboard.portal_fallback(opts));
    #[cfg(not(target_os = "linux"))]
    let sink = inject::Sink::arm();
    let mut set = crate::fallback();
    set.clipboard = Box::new(clipboard);
    if let Ok(sink) = sink {
        set.sink = Box::new(sink);
    }
    if let Ok(source) = capture::Source::new() {
        set.source = Box::new(source);
    }
    if let Ok(monitors) = monitors::Provider::new() {
        set.monitors = Box::new(monitors);
    }
    if let Ok(permissions) = permissions::Os::new() {
        set.permissions = Box::new(permissions);
    }
    Ok(set)
}

// Di Linux `adapters()` nyata: memunculkan dialog RemoteDesktop dan caps bergantung compositor.
#[cfg(all(test, not(target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn skeleton_adapters_are_inert() {
        let set = adapters(&AdapterOpts::default()).unwrap();
        assert_eq!(set.source.caps(), tetituts::ports::SourceCaps::default());
        assert_eq!(set.clipboard.caps(), tetituts::ports::ClipCaps::default());
        assert!(set.ble.is_none());
    }
}
