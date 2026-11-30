//! Adaptor Wayland (portal InputCapture/RemoteDesktop/Clipboard lewat ashpd, libei lewat reis,
//! data-control lewat wayland-client). Hanya dengan fitur Cargo `wayland` (bawaan mati).
//! Diisi WS-72 (status `adaptor-terkompilasi` + `menunggu-gerbang` GF-WL; belum pernah dijalankan
//! di compositor nyata). Kode ber-API OS digerbangi `cfg(target_os = "linux")`; logika murni
//! (keymap, mesin keadaan capture, penerjemah inject, uri-list, perakitan monitor) dites di host.
//! Di luar Linux tiap komponen berperilaku seperti kerangka (caps kosong / `Unsupported`).
//! Catatan: merakit adaptor di Linux memulai sesi portal RemoteDesktop di latar (dialog izin),
//! jadi pemilih backend (`lib.rs`, WS-71) memanggil `adapters` hanya bila `experimental.wayland`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `wayland::available() -> bool`,
//! `wayland::adapters(opts: &AdapterOpts) -> io::Result<Adapters>`.
//! Pengisi: WS-72. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

pub mod capture;
pub mod clipboard;
#[cfg(target_os = "linux")]
mod ei_io;
pub mod inject;
pub mod keymap;
pub mod monitors;
pub mod permissions;

use crate::AdapterOpts;
use std::io;
use tetituts::ports::Adapters;

/// Sesi Wayland terdeteksi (jenis sesi Wayland, `WAYLAND_DISPLAY` terisi bila `XDG_SESSION_TYPE` kosong).
pub fn available() -> bool {
    crate::detect_backend_from_env() == crate::Backend::Wayland
}

/// Merakit adaptor Wayland; komponen yang gagal dibuat diganti komponen nol.
/// Session dan power di-overwrite dari akar oleh `crate::adapters`.
pub fn adapters(opts: &AdapterOpts) -> io::Result<Adapters> {
    use crate::zero;
    Ok(Adapters {
        sink: match inject::Sink::arm() {
            Ok(s) => Box::new(s),
            Err(_) => Box::new(zero::NullSink::default()),
        },
        source: match capture::Source::new() {
            Ok(s) => Box::new(s),
            Err(_) => Box::new(zero::NullSource),
        },
        monitors: match monitors::Provider::new() {
            Ok(m) => Box::new(m),
            Err(_) => Box::new(zero::NullMonitors),
        },
        clipboard: match clipboard::System::new(opts) {
            Ok(c) => Box::new(c),
            Err(_) => Box::new(zero::NullClipboard),
        },
        session: Box::new(zero::NullSession),
        permissions: match permissions::Os::new() {
            Ok(p) => Box::new(p),
            Err(_) => Box::new(zero::NullPermissions),
        },
        power: Box::new(zero::NullPower),
        ble: None,
    })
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
