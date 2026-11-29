//! Capture X11 (XInput2 raw events, XFixes barriers, grab). Kerangka WS-01: logika chord/watchdog
//! (`ControlState`) lengkap dan dites; `start` -> `Unsupported` sampai WS-71.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `x11::capture::Source::new() -> io::Result<Source>`  (impl `InputSource`;
//! `start` -> `Box<capture::Control>`; `Control` impl `CaptureControl` lengkap termasuk
//! `set_chord`/`set_watchdog`).
//! Pengisi: WS-71. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//! Berkas ini belum memakai API X11 sehingga tidak digerbangi `cfg`; pemakaian x11rb yang ditambahkan
//! WS-71 wajib di balik `#[cfg(target_os = "linux")]`.

use std::io;
use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, SourceCaps,
};

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("x11::capture: {what} belum diimplementasikan (kerangka WS-01)"),
    )
}

/// Status chord dan watchdog (murni; dapat dites di host). Pencocokan chord memakai
/// `Chord::matches(held, usage)` inti, tanpa tabel nama tuts sendiri.
#[derive(Debug)]
pub(crate) struct ControlState {
    chord: Chord,
    watchdog: Option<Duration>,
}

impl ControlState {
    /// Keadaan awal tiap `start`: chord bawaan, watchdog `None`.
    pub(crate) fn new() -> Self {
        Self {
            chord: Chord::default(),
            watchdog: None,
        }
    }

    /// Chord tak sah -> `InvalidInput` dan chord lama TETAP.
    pub(crate) fn set_chord(&mut self, chord: &Chord) -> io::Result<()> {
        if !chord.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "capture: chord tidak sah (tuts tak dikenal atau tanpa modifier)",
            ));
        }
        self.chord = chord.clone();
        Ok(())
    }

    /// `Some(0)` -> `InvalidInput`; `None` mematikan watchdog.
    pub(crate) fn set_watchdog(&mut self, max: Option<Duration>) -> io::Result<()> {
        if max == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "capture: watchdog nol tidak sah",
            ));
        }
        self.watchdog = max;
        Ok(())
    }

    pub(crate) fn chord(&self) -> &Chord {
        &self.chord
    }

    pub(crate) fn watchdog(&self) -> Option<Duration> {
        self.watchdog
    }
}

/// Sumber capture kerangka: `start` -> `Unsupported` sampai diisi.
pub struct Source {
    _private: (),
}

impl Source {
    pub fn new() -> io::Result<Source> {
        Ok(Source { _private: () })
    }
}

impl InputSource for Source {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            pointer_observe: false,
            barriers: false,
        }
    }

    fn start(&mut self, _events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        Err(unsupported("start"))
    }
}

/// Kendali capture. Dibuat BARU per `start` (chord bawaan, watchdog `None`).
pub struct Control {
    state: Mutex<ControlState>,
}

impl Control {
    pub fn new() -> Control {
        Control {
            state: Mutex::new(ControlState::new()),
        }
    }

    fn state(&self) -> MutexGuard<'_, ControlState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Chord yang berlaku sekarang.
    pub fn chord(&self) -> Chord {
        self.state().chord().clone()
    }

    /// Watchdog yang berlaku sekarang.
    pub fn watchdog(&self) -> Option<Duration> {
        self.state().watchdog()
    }
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureControl for Control {
    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        match mode {
            CaptureMode::Observe => Ok(()),
            CaptureMode::Suppress => Err(unsupported("set_mode(Suppress)")),
        }
    }

    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        // Kerangka: caps().barriers == false -> tanpa efek (seperti macOS). Backend pointer_observe: tak ada barriers.
        Ok(())
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        if activation.is_some() {
            return Ok(()); // tanpa aktivasi di kerangka ini: pelepasan lama diabaikan
        }
        self.set_mode(CaptureMode::Observe)?;
        match at {
            Some((x, y)) => self.warp(x, y),
            None => Ok(()),
        }
    }

    fn warp(&self, _x: i32, _y: i32) -> io::Result<()> {
        Err(unsupported("warp"))
    }

    fn any_held(&self) -> io::Result<bool> {
        Ok(false)
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        self.state().set_chord(chord)
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        self.state().set_watchdog(max)
    }

    fn stop(self: Box<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(key: &str) -> Chord {
        Chord {
            key: key.into(),
            ..Chord::default()
        }
    }

    #[test]
    fn invalid_chord_rejected_and_old_kept() {
        let c = Control::new();
        c.set_chord(&chord("KeyQ")).unwrap();
        let bad_key = chord("Nope");
        assert_eq!(
            c.set_chord(&bad_key).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let no_mods = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: "KeyQ".into(),
        };
        assert_eq!(
            c.set_chord(&no_mods).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(c.chord(), chord("KeyQ"));
    }

    #[test]
    fn zero_watchdog_rejected_and_old_kept() {
        let c = Control::new();
        c.set_watchdog(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(
            c.set_watchdog(Some(Duration::ZERO)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(c.watchdog(), Some(Duration::from_secs(5)));
        c.set_watchdog(None).unwrap();
        assert_eq!(c.watchdog(), None);
    }

    #[test]
    fn fresh_control_resets_to_defaults() {
        let c = Control::new();
        c.set_chord(&chord("F5")).unwrap();
        c.set_watchdog(Some(Duration::from_secs(1))).unwrap();
        let fresh = Control::new();
        assert_eq!(fresh.chord(), Chord::default());
        assert_eq!(fresh.watchdog(), None);
    }

    #[test]
    fn chord_matches_via_core() {
        let c = Control::new();
        let chord = c.chord();
        assert!(chord.matches(chord.mods(), 0x29));
    }

    #[test]
    fn skeleton_modes_and_ops() {
        let c = Control::new();
        c.set_mode(CaptureMode::Observe).unwrap();
        assert_eq!(
            c.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        c.set_barriers(1, &[]).unwrap();
        c.release(Some(1), Some((5, 5))).unwrap();
        c.release(None, None).unwrap();
        assert_eq!(
            c.release(None, Some((1, 2))).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(c.warp(0, 0).is_err());
        assert!(!c.any_held().unwrap());
        Box::new(c).stop();
    }

    #[test]
    fn source_skeleton_caps_and_start() {
        let mut s = Source::new().unwrap();
        assert_eq!(s.caps(), SourceCaps::default());
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        assert_eq!(
            s.start(tx).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
