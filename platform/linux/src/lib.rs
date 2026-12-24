//! Adaptor platform Linux (X11 dan Wayland) untuk port K-3 inti (WS-01 sub-tugas 1, 3, 4, 5, 7, 8).
//!
//! Tata letak: akar `src/` HANYA `lib.rs`, `session.rs`, `power.rs`. Adaptor X11 di `src/x11/`,
//! adaptor Wayland di `src/wayland/` (fitur Cargo `wayland`, bawaan mati). Modul murni
//! (`x11::keymap`, `x11::scroll`, `x11::repeat`, `detect_backend`, logika chord) dikompilasi dan
//! dites di host mana pun; adaptor ber-API X11 digerbangi `cfg(target_os = "linux")`.
//!
//! Pemilih backend ada di [`detect_backend`]; [`adapters`]
//! merakit [`Adapters`] sesuai backend. Sesi Wayland TANPA fitur `wayland` memakai komponen nol:
//! TIDAK jatuh ke X11 lewat XWayland (penolakan `desktop/src/x11_input.rs:31-64` dipertahankan).
//!
//! KONSTRUKTOR BEKU: `pub fn adapters(opts: &AdapterOpts) -> io::Result<Adapters>`,
//! `pub fn detect_backend(var: impl Fn(&str) -> Option<String>) -> Backend`,
//! `AdapterOpts::new(profile: impl Into<String>) -> AdapterOpts`. Aditif WS-71: bidang
//! `AdapterOpts.wayland` + `AdapterOpts::with_wayland(bool)`.
//! Pengisi: WS-71 (X11, session, power), WS-72 (Wayland). Mengubah tanda tangan ini butuh
//! tiket/prosedur perubahan kontrak.

use std::io;
use tetituts::ports::Adapters;

pub mod power;
pub mod session;
pub mod x11;

// Native file drags use the toolkit's current display on both X11 and Wayland.
#[cfg(target_os = "linux")]
pub use x11::drag;

#[cfg(feature = "wayland")]
pub mod wayland;

// Display IDs persist in layout profiles and travel with monitor updates.
// Keep normal connector names verbatim. A long prefix alone can hide a
// second screen, and numbering by announcement order changes on reconnect.
mod monitor_ids {
    use std::collections::HashSet;
    use tetituts::proto::{MonitorInfo, MAX_MONITOR_ID_BYTES};

    fn with_suffix(name: &str, suffix: &str) -> String {
        let mut end = name.len().min(MAX_MONITOR_ID_BYTES - suffix.len());
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}{suffix}", &name[..end])
    }

    pub(super) fn bounded(name: &str) -> String {
        if name.len() <= MAX_MONITOR_ID_BYTES {
            return name.to_owned();
        }
        // As in the Windows adapter, use FNV-1a over the full identifier.
        // This suffix is for disambiguation only.
        let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        with_suffix(name, &format!("~{hash:016x}"))
    }

    pub(super) fn distinguish(monitors: &mut [MonitorInfo]) {
        monitors.sort_by(|a, b| {
            a.id.cmp(&b.id).then_with(|| {
                (a.x, a.y, a.w, a.h, a.scale_milli).cmp(&(b.x, b.y, b.w, b.h, b.scale_milli))
            })
        });
        // Reserve actual names before numbering duplicates. A real
        // connector named screen#2 must keep its own saved position.
        let mut reserved: HashSet<_> = monitors.iter().map(|m| m.id.clone()).collect();
        for same in monitors.chunk_by_mut(|a, b| a.id == b.id) {
            let (first, others) = same.split_first_mut().unwrap();
            let mut n = 1;
            for monitor in others {
                loop {
                    n += 1;
                    let id = with_suffix(&first.id, &format!("#{n}"));
                    if reserved.insert(id.clone()) {
                        monitor.id = id;
                        break;
                    }
                }
            }
        }
    }
}

/// URI decoding must preserve arbitrary Unix filenames. A non-Unix host
/// compiling the platform-independent parsers can only represent UTF-8 here.
fn unix_path(bytes: Vec<u8>) -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(std::ffi::OsString::from_vec(bytes).into())
    }
    #[cfg(not(unix))]
    String::from_utf8(bytes).ok().map(Into::into)
}

/// Opsi adaptor (sama di macos, windows, linux). Bukan kait uji.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AdapterOpts {
    /// Nama profil (`--profile`); kosong = bawaan. Dipakai sebagai bagian penanda asal clipboard
    /// dan alasan penjaga aktivitas.
    pub profile: String,
    /// `settings.integrations.wayland` (tiket WS-40 → WS-71): backend Wayland hanya dirakit bila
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

    /// Menyalakan/mematikan backend Wayland melalui portal desktop (lihat [`AdapterOpts::wayland`]).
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
        // Wayland tanpa fitur atau tanpa `integrations.wayland`: komponen nol, JANGAN jatuh ke XWayland.
        Backend::Wayland => fallback(),
        #[cfg(target_os = "linux")]
        Backend::X11 => x11::adapters(opts)?,
        #[cfg(not(target_os = "linux"))]
        Backend::X11 => fallback(),
        Backend::None => fallback(),
    };
    // Session checks retry on Linux. Missing power inhibition is non-fatal.
    if let Ok(session) = session::Watch::new() {
        set.session = Box::new(session);
    } else {
        #[cfg(target_os = "linux")]
        {
            set.session = Box::new(session::RetryingWatch);
        }
    }
    if let Ok(power) = power::Guard::new(opts) {
        set.power = Box::new(power);
    }
    Ok(set)
}

fn fallback() -> Adapters {
    Adapters::unavailable("no supported backend")
}

#[cfg(test)]
mod fallback_tests {
    use super::*;
    use std::sync::mpsc::{channel, sync_channel};
    use tetituts::lease::{Control, Input};
    use tetituts::ports::*;

    #[test]
    fn null_sink_counts_and_never_errs() {
        let mut s = fallback().sink;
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
        let mut s = fallback().source;
        assert_eq!(s.caps(), SourceCaps::default());
        let (tx, _rx) = sync_channel(1);
        let err = s.start(tx).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn null_monitors_clipboard_permissions_power() {
        assert!(fallback().monitors.monitors().unwrap().is_empty());
        let (tx, _rx) = channel();
        fallback().monitors.watch(tx);
        let mut c = fallback().clipboard;
        assert_eq!(c.caps(), ClipCaps::default());
        assert_eq!(c.change_token(), 0);
        assert_eq!(c.peek().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(c.read().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(matches!(c.write_text("x", 0), Err(ClipWriteError::Io(_))));
        assert!(matches!(c.write_files(&[], 0), Err(ClipWriteError::Io(_))));
        assert!(c.clear_if_token(0).is_err());
        let p = fallback().permissions;
        assert_eq!(p.status(), PermStatus::uniform(PermState::NotApplicable));
        assert_eq!(
            p.request(PermKind::PostEvents).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        let _held = fallback().power.hold_active("tes");
        let (tx, _rx) = channel();
        fallback().session.watch(tx);
    }

    #[test]
    fn zero_adapters_have_no_ble() {
        assert!(fallback().ble.is_none());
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

    /// Tanpa fitur `wayland`, atau dengan fitur tetapi `integrations.wayland` mati (bawaan):
    /// komponen nol, bukan X11.
    #[test]
    fn wayland_without_feature_or_flag_is_zero_not_x11() {
        let set = adapters_for(Backend::Wayland, &AdapterOpts::default()).unwrap();
        assert_eq!(set.source.caps(), tetituts::ports::SourceCaps::default());
        assert_eq!(set.sink.caps(), tetituts::ports::SinkCaps::default());
    }
}
