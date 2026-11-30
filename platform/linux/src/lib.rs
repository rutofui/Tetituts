//! Adaptor platform Linux (X11 dan Wayland) untuk port K-3 inti (WS-01 sub-tugas 1, 3, 4, 5, 7, 8).
//!
//! Tata letak (K-8): akar `src/` HANYA `lib.rs`, `session.rs`, `power.rs`. Adaptor X11 di `src/x11/`,
//! adaptor Wayland di `src/wayland/` (fitur Cargo `wayland`, bawaan mati). Modul murni
//! (`x11::keymap`, `x11::scroll`, `x11::repeat`, `detect_backend`, logika chord) dikompilasi dan
//! dites di host mana pun; adaptor ber-API X11 digerbangi `cfg(target_os = "linux")`.
//!
//! Pemilih backend (pola `prototypes/linux/probe.sh:4-16`) ada di [`detect_backend`]; [`adapters`]
//! merakit [`Adapters`] sesuai backend. Sesi Wayland TANPA fitur `wayland` memakai komponen nol:
//! TIDAK jatuh ke X11 lewat XWayland (penolakan `desktop/src/x11_input.rs:31-64` dipertahankan).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `pub fn adapters(opts: &AdapterOpts) -> io::Result<Adapters>`,
//! `pub fn detect_backend(var: impl Fn(&str) -> Option<String>) -> Backend`,
//! `AdapterOpts::new(profile: impl Into<String>) -> AdapterOpts`. Aditif WS-71 (K-26): bidang
//! `AdapterOpts.wayland` + `AdapterOpts::with_wayland(bool)`.
//! Pengisi: WS-71 (X11, session, power), WS-72 (Wayland). Mengubah tanda tangan ini butuh
//! tiket/prosedur perubahan kontrak.

use std::io;
use tetituts::ports::Adapters;

pub mod power;
pub mod session;
pub mod x11;

#[cfg(feature = "wayland")]
pub mod wayland;

/// Opsi adaptor (sama di macos, windows, linux). Bukan kait uji.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AdapterOpts {
    /// Nama profil (`--profile`); kosong = bawaan. Dipakai sebagai bagian penanda asal clipboard
    /// dan alasan penjaga aktivitas.
    pub profile: String,
    /// `settings.experimental.wayland` (K-26, tiket WS-40 → WS-71): backend Wayland hanya dirakit bila
    /// fitur Cargo `wayland` aktif DAN bidang ini `true`; selain itu sesi Wayland mendapat komponen
    /// nol (tidak jatuh ke XWayland). Bawaan `false`. Aditif (struktur `#[non_exhaustive]`).
    pub wayland: bool,
}

impl AdapterOpts {
    pub fn new(profile: impl Into<String>) -> Self {
        Self {
            profile: profile.into(),
            wayland: false,
        }
    }

    /// Menyalakan/mematikan backend Wayland eksperimental (lihat [`AdapterOpts::wayland`]).
    pub fn with_wayland(mut self, on: bool) -> Self {
        self.wayland = on;
        self
    }
}

/// Jenis sesi grafis yang terdeteksi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    X11,
    Wayland,
    None,
}

/// Mendeteksi jenis sesi dari variabel lingkungan (murni; pola `probe.sh`).
/// `XDG_SESSION_TYPE` = `x11`|`wayland` dipakai; kosong -> `WAYLAND_DISPLAY` ada -> Wayland,
/// `DISPLAY` ada -> X11, selain itu `None`. Nilai lain (mis. `tty`) -> `None`.
pub fn detect_backend(var: impl Fn(&str) -> Option<String>) -> Backend {
    let present = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    match var("XDG_SESSION_TYPE").as_deref() {
        Some("x11") => Backend::X11,
        Some("wayland") => Backend::Wayland,
        None | Some("") => {
            if present("WAYLAND_DISPLAY") {
                Backend::Wayland
            } else if present("DISPLAY") {
                Backend::X11
            } else {
                Backend::None
            }
        }
        Some(_) => Backend::None,
    }
}

/// Backend dari lingkungan proses sekarang.
pub fn detect_backend_from_env() -> Backend {
    detect_backend(|name| std::env::var(name).ok())
}

/// Merakit adaptor untuk sesi sekarang. Komponen yang gagal dibuat diganti komponen nol; hasil
/// selalu `Ok` selama tidak ada galat fatal (kerangka: tidak pernah `Err`).
pub fn adapters(opts: &AdapterOpts) -> io::Result<Adapters> {
    adapters_for(detect_backend_from_env(), opts)
}

fn adapters_for(backend: Backend, opts: &AdapterOpts) -> io::Result<Adapters> {
    let mut set = match backend {
        #[cfg(feature = "wayland")]
        Backend::Wayland if opts.wayland => wayland::adapters(opts)?,
        // Wayland tanpa fitur atau tanpa `experimental.wayland`: komponen nol, JANGAN jatuh ke XWayland.
        Backend::Wayland => zero::adapters(),
        #[cfg(target_os = "linux")]
        Backend::X11 => x11::adapters(opts)?,
        #[cfg(not(target_os = "linux"))]
        Backend::X11 => zero::adapters(),
        Backend::None => zero::adapters(),
    };
    // Session dan power selalu dari akar (logind/D-Bus), fallback nol.
    set.session = match session::Watch::new() {
        Ok(w) => Box::new(w),
        Err(_) => Box::new(zero::NullSession),
    };
    set.power = match power::Guard::new(opts) {
        Ok(g) => Box::new(g),
        Err(_) => Box::new(zero::NullPower),
    };
    Ok(set)
}

/// Komponen nol: dipakai saat backend tidak ada/tidak didukung atau konstruktor nyata gagal.
pub(crate) mod zero {
    use std::io;
    use std::path::PathBuf;
    use std::sync::mpsc::{Sender, SyncSender};
    use tetituts::lease::Input;
    use tetituts::ports::*;
    use tetituts::proto::MonitorInfo;

    fn unsupported(what: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{what}: tidak ada backend yang didukung"),
        )
    }

    #[derive(Default)]
    pub struct NullSink {
        count: u64,
    }
    impl InputSink for NullSink {
        fn caps(&self) -> SinkCaps {
            SinkCaps::default()
        }
        fn set_monitors(&mut self, _monitors: &[MonitorInfo]) {}
        fn dispatch(&mut self, _input: Input) -> io::Result<()> {
            self.count += 1;
            Ok(())
        }
        fn unsupported_count(&self) -> u64 {
            self.count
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

    /// Semua komponen nol (`ble: None`).
    pub fn adapters() -> Adapters {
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

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::mpsc::{channel, sync_channel};
        use tetituts::lease::Control;

        #[test]
        fn null_sink_counts_and_never_errs() {
            let mut s = NullSink::default();
            assert_eq!(s.caps(), SinkCaps::default());
            s.set_monitors(&[]);
            s.dispatch(Input::Down(Control::Key(4))).unwrap();
            s.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
            assert_eq!(s.unsupported_count(), 2);
            assert!(!s.cleanup_pending());
            s.finish_cleanup().unwrap();
        }

        #[test]
        fn null_source_is_unsupported() {
            let mut s = NullSource;
            assert_eq!(s.caps(), SourceCaps::default());
            let (tx, _rx) = sync_channel(1);
            let err = s.start(tx).err().unwrap();
            assert_eq!(err.kind(), io::ErrorKind::Unsupported);
        }

        #[test]
        fn null_monitors_clipboard_permissions_power() {
            assert!(NullMonitors.monitors().unwrap().is_empty());
            let (tx, _rx) = channel();
            NullMonitors.watch(tx);
            let mut c = NullClipboard;
            assert_eq!(c.caps(), ClipCaps::default());
            assert_eq!(c.change_token(), 0);
            assert_eq!(c.peek().unwrap_err().kind(), io::ErrorKind::Unsupported);
            assert_eq!(c.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
            assert!(matches!(c.write_text("x", 0), Err(ClipWriteError::Io(_))));
            assert!(matches!(c.write_files(&[], 0), Err(ClipWriteError::Io(_))));
            assert!(c.clear_if_token(0).is_err());
            let p = NullPermissions;
            assert_eq!(p.status(), PermStatus::uniform(PermState::NotApplicable));
            assert_eq!(
                p.request(PermKind::PostEvents).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
            let _held = NullPower.hold_active("tes");
            let (tx, _rx) = channel();
            NullSession.watch(tx);
        }

        #[test]
        fn zero_adapters_have_no_ble() {
            assert!(adapters().ble.is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn session_type_wins() {
        assert_eq!(
            detect_backend(env(&[("XDG_SESSION_TYPE", "x11")])),
            Backend::X11
        );
        assert_eq!(
            detect_backend(env(&[("XDG_SESSION_TYPE", "wayland")])),
            Backend::Wayland
        );
        // XDG_SESSION_TYPE=x11 menang atas WAYLAND_DISPLAY (pola probe.sh).
        assert_eq!(
            detect_backend(env(&[
                ("XDG_SESSION_TYPE", "x11"),
                ("WAYLAND_DISPLAY", "w0")
            ])),
            Backend::X11
        );
        assert_eq!(
            detect_backend(env(&[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")])),
            Backend::Wayland
        );
    }

    #[test]
    fn empty_session_type_falls_back_to_displays() {
        assert_eq!(
            detect_backend(env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")])),
            Backend::Wayland
        );
        assert_eq!(detect_backend(env(&[("DISPLAY", ":0")])), Backend::X11);
        assert_eq!(
            detect_backend(env(&[("XDG_SESSION_TYPE", ""), ("DISPLAY", ":1")])),
            Backend::X11
        );
        assert_eq!(
            detect_backend(env(&[("XDG_SESSION_TYPE", ""), ("WAYLAND_DISPLAY", "w")])),
            Backend::Wayland
        );
    }

    #[test]
    fn nothing_or_unknown_is_none() {
        assert_eq!(detect_backend(env(&[])), Backend::None);
        assert_eq!(
            detect_backend(env(&[
                ("XDG_SESSION_TYPE", ""),
                ("DISPLAY", ""),
                ("WAYLAND_DISPLAY", "")
            ])),
            Backend::None
        );
        // Nilai lain (tty/mir) tidak ditebak dari DISPLAY.
        assert_eq!(
            detect_backend(env(&[("XDG_SESSION_TYPE", "tty"), ("DISPLAY", ":0")])),
            Backend::None
        );
    }

    #[test]
    fn adapter_opts_new() {
        assert_eq!(AdapterOpts::default().profile, "");
        assert_eq!(AdapterOpts::new("dev").profile, "dev");
        assert!(!AdapterOpts::new("dev").wayland);
        assert!(AdapterOpts::new("dev").with_wayland(true).wayland);
    }

    #[test]
    fn none_backend_gives_zero_components() {
        let set = adapters_for(Backend::None, &AdapterOpts::default()).unwrap();
        assert_eq!(set.sink.caps(), tetituts::ports::SinkCaps::default());
        assert_eq!(set.clipboard.caps(), tetituts::ports::ClipCaps::default());
        assert!(set.ble.is_none());
    }

    /// Tanpa fitur `wayland`, atau dengan fitur tetapi `experimental.wayland` mati (bawaan):
    /// komponen nol, bukan X11.
    #[test]
    fn wayland_without_feature_or_flag_is_zero_not_x11() {
        let set = adapters_for(Backend::Wayland, &AdapterOpts::default()).unwrap();
        assert_eq!(set.source.caps(), tetituts::ports::SourceCaps::default());
        assert_eq!(set.sink.caps(), tetituts::ports::SinkCaps::default());
    }
}
