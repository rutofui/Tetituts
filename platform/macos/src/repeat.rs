//! Mesin auto-repeat tuts (murni; dikompilasi di semua host). Dipakai `inject` macOS karena
//! CGEvent sintetis tidak mengulang tuts sendiri.
//!
//! KONSTRUKTOR BEKU: `repeat::RepeatTiming { pub delay: Duration, pub interval: Duration }`;
//! `repeat::system_timing() -> io::Result<RepeatTiming>` (kerangka: `Unsupported`);
//! `repeat::Repeater::new(timing: RepeatTiming) -> Repeater` dengan `press(&mut self, usage: u16, now: Instant)`,
//! `release(&mut self, usage: u16)`, `cancel_all(&mut self)`, `due(&mut self, now: Instant) -> Option<u16>`.
//! Pengisi: WS-20 (penyempurnaan aturan; `system_timing` dari preferensi sistem). Mengubah tanda tangan ini
//! butuh tiket/prosedur perubahan kontrak.
//!
//! `system_timing` membaca `NSEvent.keyRepeatDelay/keyRepeatInterval` (macOS; host lain
//! `Unsupported`). `Driver` (aditif) = utas pengulang milik pemanggil: `press`/`release`/`cancel_all`
//! dipanggil dari utas mana pun, utas internal memanggil `poster(usage, flags)` untuk tiap ulangan
//! (diposting SAAT mengunci status, jadi `release` yang kembali menjamin tidak ada ulangan sesudahnya).
//! Utas berhenti dan di-join pada `Drop`; galat `poster` menghentikan ulangan dan disimpan
//! (`take_failure`).
//!
//! Aturan kerangka: hanya tuts yang paling terakhir ditekan yang mengulang (seperti macOS). Tuts diulang
//! setelah `delay`, lalu tiap `interval`. `release` tuts yang sedang mengulang menghentikan ulangan.
//! `press` untuk tuts yang sudah mengulang diabaikan (tidak mengatur ulang waktu).

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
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

/// Pengaturan auto-repeat sistem (`NSEvent.keyRepeatDelay/Interval`, tanpa izin apa pun).
/// Nilai tidak terhingga atau <= 0 ditolak (`Other`); pemanggil memakai `RepeatTiming::default()`.
#[cfg(target_os = "macos")]
pub fn system_timing() -> io::Result<RepeatTiming> {
    timing_from_secs(
        objc2_app_kit::NSEvent::keyRepeatDelay(),
        objc2_app_kit::NSEvent::keyRepeatInterval(),
    )
}

#[cfg(not(target_os = "macos"))]
pub fn system_timing() -> io::Result<RepeatTiming> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "repeat: pengaturan sistem hanya dibaca di macOS",
    ))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn timing_from_secs(delay: f64, interval: f64) -> io::Result<RepeatTiming> {
    let ok = |v: f64| v.is_finite() && v > 0.0 && v < 60.0;
    if !ok(delay) || !ok(interval) {
        return Err(io::Error::other(format!(
            "pengaturan repeat tuts tidak masuk akal (delay {delay}, interval {interval})"
        )));
    }
    Ok(RepeatTiming {
        delay: Duration::from_secs_f64(delay),
        interval: Duration::from_secs_f64(interval),
    })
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

    /// Waktu ulangan berikutnya (`None` bila tidak ada tuts yang mengulang).
    pub fn next_due(&self) -> Option<Instant> {
        self.active.map(|(_, at)| at)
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

struct DriverState {
    rep: Repeater,
    /// Bit modifier `CGEventFlags` yang berlaku untuk ulangan berikutnya.
    flags: u64,
    closed: bool,
    failure: Option<io::Error>,
}

struct DriverShared {
    state: Mutex<DriverState>,
    wake: Condvar,
}

fn lock(m: &Mutex<DriverState>) -> MutexGuard<'_, DriverState> {
    // Poster yang panik tidak boleh mengunci pemanggil selamanya.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Utas pengulang (lihat kepala berkas).
pub struct Driver {
    shared: Arc<DriverShared>,
    thread: Option<JoinHandle<()>>,
}

impl Driver {
    /// `poster(usage, flags)` memposting satu ulangan keyDown (autorepeat) dan dipanggil di
    /// utas internal sambil memegang kunci status; jangan memanggil `Driver` dari dalamnya.
    pub fn spawn(
        timing: RepeatTiming,
        mut poster: impl FnMut(u16, u64) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Driver> {
        let shared = Arc::new(DriverShared {
            state: Mutex::new(DriverState {
                rep: Repeater::new(timing),
                flags: 0,
                closed: false,
                failure: None,
            }),
            wake: Condvar::new(),
        });
        let inner = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("tetituts-key-repeat".into())
            .spawn(move || {
                let mut st = lock(&inner.state);
                loop {
                    if st.closed {
                        return;
                    }
                    let now = Instant::now();
                    if let Some(usage) = st.rep.due(now) {
                        let flags = st.flags;
                        if let Err(e) = poster(usage, flags) {
                            st.rep.cancel_all();
                            st.failure = Some(e);
                        }
                        continue;
                    }
                    st = match st.rep.next_due() {
                        Some(at) => {
                            inner
                                .wake
                                .wait_timeout(st, at.saturating_duration_since(now))
                                .unwrap_or_else(|e| e.into_inner())
                                .0
                        }
                        None => inner.wake.wait(st).unwrap_or_else(|e| e.into_inner()),
                    };
                }
            })?;
        Ok(Driver {
            shared,
            thread: Some(thread),
        })
    }

    /// Tuts non-modifier `usage` mulai ditahan (`flags` = modifier yang berlaku).
    pub fn press(&self, usage: u16, flags: u64) {
        let mut st = lock(&self.shared.state);
        st.flags = flags;
        st.rep.press(usage, Instant::now());
        self.shared.wake.notify_all();
    }

    /// Modifier berubah saat tuts masih tertahan.
    pub fn set_flags(&self, flags: u64) {
        lock(&self.shared.state).flags = flags;
    }

    pub fn release(&self, usage: u16) {
        let mut st = lock(&self.shared.state);
        st.rep.release(usage);
        self.shared.wake.notify_all();
    }

    pub fn cancel_all(&self) {
        let mut st = lock(&self.shared.state);
        st.rep.cancel_all();
        self.shared.wake.notify_all();
    }

    /// Galat posting ulangan terakhir (sekali ambil); ulangan sudah berhenti.
    pub fn take_failure(&self) -> Option<io::Error> {
        lock(&self.shared.state).failure.take()
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        {
            let mut st = lock(&self.shared.state);
            st.closed = true;
            st.rep.cancel_all();
        }
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod input_tests {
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
    fn timing_from_secs_rejects_nonsense() {
        let t = timing_from_secs(0.5, 0.033).unwrap();
        assert_eq!(t.delay, Duration::from_millis(500));
        assert_eq!(t.interval, Duration::from_millis(33));
        for (d, i) in [
            (0.0, 0.03),
            (0.5, -1.0),
            (f64::NAN, 0.03),
            (0.5, f64::INFINITY),
        ] {
            assert!(timing_from_secs(d, i).is_err());
        }
    }

    #[test]
    fn next_due_follows_state() {
        let t0 = Instant::now();
        let mut r = Repeater::new(timing());
        assert_eq!(r.next_due(), None);
        r.press(0x04, t0);
        assert_eq!(r.next_due(), Some(ms(t0, 500)));
        r.release(0x04);
        assert_eq!(r.next_due(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_timing_reads_positive_values() {
        // Hanya membaca preferensi; tanpa event dan tanpa izin.
        let t = system_timing().expect("NSEvent.keyRepeat*");
        assert!(
            t.delay > Duration::ZERO && t.interval > Duration::ZERO,
            "{t:?}"
        );
        eprintln!("input system_timing: {t:?}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn system_timing_unsupported_off_macos() {
        assert_eq!(
            system_timing().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    type Log = Arc<Mutex<Vec<(u16, u64)>>>;

    fn recording(timing: RepeatTiming) -> (Driver, Log) {
        let log: Log = Arc::default();
        let sink = Arc::clone(&log);
        let d = Driver::spawn(timing, move |u, f| {
            sink.lock().unwrap().push((u, f));
            Ok(())
        })
        .unwrap();
        (d, log)
    }

    fn fast() -> RepeatTiming {
        RepeatTiming {
            delay: Duration::from_millis(30),
            interval: Duration::from_millis(10),
        }
    }

    #[test]
    fn driver_repeats_with_flags_then_release_stops() {
        let (d, log) = recording(fast());
        d.press(0x04, 7);
        let deadline = Instant::now() + Duration::from_secs(3);
        while log.lock().unwrap().len() < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        d.release(0x04);
        let n = log.lock().unwrap().len();
        assert!(n >= 3, "ulangan terlalu sedikit: {n}");
        assert!(log.lock().unwrap().iter().all(|&e| e == (0x04, 7)));
        // Sesudah release kembali, tidak ada ulangan baru.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(log.lock().unwrap().len(), n);
    }

    #[test]
    fn driver_nothing_before_delay_and_cancel_all_stops() {
        let (d, log) = recording(RepeatTiming {
            delay: Duration::from_millis(300),
            interval: Duration::from_millis(10),
        });
        d.press(0x04, 0);
        std::thread::sleep(Duration::from_millis(100));
        assert!(log.lock().unwrap().is_empty());
        d.cancel_all();
        std::thread::sleep(Duration::from_millis(400));
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn driver_poster_error_stops_repeat_and_is_reported_once() {
        let calls = Arc::new(Mutex::new(0u32));
        let c = Arc::clone(&calls);
        let d = Driver::spawn(fast(), move |_, _| {
            *c.lock().unwrap() += 1;
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "x"))
        })
        .unwrap();
        d.press(0x04, 0);
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(*calls.lock().unwrap(), 1);
        assert_eq!(
            d.take_failure().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(d.take_failure().is_none());
    }

    #[test]
    fn driver_drop_joins_thread_without_leak() {
        let alive = Arc::new(());
        let probe = Arc::clone(&alive);
        let d = Driver::spawn(fast(), move |_, _| {
            let _keep = &probe;
            Ok(())
        })
        .unwrap();
        d.press(0x04, 0);
        std::thread::sleep(Duration::from_millis(60));
        drop(d);
        // Closure (dan `probe`) dibebaskan hanya bila utas sudah selesai.
        assert_eq!(Arc::strong_count(&alive), 1);
    }
}
