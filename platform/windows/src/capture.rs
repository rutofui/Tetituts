//! Capture hook tingkat rendah (WH_KEYBOARD_LL/WH_MOUSE_LL) sebagai `InputSource`.
//! KERANGKA WS-01: semua metode trait K-3 diimplementasikan; yang belum bisa → `Unsupported`.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `capture::Source::new() -> io::Result<Source>` (impl `InputSource`; `start` → `Box<capture::Control>`).
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use crate::chord_state::ChordState;
use std::io;
use std::sync::mpsc::SyncSender;
use std::sync::Mutex;
use std::time::Duration;
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, SourceCaps,
};

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what}: belum diimplementasikan (kerangka WS-01)"),
    )
}

/// Kerangka: `caps()` = `{false, false}` dan `start` → `Unsupported` (U-3(o)) sampai WS-70 mengisi hook.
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
        Err(unsupported("capture"))
    }
}

/// Satu `Control` per `start`: chord awal `Chord::default()` dan watchdog `None`.
pub struct Control {
    state: Mutex<ChordState>,
}

impl Control {
    pub fn new() -> Control {
        Control {
            state: Mutex::new(ChordState::default()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ChordState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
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
            CaptureMode::Suppress => Err(unsupported("capture")),
        }
    }

    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        Ok(()) // backend bukan barriers (K-3): tanpa efek
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        if activation.is_some() {
            return Ok(()); // tanpa aktivasi di backend ini: pelepasan lama diabaikan
        }
        self.set_mode(CaptureMode::Observe)?;
        match at {
            Some((x, y)) => self.warp(x, y),
            None => Ok(()),
        }
    }

    fn warp(&self, _x: i32, _y: i32) -> io::Result<()> {
        Err(unsupported("capture"))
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

    #[test]
    fn source_is_empty_skeleton() {
        let mut s = Source::new().unwrap();
        assert_eq!(s.caps(), SourceCaps::default());
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        assert_eq!(
            s.start(tx).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn control_skeleton_modes() {
        let c = Control::new();
        assert!(c.set_mode(CaptureMode::Observe).is_ok());
        assert_eq!(
            c.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(!c.any_held().unwrap());
    }

    #[test]
    fn barriers_and_release_follow_k3_for_non_barrier_backend() {
        let c = Control::new();
        assert!(c.set_barriers(1, &[]).is_ok());
        assert!(c.release(Some(7), Some((1, 2))).is_ok());
        assert!(c.release(None, None).is_ok());
        // warp masih kerangka (WS-70): release(None, Some) meneruskan galatnya.
        assert_eq!(
            c.release(None, Some((1, 2))).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn chord_and_watchdog_validation_and_reset() {
        let c = Control::new();
        let good = Chord {
            key: "KeyQ".into(),
            ..Chord::default()
        };
        c.set_chord(&good).unwrap();
        let bad = Chord {
            key: "Nope".into(),
            ..Chord::default()
        };
        assert_eq!(
            c.set_chord(&bad).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(c.state().chord(), &good);
        c.set_watchdog(Some(Duration::from_secs(3))).unwrap();
        assert_eq!(
            c.set_watchdog(Some(Duration::ZERO)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(c.state().watchdog(), Some(Duration::from_secs(3)));
        let fresh = Control::new();
        assert_eq!(fresh.state().chord(), &Chord::default());
        assert_eq!(fresh.state().watchdog(), None);
    }
}
