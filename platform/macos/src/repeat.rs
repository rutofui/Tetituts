//! Mesin auto-repeat tuts (murni; dikompilasi di semua host). Dipakai `inject` macOS (WS-20) karena
//! CGEvent sintetis tidak mengulang tuts sendiri.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `repeat::RepeatTiming { pub delay: Duration, pub interval: Duration }`;
//! `repeat::system_timing() -> io::Result<RepeatTiming>` (kerangka: `Unsupported`);
//! `repeat::Repeater::new(timing: RepeatTiming) -> Repeater` dengan `press(&mut self, usage: u16, now: Instant)`,
//! `release(&mut self, usage: u16)`, `cancel_all(&mut self)`, `due(&mut self, now: Instant) -> Option<u16>`.
//! Pengisi: WS-20 (penyempurnaan aturan; `system_timing` dari preferensi sistem). Mengubah tanda tangan ini
//! butuh tiket/prosedur perubahan kontrak.
//!
//! Aturan kerangka: hanya tuts yang paling terakhir ditekan yang mengulang (seperti macOS). Tuts diulang
//! setelah `delay`, lalu tiap `interval`. `release` tuts yang sedang mengulang menghentikan ulangan.
//! `press` untuk tuts yang sudah mengulang diabaikan (tidak mengatur ulang waktu).

use std::io;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepeatTiming {
    /// Jeda sebelum ulangan pertama.
    pub delay: Duration,
    /// Jarak antar-ulangan berikutnya.
    pub interval: Duration,
}

impl Default for RepeatTiming {
    /// Bawaan macOS kira-kira: 500 ms lalu 33 ms.
    fn default() -> Self {
        RepeatTiming {
            delay: Duration::from_millis(500),
            interval: Duration::from_millis(33),
        }
    }
}

/// Pengaturan auto-repeat sistem (kerangka: belum diimplementasikan).
pub fn system_timing() -> io::Result<RepeatTiming> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "repeat: belum diimplementasikan (kerangka WS-01)",
    ))
}

#[derive(Debug)]
pub struct Repeater {
    timing: RepeatTiming,
    /// (usage tuts, waktu ulangan berikutnya).
    active: Option<(u16, Instant)>,
}

impl Repeater {
    pub fn new(timing: RepeatTiming) -> Repeater {
        Repeater {
            timing,
            active: None,
        }
    }

    pub fn press(&mut self, usage: u16, now: Instant) {
        if matches!(self.active, Some((u, _)) if u == usage) {
            return;
        }
        self.active = Some((usage, now + self.timing.delay));
    }

    pub fn release(&mut self, usage: u16) {
        if matches!(self.active, Some((u, _)) if u == usage) {
            self.active = None;
        }
    }

    pub fn cancel_all(&mut self) {
        self.active = None;
    }

    /// Tuts yang harus diulang sekarang (paling banyak satu per panggilan). Bila terlambat jauh,
    /// ulangan dijadwalkan ulang dari `now` (tanpa semburan susulan).
    pub fn due(&mut self, now: Instant) -> Option<u16> {
        let (usage, at) = self.active?;
        if now < at {
            return None;
        }
        let next = at + self.timing.interval;
        let next = if next <= now {
            now + self.timing.interval
        } else {
            next
        };
        self.active = Some((usage, next));
        Some(usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing() -> RepeatTiming {
        RepeatTiming {
            delay: Duration::from_millis(500),
            interval: Duration::from_millis(50),
        }
    }

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn repeats_after_delay_then_every_interval() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        assert_eq!(r.due(ms(t0, 499)), None);
        assert_eq!(r.due(ms(t0, 500)), Some(0x04));
        assert_eq!(r.due(ms(t0, 520)), None);
        assert_eq!(r.due(ms(t0, 550)), Some(0x04));
        assert_eq!(r.due(ms(t0, 600)), Some(0x04));
    }

    #[test]
    fn release_stops_only_the_repeating_key() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        r.release(0x05);
        assert_eq!(r.due(ms(t0, 500)), Some(0x04));
        r.release(0x04);
        assert_eq!(r.due(ms(t0, 10_000)), None);
    }

    #[test]
    fn latest_key_wins_and_duplicate_press_is_ignored() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        r.press(0x04, ms(t0, 300)); // diabaikan: waktu tidak diatur ulang
        assert_eq!(r.due(ms(t0, 500)), Some(0x04));
        r.press(0x05, ms(t0, 510));
        assert_eq!(r.due(ms(t0, 550)), None);
        assert_eq!(r.due(ms(t0, 1010)), Some(0x05));
        // Melepas tuts lama tidak mempengaruhi tuts baru.
        r.release(0x04);
        assert_eq!(r.due(ms(t0, 1060)), Some(0x05));
    }

    #[test]
    fn cancel_all_clears_and_late_poll_does_not_burst() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        r.cancel_all();
        assert_eq!(r.due(ms(t0, 10_000)), None);
        r.press(0x04, t0);
        assert_eq!(r.due(ms(t0, 5_000)), Some(0x04));
        assert_eq!(r.due(ms(t0, 5_010)), None);
        assert_eq!(r.due(ms(t0, 5_050)), Some(0x04));
    }

    #[test]
    fn system_timing_skeleton_is_unsupported() {
        assert_eq!(
            system_timing().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(RepeatTiming::default().delay, Duration::from_millis(500));
    }
}
