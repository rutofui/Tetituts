//! Paket platform macOS (K-8): adaptor port K-3 (`tetituts::ports`) untuk macOS.
//!
//! Isi per modul (desain: `rincian/WS-01-desain.md`):
//! - murni (dikompilasi di host mana pun): `keymap`, `repeat`;
//! - adaptor OS (`cfg(target_os = "macos")`): `inject`, `capture`, `cursor`, `monitors`, `session`,
//!   `permissions`, `power`, `clipboard`, `drag`, `display`;
//! - `selftest` (fitur `dev-hooks`, bawaan mati): pustaka biner `tetituts-selftest` (K-9, K-LAPORAN).
//!
//! `adapters(opts)` (K-8) merangkai semua komponen. Untuk tiap komponen dicoba konstruktor nyata;
//! bila gagal dipakai komponen nol (`zero`), sehingga hasilnya selalu `Ok` selama tidak ada galat fatal.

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

/// Opsi adaptor (K-8; sama di macOS, Windows, Linux). Bukan kait uji.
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

/// Merangkai semua adaptor macOS (K-8). Komponen yang konstruktornya gagal diganti komponen nol.
/// `ble` selalu `None`: desktop yang mengisinya dari `platform/ble` (WS-74).
#[cfg(target_os = "macos")]
pub fn adapters(opts: &AdapterOpts) -> std::io::Result<tetituts::ports::Adapters> {
    use tetituts::ports::{
        ClipboardBackend, InputSink, InputSource, MonitorProvider, OsPermissions, PowerHint,
        SessionWatch,
    };
    let sink: Box<dyn InputSink> = match inject::Sink::arm() {
        Ok(s) => Box::new(s),
        Err(_) => Box::new(zero::NullSink::default()),
    };
    let source: Box<dyn InputSource> = match capture::Source::new() {
        Ok(s) => Box::new(s),
        Err(_) => Box::new(zero::NullSource),
    };
    let monitors: Box<dyn MonitorProvider> = match monitors::Provider::new() {
        Ok(m) => Box::new(m),
        Err(_) => Box::new(zero::NullMonitors),
    };
    let clipboard: Box<dyn ClipboardBackend> = match clipboard::System::new(opts) {
        Ok(c) => Box::new(c),
        Err(_) => Box::new(zero::NullClipboard),
    };
    let session: Box<dyn SessionWatch> = match session::Watch::new() {
        Ok(s) => Box::new(s),
        Err(_) => Box::new(zero::NullSession),
    };
    let permissions: Box<dyn OsPermissions> = match permissions::Os::new() {
        Ok(p) => Box::new(p),
        Err(_) => Box::new(zero::NullPermissions),
    };
    let power: Box<dyn PowerHint> = match power::Guard::new(opts) {
        Ok(p) => Box::new(p),
        Err(_) => Box::new(zero::NullPower),
    };
    Ok(tetituts::ports::Adapters {
        sink,
        source,
        monitors,
        clipboard,
        session,
        permissions,
        power,
        ble: None,
    })
}

/// Komponen nol: pengganti yang aman bila konstruktor nyata gagal (tidak pernah panik).
#[cfg(target_os = "macos")]
mod zero {
    use std::io;
    use std::path::PathBuf;
    use std::sync::mpsc::{Sender, SyncSender};
    use tetituts::lease::Input;
    use tetituts::ports::{
        CaptureControl, Captured, ClipCaps, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend,
        InputSink, InputSource, MonitorProvider, OsPermissions, PermKind, PermState, PermStatus,
        PowerHint, SessionEvent, SessionWatch, SinkCaps, SourceCaps,
    };
    use tetituts::proto::MonitorInfo;

    fn unsupported(what: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{what}: komponen nol (adaptor macOS tidak tersedia)"),
        )
    }

    /// Sink nol: caps semua false; `dispatch` Ok dan dihitung sebagai tak didukung.
    #[derive(Default)]
    pub struct NullSink {
        unsupported: u64,
    }
    impl InputSink for NullSink {
        fn caps(&self) -> SinkCaps {
            SinkCaps::default()
        }
        fn set_monitors(&mut self, _monitors: &[MonitorInfo]) {}
        fn dispatch(&mut self, _input: Input) -> io::Result<()> {
            self.unsupported += 1;
            Ok(())
        }
        fn unsupported_count(&self) -> u64 {
            self.unsupported
        }
        fn cleanup_pending(&self) -> bool {
            false
        }
        fn finish_cleanup(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Source nol: `start` selalu gagal Unsupported (U-3(o)).
    pub struct NullSource;
    impl InputSource for NullSource {
        fn caps(&self) -> SourceCaps {
            SourceCaps::default()
        }
        fn start(&mut self, _events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
            Err(unsupported("capture"))
        }
    }

    pub struct NullMonitors;
    impl MonitorProvider for NullMonitors {
        fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
            Ok(Vec::new())
        }
        fn watch(&self, _changed: Sender<()>) {}
    }

    pub struct NullClipboard;
    impl ClipboardBackend for NullClipboard {
        fn caps(&self) -> ClipCaps {
            ClipCaps::default()
        }
        fn change_token(&self) -> u64 {
            0
        }
        fn peek(&self) -> io::Result<ClipMeta> {
            Err(unsupported("clipboard"))
        }
        fn read(&self) -> io::Result<ClipRead> {
            Err(unsupported("clipboard"))
        }
        fn write_text(&mut self, _text: &str, _expect: u64) -> Result<u64, ClipWriteError> {
            Err(ClipWriteError::Io(unsupported("clipboard")))
        }
        fn write_files(&mut self, _paths: &[PathBuf], _expect: u64) -> Result<u64, ClipWriteError> {
            Err(ClipWriteError::Io(unsupported("clipboard")))
        }
        fn clear_if_token(&mut self, _token: u64) -> io::Result<bool> {
            Err(unsupported("clipboard"))
        }
    }

    pub struct NullSession;
    impl SessionWatch for NullSession {
        fn watch(&self, _events: Sender<SessionEvent>) {}
    }

    pub struct NullPermissions;
    impl OsPermissions for NullPermissions {
        fn status(&self) -> PermStatus {
            PermStatus::uniform(PermState::NotApplicable)
        }
        fn request(&self, _which: PermKind) -> io::Result<()> {
            Err(unsupported("permissions"))
        }
    }

    pub struct NullPower;
    impl PowerHint for NullPower {
        fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
            Box::new(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::mpsc::{channel, sync_channel};
        use tetituts::lease::Input;

        #[test]
        fn null_sink_counts_and_never_fails() {
            let mut s = NullSink::default();
            assert_eq!(s.caps(), SinkCaps::default());
            assert!(s.dispatch(Input::Motion { dx: 1, dy: 2 }).is_ok());
            assert!(s.dispatch(Input::Scroll { dx: 0, dy: 120 }).is_ok());
            assert_eq!(s.unsupported_count(), 2);
            assert!(!s.cleanup_pending());
            assert!(s.finish_cleanup().is_ok());
        }

        #[test]
        fn null_source_start_is_unsupported() {
            let mut s = NullSource;
            assert_eq!(s.caps(), SourceCaps::default());
            let (tx, _rx) = sync_channel(1);
            let err = s.start(tx).err().expect("harus gagal");
            assert_eq!(err.kind(), io::ErrorKind::Unsupported);
        }

        #[test]
        fn null_monitors_and_session_are_inert() {
            let m = NullMonitors;
            assert_eq!(m.monitors().unwrap().len(), 0);
            let (tx, rx) = channel();
            m.watch(tx);
            assert!(rx.try_recv().is_err());
            let (tx, rx) = channel();
            NullSession.watch(tx);
            assert!(rx.try_recv().is_err());
        }

        #[test]
        fn null_clipboard_is_unsupported() {
            let mut c = NullClipboard;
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
            let p = NullPermissions;
            assert_eq!(p.status(), PermStatus::uniform(PermState::NotApplicable));
            assert_eq!(
                p.request(PermKind::PostEvents).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
            let _guard = NullPower.hold_active("uji");
        }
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
        // Clipboard nyata (WS-21): teks dan berkas. `caps()` statis, tidak menyentuh pasteboard.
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
