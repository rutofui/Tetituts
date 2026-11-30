//! Pengulangan tuts di tujuan (D-10): mesin status murni. Tuts yang ditahan diulang oleh adaptor
//! tujuan dengan jeda dan laju OS tujuan, berhenti pada `Up`, pembersihan lease, atau galat.
//! Tidak digerbangi `cfg`; tesnya jalan di host mana pun. Hanya tuts yang paling akhir ditekan yang
//! diulang (seperti keyboard fisik); melepas tuts aktif menghentikan pengulangan.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01):
//! `RepeatTiming { pub delay: Duration, pub interval: Duration }`,
//! `repeat::system_timing() -> io::Result<RepeatTiming>` (Windows: dari SPI; lainnya Unsupported),
//! `Repeater::new(timing: RepeatTiming) -> Repeater` dengan `press(&mut self, usage: u16, now: Instant)`,
//! `release(&mut self, usage: u16)`, `cancel_all(&mut self)`, `due(&mut self, now: Instant) -> Option<u16>`.
//! Pengisi: WS-70. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! WS-70: `system_timing` membaca `SPI_GETKEYBOARDDELAY/SPEED` (hanya Windows; host lain `Unsupported`),
//! konversinya murni di `timing_from_spi`. `Driver` (aditif; pola `platform/macos/src/repeat.rs`) =
//! utas pengulang milik `inject::Sink`: `press`/`release`/`cancel_all` dari utas mana pun, utas
//! internal memanggil `poster(usage)` untuk tiap ulangan SAAT memegang kunci status, jadi `release`
//! yang kembali menjamin tidak ada ulangan sesudahnya. Galat `poster` menghentikan ulangan (`take_failure`).

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepeatTiming {
    /// Jeda sebelum pengulangan pertama.
    pub delay: Duration,
    /// Selang antar pengulangan berikutnya.
    pub interval: Duration,
}

impl Default for RepeatTiming {
    /// Nilai bawaan Windows (sekitar 500 ms, 33 ms); cadangan bila `system_timing` gagal/tak tersedia.
    fn default() -> Self {
        Self {
            delay: Duration::from_millis(500),
            interval: Duration::from_millis(33),
        }
    }
}

/// Jeda dan laju pengulangan milik OS ini (`SystemParametersInfoW`; host bukan Windows: `Unsupported`).
#[cfg(windows)]
pub fn system_timing() -> io::Result<RepeatTiming> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED,
    };
    let (mut delay, mut speed) = (0_u32, 0_u32);
    // SAFETY: `pvparam` menunjuk `u32` hidup selama panggilan, sesuai kontrak kedua aksi SPI ini.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETKEYBOARDDELAY, 0, (&mut delay as *mut u32).cast(), 0) != 0
            && SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, (&mut speed as *mut u32).cast(), 0)
                != 0
    };
    if !ok {
        return Err(io::Error::last_os_error());
    }
    timing_from_spi(delay, speed)
}

#[cfg(not(windows))]
pub fn system_timing() -> io::Result<RepeatTiming> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "repeat: pengaturan sistem hanya dibaca di Windows",
    ))
}

/// Nilai SPI → `RepeatTiming`. `delay` 0..=3 = (n + 1) * 250 ms. `speed` 0..=31 = 2,5..30 ketukan/detik
/// secara linear (dokumentasi `SPI_GETKEYBOARDSPEED`), jadi selang = 1 / (2,5 + n * 27,5 / 31) detik.
/// Di luar rentang = `InvalidData` (pemanggil memakai `RepeatTiming::default()`).
#[cfg_attr(not(windows), allow(dead_code))]
fn timing_from_spi(delay: u32, speed: u32) -> io::Result<RepeatTiming> {
    if delay > 3 || speed > 31 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("repeat: nilai SPI di luar rentang (delay {delay}, speed {speed})"),
        ));
    }
    let per_second = 2.5 + f64::from(speed) * 27.5 / 31.0;
    Ok(RepeatTiming {
        delay: Duration::from_millis(u64::from(delay + 1) * 250),
        interval: Duration::from_secs_f64(1.0 / per_second),
    })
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

struct DriverState {
    rep: Repeater,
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
    /// `poster(usage)` memposting satu ulangan keyDown dan dipanggil di utas internal sambil
    /// memegang kunci status; jangan memanggil `Driver` dari dalamnya.
    pub fn spawn(
        timing: RepeatTiming,
        mut poster: impl FnMut(u16) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Driver> {
        let shared = Arc::new(DriverShared {
            state: Mutex::new(DriverState {
                rep: Repeater::new(timing),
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
                        if let Err(e) = poster(usage) {
                            st.rep.cancel_all();
                            st.failure = Some(e);
                        }
                        continue;
                    }
                    st = match st.rep.next_deadline() {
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

    /// Tuts non-modifier `usage` mulai ditahan.
    pub fn press(&self, usage: u16) {
        let mut st = lock(&self.shared.state);
        st.rep.press(usage, Instant::now());
        self.shared.wake.notify_all();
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

    #[cfg(not(windows))]
    #[test]
    fn system_timing_is_unsupported_off_windows() {
        assert_eq!(
            system_timing().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn spi_values_convert_to_durations() {
        let t = timing_from_spi(1, 31).unwrap(); // bawaan Windows: 500 ms, 30/detik
        assert_eq!(t.delay, Duration::from_millis(500));
        assert!((t.interval.as_secs_f64() - 1.0 / 30.0).abs() < 1e-9);
        let t = timing_from_spi(0, 0).unwrap(); // paling lambat: 250 ms, 2,5/detik
        assert_eq!(t.delay, Duration::from_millis(250));
        assert!((t.interval.as_secs_f64() - 0.4).abs() < 1e-9);
        assert_eq!(
            timing_from_spi(3, 15).unwrap().delay,
            Duration::from_millis(1000)
        );
        // monoton: speed makin besar, selang makin pendek
        let mut prev = Duration::MAX;
        for speed in 0..=31 {
            let i = timing_from_spi(0, speed).unwrap().interval;
            assert!(i < prev);
            prev = i;
        }
        for (d, s) in [(4, 0), (0, 32), (u32::MAX, 0)] {
            assert_eq!(
                timing_from_spi(d, s).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn driver_repeats_until_release_and_reports_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let fast = RepeatTiming {
            delay: Duration::from_millis(5),
            interval: Duration::from_millis(5),
        };
        let count = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&count);
        let d = Driver::spawn(fast, move |u| {
            assert_eq!(u, 0x04);
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        d.press(0x04);
        let t0 = Instant::now();
        while count.load(Ordering::SeqCst) < 3 && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(count.load(Ordering::SeqCst) >= 3);
        d.release(0x04);
        let after = count.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(count.load(Ordering::SeqCst), after);
        drop(d); // join tanpa menggantung

        let d = Driver::spawn(fast, |_| Err(io::Error::other("gagal"))).unwrap();
        d.press(0x05);
        let t0 = Instant::now();
        let failure = loop {
            if let Some(e) = d.take_failure() {
                break Some(e);
            }
            if t0.elapsed() > Duration::from_secs(5) {
                break None;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(failure.is_some());
        assert!(d.take_failure().is_none());
    }
}
