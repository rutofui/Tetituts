//! Pengulangan tuts di tujuan (D-10): mesin status murni. Tuts yang ditahan diulang oleh adaptor
//! tujuan dengan jeda dan laju OS tujuan, berhenti pada `Up`, pembersihan lease, atau galat.
//! Tidak digerbangi `cfg`; tesnya jalan di host mana pun. Hanya tuts yang paling akhir ditekan yang
//! diulang (seperti keyboard fisik); melepas tuts aktif menghentikan pengulangan.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01):
//! `RepeatTiming { pub delay: Duration, pub interval: Duration }`,
//! `repeat::system_timing() -> io::Result<RepeatTiming>` (kerangka: Unsupported),
//! `Repeater::new(timing: RepeatTiming) -> Repeater` dengan `press(&mut self, usage: u16, now: Instant)`,
//! `release(&mut self, usage: u16)`, `cancel_all(&mut self)`, `due(&mut self, now: Instant) -> Option<u16>`.
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepeatTiming {
    /// Jeda sebelum pengulangan pertama.
    pub delay: Duration,
    /// Selang antar pengulangan berikutnya.
    pub interval: Duration,
}

impl Default for RepeatTiming {
    /// Nilai bawaan Windows (sekitar 500 ms, 33 ms); dipakai sampai `system_timing` diisi.
    fn default() -> Self {
        Self {
            delay: Duration::from_millis(500),
            interval: Duration::from_millis(33),
        }
    }
}

/// Jeda dan laju pengulangan milik OS ini. Kerangka: `Unsupported`.
pub fn system_timing() -> io::Result<RepeatTiming> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "repeat: belum diimplementasikan (kerangka WS-01)",
    ))
}

#[derive(Debug)]
pub struct Repeater {
    timing: RepeatTiming,
    held: Vec<u16>,
    /// `(usage, jatuh tempo berikutnya)` untuk tuts yang sedang diulang.
    active: Option<(u16, Instant)>,
}

impl Repeater {
    pub fn new(timing: RepeatTiming) -> Repeater {
        Repeater {
            timing,
            held: Vec::new(),
            active: None,
        }
    }

    /// Tekan awal. Tekan ulang tuts yang sudah tertahan tidak menjadwal ulang.
    pub fn press(&mut self, usage: u16, now: Instant) {
        if self.held.contains(&usage) {
            return;
        }
        self.held.push(usage);
        self.active = Some((usage, now + self.timing.delay));
    }

    pub fn release(&mut self, usage: u16) {
        self.held.retain(|&u| u != usage);
        if matches!(self.active, Some((u, _)) if u == usage) {
            self.active = None;
        }
    }

    pub fn cancel_all(&mut self) {
        self.held.clear();
        self.active = None;
    }

    /// Tuts yang harus diulang sekarang, bila sudah jatuh tempo. Satu hasil per panggilan; bila
    /// pemanggil terlambat jauh, pengulangan berikutnya dijadwalkan `interval` dari `now`
    /// (tidak ada ledakan menyusul).
    pub fn due(&mut self, now: Instant) -> Option<u16> {
        let (usage, at) = self.active?;
        if now < at {
            return None;
        }
        let mut next = at + self.timing.interval;
        if next <= now {
            next = now + self.timing.interval;
        }
        self.active = Some((usage, next));
        Some(usage)
    }

    /// Jatuh tempo terdekat (untuk menjadwal timer pemanggil).
    pub fn next_deadline(&self) -> Option<Instant> {
        self.active.map(|(_, at)| at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing() -> RepeatTiming {
        RepeatTiming {
            delay: Duration::from_millis(400),
            interval: Duration::from_millis(40),
        }
    }

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    #[test]
    fn repeats_after_delay_then_at_interval() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        assert_eq!(r.due(ms(t0, 399)), None);
        assert_eq!(r.due(ms(t0, 400)), Some(0x04));
        assert_eq!(r.due(ms(t0, 410)), None);
        assert_eq!(r.due(ms(t0, 440)), Some(0x04));
        assert_eq!(r.next_deadline(), Some(ms(t0, 480)));
    }

    #[test]
    fn release_and_cancel_stop_repeating() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        r.release(0x04);
        assert_eq!(r.due(ms(t0, 1000)), None);
        r.press(0x05, t0);
        r.press(0x06, t0);
        r.cancel_all();
        assert_eq!(r.due(ms(t0, 2000)), None);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn only_latest_key_repeats_and_duplicate_press_is_ignored() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        r.press(0x05, ms(t0, 100));
        r.press(0x05, ms(t0, 300)); // tekan ulang: tidak menjadwal ulang
        assert_eq!(r.due(ms(t0, 500)), Some(0x05));
        // melepas tuts non-aktif tidak mengganggu
        r.release(0x04);
        assert_eq!(r.due(ms(t0, 540)), Some(0x05));
        r.release(0x05);
        assert_eq!(r.due(ms(t0, 600)), None);
    }

    #[test]
    fn late_caller_does_not_burst() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(0x04, t0);
        assert_eq!(r.due(ms(t0, 5000)), Some(0x04));
        assert_eq!(r.due(ms(t0, 5000)), None);
        assert_eq!(r.due(ms(t0, 5040)), Some(0x04));
    }

    #[test]
    fn system_timing_is_skeleton() {
        assert_eq!(
            system_timing().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
