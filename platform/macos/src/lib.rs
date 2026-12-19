//! Paket platform macOS: adaptor port K-3 (`tetituts::ports`) untuk macOS.
//!
//! Isi per modul:
//! - murni (dikompilasi di host mana pun): `keymap`, `repeat`;
//! - adaptor OS (`cfg(target_os = "macos")`): `inject`, `capture`, `cursor`, `monitors`, `session`,
//!   `permissions`, `power`, `clipboard`, `drag`, `display`;
//! - `selftest` (fitur `dev-hooks`, bawaan mati): pustaka biner `tetituts-selftest` (K-LAPORAN).
//!
//! `adapters(opts)` merangkai semua komponen. Untuk tiap komponen dicoba konstruktor nyata;
//! bila gagal dipakai komponen nol (`Adapters::unavailable`), sehingga hasilnya selalu `Ok` selama tidak ada galat fatal.

#[cfg(any(target_os = "macos", test))]
mod event_flags;
#[cfg(any(target_os = "macos", test))]
mod held;
pub mod keymap;
pub mod repeat;

#[cfg(target_os = "macos")]
pub mod capture;
#[cfg(target_os = "macos")]
pub mod clipboard;
#[cfg(target_os = "macos")]
pub mod cursor;
#[cfg(target_os = "macos")]
pub mod display;
#[cfg(target_os = "macos")]
pub mod drag;
#[cfg(any(target_os = "macos", test))]
pub mod edge_drop;
#[cfg(target_os = "macos")]
pub mod folder_drop;
#[cfg(target_os = "macos")]
pub mod inject;
#[cfg(target_os = "macos")]
pub mod monitors;
#[cfg(target_os = "macos")]
pub mod permissions;
#[cfg(target_os = "macos")]
pub mod power;
#[cfg(all(target_os = "macos", feature = "dev-hooks"))]
pub mod selftest;
#[cfg(target_os = "macos")]
pub mod session;

/// Opsi adaptor (sama di macOS, Windows, Linux). Bukan kait uji.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AdapterOpts {
    /// Nama profil (`--profile`); kosong = bawaan. Dipakai sebagai bagian penanda asal clipboard
    /// dan alasan penjaga aktivitas.
    pub profile: String,
}

impl AdapterOpts {
    pub fn new(profile: impl Into<String>) -> Self {
        AdapterOpts {
            profile: profile.into(),
        }
    }
}

/// Merangkai semua adaptor macOS. Komponen yang konstruktornya gagal diganti komponen nol.
/// `ble` selalu `None`: desktop yang mengisinya dari `platform/ble`.
#[cfg(target_os = "macos")]
pub fn adapters(opts: &AdapterOpts) -> std::io::Result<tetituts::ports::Adapters> {
    let mut set = fallback();
    if let Ok(sink) = inject::Sink::arm() {
        set.sink = Box::new(sink);
    }
    if let Ok(source) = capture::Source::new() {
        set.source = Box::new(source);
    }
    if let Ok(monitors) = monitors::Provider::new() {
        set.monitors = Box::new(monitors);
    }
    if let Ok(clipboard) = clipboard::System::new(opts) {
        set.clipboard = Box::new(clipboard);
    }
    if let Ok(session) = session::Watch::new() {
        set.session = Box::new(session);
    }
    if let Ok(permissions) = permissions::Os::new() {
        set.permissions = Box::new(permissions);
    }
    if let Ok(power) = power::Guard::new(opts) {
        set.power = Box::new(power);
    }
    Ok(set)
}

#[cfg(any(target_os = "macos", test))]
fn fallback() -> tetituts::ports::Adapters {
    tetituts::ports::Adapters::unavailable("null component (the macOS adapter is unavailable)")
}

#[cfg(test)]
mod fallback_tests {
    use super::*;
    use std::io;
    use std::sync::mpsc::{channel, sync_channel};
    use tetituts::lease::Input;
    use tetituts::ports::*;

    #[test]
    fn null_sink_counts_and_never_fails() {
        let mut s = fallback().sink;
        assert_eq!(s.caps(), SinkCaps::default());
        assert!(s.dispatch(Input::Motion { dx: 1, dy: 2 }).is_ok());
        assert!(s.dispatch(Input::Scroll { dx: 0, dy: 120 }).is_ok());
        assert_eq!(s.unsupported_count(), 2);
        assert!(!s.cleanup_pending());
        assert!(s.finish_cleanup().is_ok());
    }

    #[test]
    fn null_source_start_is_unsupported() {
        let mut s = fallback().source;
        assert_eq!(s.caps(), SourceCaps::default());
        let (tx, _rx) = sync_channel(1);
        let err = s.start(tx).err().expect("harus gagal");
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn null_monitors_and_session_are_inert() {
        let m = fallback().monitors;
        assert_eq!(m.monitors().unwrap().len(), 0);
        let (tx, rx) = channel();
        m.watch(tx);
        assert!(rx.try_recv().is_err());
        let (tx, rx) = channel();
        fallback().session.watch(tx);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn null_clipboard_is_unsupported() {
        let mut c = fallback().clipboard;
        assert_eq!(c.caps(), ClipCaps::default());
        assert_eq!(c.change_token(), 0);
        assert_eq!(c.peek().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(c.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(matches!(c.write_text("x", 0), Err(ClipWriteError::Io(_))));
        assert!(matches!(c.write_files(&[], 0), Err(ClipWriteError::Io(_))));
        assert!(c.clear_if_token(0).is_err());
    }

    #[test]
    fn null_permissions_and_power() {
        let p = fallback().permissions;
        assert_eq!(p.status(), PermStatus::uniform(PermState::NotApplicable));
        assert_eq!(
            p.request(PermKind::PostEvents).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        let _guard = fallback().power.hold_active("uji");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_opts_new_and_default() {
        assert_eq!(AdapterOpts::default().profile, "");
        assert_eq!(AdapterOpts::new("uji").profile, "uji");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adapters_always_ok_without_ble() {
        let a = adapters(&AdapterOpts::new("uji")).expect("adapters harus Ok");
        assert!(a.ble.is_none());
        // Clipboard nyata: teks dan berkas. `caps()` statis, tidak menyentuh pasteboard.
        assert_eq!(
            a.clipboard.caps(),
            tetituts::ports::ClipCaps {
                text: true,
                files: true
            }
        );
        let _ = a.permissions.status();
    }
}
