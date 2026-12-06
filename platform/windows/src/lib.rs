//! Paket platform Windows. Modul murni (`keymap`, `scroll`, `monitor_layout`, `repeat`)
//! tidak digerbangi `cfg` agar tesnya berjalan di host mana pun; `chord_state` (keputusan capture)
//! juga murni. `clipboard`, `permissions`, `power`, `session` digerbangi `cfg(any(windows, test))`:
//! bagian murninya (logika) dites di host, bagian FFI-nya `cfg(windows)` di dalam berkas. `capture`,
//! `cursor`, `drag`, `inject`, `monitors` hanya dikompilasi di Windows. Semua modul dideklarasikan di
//! sini (WS-70 tidak menambah modul); `drag` tetap kerangka (Q-9 (b)).
//!
//! `adapters(opts)`: tiap komponen mencoba konstruktor nyata; bila `Err`, dipakai komponen nol dari
//! `mod zero` (kemampuan kosong). Di bukan-Windows semuanya komponen nol. Di Windows `adapters`
//! juga memulihkan kursor sistem (sisa proses yang mati saat `Suppress`) dan memasang kait panik
//! yang memulihkannya.

pub mod keymap;
pub mod monitor_layout;
pub mod repeat;
pub mod scroll;

// Dipakai capture (cfg(windows)); di host hanya tesnya yang memakai sebagian, maka dead_code diizinkan.
#[allow(dead_code)]
mod chord_state;

#[cfg(windows)]
pub mod capture;
#[cfg(any(windows, test))]
pub mod clipboard;
#[cfg(windows)]
pub mod cursor;
#[cfg(windows)]
pub mod drag;
#[cfg(windows)]
pub mod inject;
#[cfg(windows)]
pub mod monitors;
#[cfg(any(windows, test))]
pub mod permissions;
#[cfg(any(windows, test))]
pub mod power;
#[cfg(any(windows, test))]
pub mod session;

use std::io;
use tetituts::ports::Adapters;

/// Opsi adaptor (sama di macos, windows, linux). Bukan kait uji.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AdapterOpts {
    /// Nama profil (`--profile`); kosong = bawaan. Dipakai sebagai bagian penanda asal clipboard
    /// dan alasan penjaga aktivitas.
    pub profile: String,
}

impl AdapterOpts {
    pub fn new(profile: impl Into<String>) -> Self {
        Self {
            profile: profile.into(),
        }
    }
}

#[cfg(windows)]
struct LazySink {
    inner: Option<inject::Sink>,
    monitors: Vec<tetituts::proto::MonitorInfo>,
}

#[cfg(windows)]
impl LazySink {
    fn ensure(&mut self) -> io::Result<&mut inject::Sink> {
        if self.inner.is_none() {
            let mut s = inject::Sink::arm()?;
            if !self.monitors.is_empty() {
                tetituts::ports::InputSink::set_monitors(&mut s, &self.monitors);
            }
            self.inner = Some(s);
        }
        Ok(self.inner.as_mut().expect("sink baru dipasang"))
    }
}

#[cfg(windows)]
impl tetituts::ports::InputSink for LazySink {
    fn caps(&self) -> tetituts::ports::SinkCaps {
        tetituts::ports::SinkCaps {
            pointer_absolute: true,
            keyboard: true,
            buttons: true,
            scroll: true,
        }
    }

    fn set_monitors(&mut self, monitors: &[tetituts::proto::MonitorInfo]) {
        self.monitors = monitors.to_vec();
        if self.inner.is_none() {
            if let Ok(mut s) = inject::Sink::arm() {
                s.set_monitors(&self.monitors);
                self.inner = Some(s);
            }
            return;
        }
        if let Some(s) = &mut self.inner {
            s.set_monitors(monitors);
        }
    }

    fn dispatch(&mut self, input: tetituts::lease::Input) -> io::Result<()> {
        self.ensure()?.dispatch(input)
    }

    fn unsupported_count(&self) -> u64 {
        self.inner
            .as_ref()
            .map_or(0, tetituts::ports::InputSink::unsupported_count)
    }

    fn cleanup_pending(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(tetituts::ports::InputSink::cleanup_pending)
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        self.inner
            .as_ref()
            .and_then(tetituts::ports::InputSink::pointer)
    }

    fn finish_cleanup(&mut self) -> io::Result<()> {
        if let Some(s) = &mut self.inner {
            s.finish_cleanup()
        } else {
            Ok(())
        }
    }
}

/// Merakit adaptor Windows. Komponen yang konstruktornya `Err` diganti komponen nol; sendiri tidak pernah `Err`.
#[cfg(windows)]
pub fn adapters(opts: &AdapterOpts) -> io::Result<Adapters> {
    // `SetSystemCursor` berlaku global dan bertahan setelah proses mati: pulihkan sisa proses
    // sebelumnya sekarang (bukan baru saat `Source::start`), dan saat panik bila tersembunyi.
    cursor::restore_system_cursors();
    static PANIC_HOOK: std::sync::Once = std::sync::Once::new();
    PANIC_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if cursor::is_hidden() {
                cursor::restore_system_cursors();
            }
            prev(info);
        }));
    });
    let sink: Box<dyn tetituts::ports::InputSink> = match inject::Sink::arm() {
        Ok(s) => Box::new(s),
        // Mulai saat layar terkunci / UAC: coba kembali secara malas ketika desktop input siap.
        Err(_) => Box::new(LazySink {
            inner: None,
            monitors: Vec::new(),
        }),
    };
    Ok(Adapters {
        sink,
        source: match capture::Source::new() {
            Ok(s) => Box::new(s),
            Err(_) => Box::new(zero::NullSource),
        },
        monitors: match monitors::Provider::new() {
            Ok(p) => Box::new(p),
            Err(_) => Box::new(zero::NullMonitors),
        },
        clipboard: match clipboard::System::new(opts) {
            Ok(c) => Box::new(c),
            Err(_) => Box::new(zero::NullClipboard),
        },
        session: match session::Watch::new() {
            Ok(w) => Box::new(w),
            Err(_) => Box::new(zero::NullSession),
        },
        permissions: match permissions::Os::new() {
            Ok(o) => Box::new(o),
            Err(_) => Box::new(zero::NullPermissions),
        },
        power: match power::Guard::new(opts) {
            Ok(g) => Box::new(g),
            Err(_) => Box::new(zero::NullPower),
        },
        ble: None,
    })
}

/// Bukan-Windows (host pengembangan): semua komponen nol.
#[cfg(not(windows))]
pub fn adapters(_opts: &AdapterOpts) -> io::Result<Adapters> {
    Ok(zero::all())
}

/// Komponen nol: kemampuan kosong, tanpa efek. Dipakai `adapters()` sebagai cadangan dan dites.
mod zero {
    use std::io;
    use std::path::PathBuf;
    use std::sync::mpsc::{Sender, SyncSender};
    use tetituts::lease::Input;
    use tetituts::ports::*;
    use tetituts::proto::MonitorInfo;

    fn unsupported(what: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{what}: unavailable (null component)"),
        )
    }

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

    /// Semua komponen nol (host bukan-Windows dan tes).
    #[cfg_attr(windows, allow(dead_code))]
    pub fn all() -> Adapters {
        Adapters {
            sink: Box::new(NullSink::default()),
            source: Box::new(NullSource),
            monitors: Box::new(NullMonitors),
            clipboard: Box::new(NullClipboard),
            session: Box::new(NullSession),
            permissions: Box::new(NullPermissions),
            power: Box::new(NullPower),
            ble: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetituts::lease::{Control, Input};
    use tetituts::ports::*;

    #[test]
    fn opts_new_and_default() {
        assert_eq!(AdapterOpts::default().profile, "");
        assert_eq!(AdapterOpts::new("uji").profile, "uji");
    }

    #[test]
    fn zero_components_report_empty_capabilities() {
        let mut a = zero::all();
        assert_eq!(a.sink.caps(), SinkCaps::default());
        assert!(a.sink.dispatch(Input::Down(Control::Key(4))).is_ok());
        assert!(a.sink.dispatch(Input::Scroll { dx: 1, dy: 1 }).is_ok());
        assert_eq!(a.sink.unsupported_count(), 2);
        assert!(!a.sink.cleanup_pending());
        assert!(a.sink.finish_cleanup().is_ok());
        assert_eq!(a.source.caps(), SourceCaps::default());
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        assert_eq!(
            a.source.start(tx).err().unwrap().kind(),
            std::io::ErrorKind::Unsupported
        );
        assert!(a.monitors.monitors().unwrap().is_empty());
        assert_eq!(a.clipboard.caps(), ClipCaps::default());
        assert_eq!(a.clipboard.change_token(), 0);
        assert!(a.clipboard.peek().is_err());
        assert_eq!(
            a.permissions.status(),
            PermStatus::uniform(PermState::NotApplicable)
        );
        assert!(a.permissions.request(PermKind::PostEvents).is_err());
        drop(a.power.hold_active("uji"));
        assert!(a.ble.is_none());
    }

    #[test]
    fn adapters_never_fails_and_has_no_ble() {
        let a = adapters(&AdapterOpts::default()).unwrap();
        assert!(a.ble.is_none());
        // di host bukan-Windows: semua komponen nol
        #[cfg(not(windows))]
        {
            assert_eq!(a.sink.caps(), SinkCaps::default());
            assert_eq!(a.source.caps(), SourceCaps::default());
        }
    }
}
