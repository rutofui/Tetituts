//! Keadaan chord darurat dan watchdog capture (D-17, D-20), murni tanpa API Win32 agar dites di host.
//! Dipakai `capture::Control` (adaptor `cfg(windows)`); duplikat per paket diterima (inti beku).
//! Pencocokan WAJIB lewat `tetituts::ports::Chord::matches` (tanpa tabel nama tuts sendiri).

use std::io;
use std::time::{Duration, Instant};
use tetituts::ports::{Chord, ChordMods};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChordState {
    chord: Chord,
    watchdog: Option<Duration>,
}

impl Default for ChordState {
    /// Keadaan awal tiap `start`: `Chord::default()` dan watchdog mati.
    fn default() -> Self {
        Self {
            chord: Chord::default(),
            watchdog: None,
        }
    }
}

impl ChordState {
    /// Chord tak sah → `InvalidInput` dan chord lama TETAP.
    pub(crate) fn set_chord(&mut self, chord: &Chord) -> io::Result<()> {
        if !chord.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "capture: chord tidak sah (tuts tidak dikenal atau tanpa modifier)",
            ));
        }
        self.chord = chord.clone();
        Ok(())
    }

    /// `Some(Duration::ZERO)` → `InvalidInput` dan nilai lama TETAP.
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

    /// `Down` tuts non-modifier dengan modifier tertahan `held` cocok dengan chord?
    pub(crate) fn matches(&self, held: ChordMods, usage: u16) -> bool {
        self.chord.matches(held, usage)
    }

    /// Periode `Suppress` yang mulai pada `since` melampaui watchdog pada `now`?
    pub(crate) fn watchdog_expired(&self, since: Instant, now: Instant) -> bool {
        self.watchdog
            .is_some_and(|max| now.saturating_duration_since(since) >= max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad_chords() -> [Chord; 2] {
        [
            Chord {
                key: "Nope".into(),
                ..Chord::default()
            },
            Chord {
                ctrl: false,
                alt: false,
                shift: false,
                meta: false,
                key: "Escape".into(),
            },
        ]
    }

    #[test]
    fn starts_with_default_chord_and_no_watchdog() {
        let s = ChordState::default();
        assert_eq!(s.chord(), &Chord::default());
        assert_eq!(s.watchdog(), None);
    }

    #[test]
    fn invalid_chord_is_rejected_and_old_one_stays() {
        let mut s = ChordState::default();
        let good = Chord {
            ctrl: true,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyQ".into(),
        };
        s.set_chord(&good).unwrap();
        for bad in bad_chords() {
            let err = s.set_chord(&bad).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(s.chord(), &good);
        }
    }

    #[test]
    fn zero_watchdog_is_rejected_and_old_one_stays() {
        let mut s = ChordState::default();
        s.set_watchdog(Some(Duration::from_secs(5))).unwrap();
        let err = s.set_watchdog(Some(Duration::ZERO)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(s.watchdog(), Some(Duration::from_secs(5)));
        s.set_watchdog(None).unwrap();
        assert_eq!(s.watchdog(), None);
    }

    #[test]
    fn restart_returns_to_defaults() {
        let mut s = ChordState::default();
        s.set_chord(&Chord {
            key: "KeyQ".into(),
            ..Chord::default()
        })
        .unwrap();
        s.set_watchdog(Some(Duration::from_secs(1))).unwrap();
        // `start` membuat Control (dan ChordState) baru
        assert_eq!(ChordState::default(), ChordState::default());
        assert_ne!(s, ChordState::default());
        s = ChordState::default();
        assert_eq!(s.chord(), &Chord::default());
        assert_eq!(s.watchdog(), None);
    }

    #[test]
    fn matching_goes_through_chord_matches() {
        let mut s = ChordState::default();
        let exact = ChordMods {
            ctrl: true,
            alt: true,
            shift: true,
            meta: false,
        };
        assert!(s.matches(exact, 0x29));
        assert!(!s.matches(
            ChordMods {
                meta: true,
                ..exact
            },
            0x29
        ));
        assert!(!s.matches(
            ChordMods {
                shift: false,
                ..exact
            },
            0x29
        ));
        assert!(!s.matches(exact, 0x2a));
        s.set_chord(&Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key: "KeyL".into(),
        })
        .unwrap();
        let win = ChordMods {
            meta: true,
            ..ChordMods::default()
        };
        assert!(s.matches(win, 0x0f));
        assert!(!s.matches(exact, 0x29));
    }

    #[test]
    fn watchdog_expires_only_when_set() {
        let t0 = Instant::now();
        let mut s = ChordState::default();
        assert!(!s.watchdog_expired(t0, t0 + Duration::from_secs(3600)));
        s.set_watchdog(Some(Duration::from_secs(2))).unwrap();
        assert!(!s.watchdog_expired(t0, t0 + Duration::from_millis(1999)));
        assert!(s.watchdog_expired(t0, t0 + Duration::from_secs(2)));
        // jam mundur tidak memicu
        assert!(!s.watchdog_expired(t0 + Duration::from_secs(5), t0));
    }
}
