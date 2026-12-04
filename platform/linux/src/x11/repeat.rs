//! Mesin status MURNI untuk auto-repeat tuts (belum dipastikan [?]; WS-71 memutuskan: risiko
//! pengulangan ganda bila server X mengulang tuts yang ditahan lewat XTEST). Bentuk sama dengan desain macOS.
//!
//! KONSTRUKTOR BEKU: `repeat::RepeatTiming { pub delay: Duration, pub interval: Duration }`,
//! `repeat::system_timing() -> io::Result<RepeatTiming>` (Linux: XKB GetControls; lainnya Unsupported),
//! `repeat::Repeater::new(timing: RepeatTiming) -> Repeater` dengan
//! `press(&mut self, usage: u16, now: Instant)`, `release(&mut self, usage: u16)`,
//! `cancel_all(&mut self)`, `due(&mut self, now: Instant) -> Option<u16>`.
//! Pengisi: WS-71 (`system_timing` dari XKB `GetControls`). Mengubah tanda tangan ini butuh
//! tiket/prosedur perubahan kontrak.

use std::io;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepeatTiming {
    /// Jeda sebelum pengulangan pertama.
    pub delay: Duration,
    /// Jarak antarpengulangan sesudahnya.
    pub interval: Duration,
}

impl Default for RepeatTiming {
    fn default() -> Self {
        Self {
            delay: Duration::from_millis(500),
            interval: Duration::from_millis(33),
        }
    }
}

/// Jeda/laju dari XKB `GetControls` (milidetik) -> `RepeatTiming`. Nol = tak bermakna (interval 0
/// meledakkan `Repeater`) -> `InvalidData`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn timing_from_xkb(delay_ms: u16, interval_ms: u16) -> io::Result<RepeatTiming> {
    if delay_ms == 0 || interval_ms == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Key repeat: XKB reported a zero delay or interval",
        ));
    }
    Ok(RepeatTiming {
        delay: Duration::from_millis(delay_ms.into()),
        interval: Duration::from_millis(interval_ms.into()),
    })
}

/// Waktu pengulangan sistem: XKB `GetControls` pada keyboard inti (`DISPLAY` lokal). Galat -> pemanggil
/// memakai `RepeatTiming::default()`. Di luar Linux: `Unsupported`.
#[cfg(target_os = "linux")]
pub fn system_timing() -> io::Result<RepeatTiming> {
    use x11rb::protocol::xkb::{ConnectionExt as _, ID};
    let other = |e: &dyn std::fmt::Display| io::Error::other(format!("repeat: {e}"));
    let display = std::env::var("DISPLAY")
        .ok()
        .and_then(|d| super::local_display(&d))
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "Key repeat: no local DISPLAY")
        })?;
    let (connection, _) = x11rb::connect(Some(&display)).map_err(|e| other(&e))?;
    let xkb = connection
        .xkb_use_extension(1, 0)
        .map_err(|e| other(&e))?
        .reply()
        .map_err(|e| other(&e))?;
    if !xkb.supported {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Key repeat: XKB is unavailable",
        ));
    }
    let controls = connection
        .xkb_get_controls(ID::USE_CORE_KBD.into())
        .map_err(|e| other(&e))?
        .reply()
        .map_err(|e| other(&e))?;
    timing_from_xkb(controls.repeat_delay, controls.repeat_interval)
}

#[cfg(not(target_os = "linux"))]
pub fn system_timing() -> io::Result<RepeatTiming> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "repeat: hanya Linux (XKB GetControls)",
    ))
}

/// Hanya tuts yang terakhir ditekan yang berulang (perilaku keyboard umum); melepasnya
/// menghentikan pengulangan, melepas tuts lain tidak.
#[derive(Debug)]
pub struct Repeater {
    timing: RepeatTiming,
    active: Option<(u16, Instant)>,
}

impl Repeater {
    pub fn new(timing: RepeatTiming) -> Repeater {
        Repeater {
            timing,
            active: None,
        }
    }

    /// Tuts ditekan: mulai hitung dari `now + delay`. Menekan tuts yang sudah berulang diabaikan.
    pub fn press(&mut self, usage: u16, now: Instant) {
        if matches!(self.active, Some((u, _)) if u == usage) {
            return;
        }
        self.active = now.checked_add(self.timing.delay).map(|at| (usage, at));
    }

    pub fn release(&mut self, usage: u16) {
        if matches!(self.active, Some((u, _)) if u == usage) {
            self.active = None;
        }
    }

    pub fn cancel_all(&mut self) {
        self.active = None;
    }

    /// Tuts yang harus diulang sekarang (paling banyak satu per panggilan), dan jadwalkan
    /// berikutnya. Tertinggal jauh tidak memicu ledakan: jadwal berikutnya dihitung dari `now`.
    pub fn due(&mut self, now: Instant) -> Option<u16> {
        let (usage, at) = self.active?;
        if now < at {
            return None;
        }
        let next = at
            .checked_add(self.timing.interval)
            .filter(|n| *n > now)
            .or_else(|| now.checked_add(self.timing.interval));
        self.active = next.map(|n| (usage, n));
        Some(usage)
    }

    /// Kapan `due` berikutnya akan berbunyi (untuk menidurkan loop).
    pub fn next_deadline(&self) -> Option<Instant> {
        self.active.map(|(_, at)| at)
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
    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn nothing_due_without_press() {
        let mut r = Repeater::new(timing());
        assert_eq!(r.due(Instant::now()), None);
        assert_eq!(r.next_deadline(), None);
    }

    #[test]
    fn delay_then_interval() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(4, t0);
        assert_eq!(r.due(t0 + MS(499)), None);
        assert_eq!(r.due(t0 + MS(500)), Some(4));
        assert_eq!(r.due(t0 + MS(540)), None);
        assert_eq!(r.due(t0 + MS(550)), Some(4));
        assert_eq!(r.due(t0 + MS(600)), Some(4));
    }

    #[test]
    fn late_poll_does_not_burst() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(4, t0);
        assert_eq!(r.due(t0 + MS(5000)), Some(4));
        assert_eq!(r.due(t0 + MS(5000)), None);
        assert_eq!(r.due(t0 + MS(5049)), None);
        assert_eq!(r.due(t0 + MS(5050)), Some(4));
    }

    #[test]
    fn release_stops_only_the_repeating_key() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(4, t0);
        r.press(5, t0 + MS(100));
        r.release(4);
        assert_eq!(r.due(t0 + MS(600)), Some(5));
        r.release(5);
        assert_eq!(r.due(t0 + MS(2000)), None);
    }

    #[test]
    fn repress_same_key_keeps_schedule_and_cancel_clears() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        r.press(4, t0);
        r.press(4, t0 + MS(300));
        assert_eq!(r.due(t0 + MS(500)), Some(4));
        r.cancel_all();
        assert_eq!(r.due(t0 + MS(5000)), None);
    }

    #[test]
    fn xkb_timing_maps_ms_and_rejects_zero() {
        let t = timing_from_xkb(660, 25).unwrap();
        assert_eq!((t.delay, t.interval), (MS(660), MS(25)));
        assert_eq!(
            timing_from_xkb(0, 25).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            timing_from_xkb(660, 0).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let d = RepeatTiming::default();
        assert!(d.delay > d.interval);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn system_timing_is_unsupported_off_linux() {
        assert_eq!(
            system_timing().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
