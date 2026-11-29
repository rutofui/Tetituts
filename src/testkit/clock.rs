//! Jam manual deterministik (murni). `now()` menghasilkan `Instant` nyata
//! (`base + offset`); waktu hanya maju lewat `advance`.

use super::lock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Hook = Box<dyn Fn() + Send + Sync>;

struct Inner {
    base: Instant,
    offset: Mutex<Duration>,
    hooks: Mutex<Vec<Hook>>,
}

#[derive(Clone)]
pub struct ManualClock(Arc<Inner>);

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ManualClock {
    pub fn new() -> Self {
        Self(Arc::new(Inner {
            base: Instant::now(),
            offset: Mutex::new(Duration::ZERO),
            hooks: Mutex::new(Vec::new()),
        }))
    }

    pub fn now(&self) -> Instant {
        self.0.base + *lock(&self.0.offset)
    }

    /// Waktu yang telah berlalu sejak jam dibuat.
    pub fn elapsed(&self) -> Duration {
        *lock(&self.0.offset)
    }

    /// Majukan waktu lalu jalankan kait (mis. pembangun ulang duplex).
    pub fn advance(&self, by: Duration) {
        *lock(&self.0.offset) += by;
        // Kait dipanggil tanpa memegang kunci offset; kait tidak boleh mendaftar kait baru.
        let hooks = lock(&self.0.hooks);
        for hook in hooks.iter() {
            hook();
        }
    }

    /// Daftarkan kait yang dipanggil setiap `advance`.
    pub fn subscribe(&self, hook: impl Fn() + Send + Sync + 'static) {
        lock(&self.0.hooks).push(Box::new(hook));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn advances_only_manually_and_runs_hooks() {
        let clock = ManualClock::new();
        let t0 = clock.now();
        assert_eq!(clock.now(), t0);
        let hits = Arc::new(AtomicU32::new(0));
        let h = hits.clone();
        clock.subscribe(move || {
            h.fetch_add(1, Ordering::SeqCst);
        });
        clock.advance(Duration::from_secs(3));
        assert_eq!(clock.now() - t0, Duration::from_secs(3));
        assert_eq!(clock.elapsed(), Duration::from_secs(3));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let other = clock.clone();
        other.advance(Duration::from_millis(1));
        assert_eq!(clock.elapsed(), Duration::from_millis(3001));
    }
}
