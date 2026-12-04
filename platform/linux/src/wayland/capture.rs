//! Capture Wayland (portal InputCapture + libei sebagai receiver). WS-72 S-CAP.
//!
//! KONSTRUKTOR BEKU: `wayland::capture::Source::new() -> io::Result<Source>`  (impl `InputSource`;
//! `start` -> `Box<capture::Control>`; `Control` impl `CaptureControl` lengkap termasuk
//! `set_chord`/`set_watchdog`).
//!
//! Struktur: inti MURNI di `capture/machine.rs` (tanpa cfg; dites di host dengan event tiruan):
//! aktivasi/rev, penghalang, event libei -> `Captured`, chord, watchdog, any_held, antrean penuh.
//! Sesi portal + soket ei ada di `capture/os.rs` (hanya Linux; di non-Linux rintisan `Unsupported`).
//!
//! Perilaku (kecocokan-port kolom wl):
//! - `caps()` = `{pointer_observe: false, barriers: true}` HANYA bila antarmuka portal InputCapture
//!   ada dan mengiklankan Keyboard+Pointer (probe di utas latar sejak `new`, tunggu ≤1 s per panggilan;
//!   hanya jawaban probe yang di-cache, tenggat habis tidak, agar portal yang lambat bangun saat
//!   startup dingin masih terdeteksi pada panggilan berikutnya; KT-8 I1); selain itu
//!   `{false,false}` dan `start` -> `Unsupported`.
//! - `start` memblokir sampai dialog portal selesai (U-3(h)); ditolak -> `PermissionDenied`.
//! - `set_mode(Suppress)` tanpa aktivasi compositor -> `Unsupported`; `Observe` saat aktif =
//!   `release(aktivasi sekarang, None)`. `warp` selalu `Unsupported` (pakai `release(.., at)`).
//! - Hanya aktivasi compositor (penghalang) yang memulai capture; `any_held` terlacak.
//! - Keputusan `rev`/ZonesChanged/penghalang tertolak: lihat kepala `capture/machine.rs`.

use std::io;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tetituts::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, SourceCaps,
};

mod machine;
use machine::Core;

#[cfg(target_os = "linux")]
mod os;
/// Rintisan non-Linux: tak ada portal.
#[cfg(not(target_os = "linux"))]
mod os {
    use super::*;

    pub(super) struct Link;

    impl Link {
        pub(super) fn set_barriers(&self, _rev: u32, _b: Vec<Barrier>) -> io::Result<()> {
            Err(super::unsupported("set_barriers"))
        }
        pub(super) fn release(&self, _op: super::machine::ReleaseOp) -> io::Result<()> {
            Err(super::unsupported("release"))
        }
        pub(super) fn stop(self) {}
    }

    pub(super) fn spawn_probe() -> Option<Receiver<bool>> {
        None
    }

    pub(super) fn start(_events: SyncSender<Captured>) -> io::Result<(Arc<Mutex<Core>>, Link)> {
        Err(super::unsupported("start"))
    }
}

/// Tenggat probe antarmuka portal untuk `caps()`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("wayland::capture: {what} is unsupported by this backend"),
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
                "Input capture: the shortcut requires a recognized key and a modifier",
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
                "Input capture: the watchdog timeout must be greater than zero",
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

/// Sumber capture: probe portal di `new`, sesi dibuat saat `start`.
pub struct Source {
    caps: OnceLock<bool>,
    probe: Mutex<Option<Receiver<bool>>>,
}

impl Source {
    /// Tidak memblokir dan tidak membuka dialog: probe antarmuka berjalan di utas latar.
    pub fn new() -> io::Result<Source> {
        Ok(Source {
            caps: OnceLock::new(),
            probe: Mutex::new(os::spawn_probe()),
        })
    }

    /// Hanya jawaban probe yang di-cache; tenggat habis -> `false` sekarang, probe tetap ditunggu
    /// pada panggilan berikutnya (xdg-desktop-portal diaktifkan D-Bus dan bisa >1 s saat dingin).
    fn portal_ready(&self) -> bool {
        use std::sync::mpsc::RecvTimeoutError;
        if let Some(&v) = self.caps.get() {
            return v;
        }
        let mut probe = self.probe.lock().unwrap_or_else(|e| e.into_inner());
        let v = match probe.as_ref().map(|rx| rx.recv_timeout(PROBE_TIMEOUT)) {
            Some(Err(RecvTimeoutError::Timeout)) => return false,
            Some(Ok(v)) => v,
            // Utas probe mati tanpa jawaban, atau sudah dijawab pemanggil lain (cache terisi).
            Some(Err(RecvTimeoutError::Disconnected)) | None => {
                self.caps.get().copied().unwrap_or(false)
            }
        };
        *probe = None;
        let _ = self.caps.set(v);
        v
    }
}

impl InputSource for Source {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            pointer_observe: false,
            barriers: self.portal_ready(),
        }
    }

    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        if !self.portal_ready() {
            return Err(unsupported("start (InputCapture portal unavailable)"));
        }
        let (core, link) = os::start(events)?;
        Ok(Box::new(Control {
            core,
            link: Some(link),
        }))
    }
}

/// Kendali capture. Dibuat BARU per `start` (chord bawaan, watchdog `None`).
pub struct Control {
    core: Arc<Mutex<Core>>,
    link: Option<os::Link>,
}

impl Control {
    /// Kendali tanpa sesi portal (inti saja): dipakai tes dan sebagai keadaan awal.
    pub fn new() -> Control {
        let (tx, _rx) = sync_channel(1); // penerima di-drop: tak ada engine
        Control {
            core: Arc::new(Mutex::new(Core::new(tx))),
            link: None,
        }
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Chord yang berlaku sekarang.
    pub fn chord(&self) -> Chord {
        self.core().ctl().chord().clone()
    }

    /// Watchdog yang berlaku sekarang.
    pub fn watchdog(&self) -> Option<Duration> {
        self.core().ctl().watchdog()
    }

    /// Turunkan capture ke lokal di inti, lalu lepas di portal; gagal -> kembalikan keadaan.
    fn release_active(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        let Some((active, op)) = self.core().plan_release(activation, at) else {
            return Ok(());
        };
        match &self.link {
            Some(link) => link
                .release(op)
                .inspect_err(|_| self.core().restore(active)),
            None => Ok(()),
        }
    }
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureControl for Control {
    fn suppress_started_at(&self) -> Option<Instant> {
        self.core().active().map(|activation| activation.since)
    }

    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        match mode {
            CaptureMode::Observe => self.release_active(None, None),
            CaptureMode::Suppress => self.core().check_suppress(),
        }
    }

    fn set_barriers(&self, rev: u32, barriers: &[Barrier]) -> io::Result<()> {
        machine::to_portal(barriers)?; // validasi lebih dulu: himpunan lama tak disentuh
        match &self.link {
            Some(link) => link.set_barriers(rev, barriers.to_vec()),
            None => {
                self.core().commit_barriers(rev, barriers);
                Ok(())
            }
        }
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        self.release_active(activation, at)
    }

    fn warp(&self, _x: i32, _y: i32) -> io::Result<()> {
        Err(unsupported("warp (gunakan release(.., at))"))
    }

    fn any_held(&self) -> io::Result<bool> {
        Ok(self.core().any_held())
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        self.core().ctl().set_chord(chord)
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        self.core().ctl().set_watchdog(max)
    }

    fn stop(self: Box<Self>) {
        if let Some(link) = self.link {
            link.stop();
        }
    }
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

    /// Kendali tanpa portal (inti saja): perilaku U-3 untuk mode/lepas/warp/any_held.
    #[test]
    fn k1_marker_reads_compositor_activation_and_clears_on_release() {
        let c = Control::new();
        let now = Instant::now();
        assert_eq!(c.suppress_started_at(), None);
        c.set_barriers(
            1,
            &[Barrier {
                id: 2,
                x1: 1,
                y1: 2,
                x2: 1,
                y2: 9,
            }],
        )
        .unwrap();
        c.core().activated(now, Some(4), None, Some(2));
        c.set_mode(CaptureMode::Suppress).unwrap();
        assert_eq!(c.suppress_started_at(), Some(now));
        c.release(Some(4), None).unwrap();
        assert_eq!(c.suppress_started_at(), None);
    }

    #[test]
    fn detached_control_modes_and_ops() {
        let c = Control::new();
        // Observe tanpa aktivasi: Ok; Suppress tanpa aktivasi compositor: Unsupported
        c.set_mode(CaptureMode::Observe).unwrap();
        assert_eq!(
            c.set_mode(CaptureMode::Suppress).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        // release tanpa aktivasi: idempoten Ok, termasuk dengan `at` dan aktivasi lama
        c.release(Some(1), Some((5, 5))).unwrap();
        c.release(None, None).unwrap();
        c.release(None, Some((1, 2))).unwrap();
        // warp tidak ada di Wayland
        assert_eq!(c.warp(0, 0).unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(!c.any_held().unwrap());
        Box::new(c).stop();
    }

    #[test]
    fn set_barriers_validates_before_anything_else() {
        let c = Control::new();
        let b = |id, x1, y1, x2, y2| Barrier { id, x1, y1, x2, y2 };
        c.set_barriers(1, &[]).unwrap();
        c.set_barriers(2, &[b(1, 0, 0, 0, 9)]).unwrap();
        for bad in [
            vec![b(0, 0, 0, 0, 9)],
            vec![b(1, 0, 0, 3, 9)],
            vec![b(1, 0, 0, 0, 9), b(1, 5, 0, 5, 9)],
        ] {
            assert_eq!(
                c.set_barriers(3, &bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        // himpunan sah terakhir tetap (rev 2)
        assert_eq!(c.core().installed().unwrap().0, 2);
    }

    #[test]
    fn slow_probe_is_not_cached_as_absent() {
        let (tx, rx) = std::sync::mpsc::channel();
        let s = Source {
            caps: OnceLock::new(),
            probe: Mutex::new(Some(rx)),
        };
        assert!(!s.caps().barriers, "belum dijawab");
        tx.send(true).unwrap();
        drop(tx);
        assert!(s.caps().barriers, "jawaban terlambat tetap diterima");
        assert!(s.caps().barriers, "jawaban di-cache");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn source_without_portal_has_no_caps_and_start_is_unsupported() {
        let mut s = Source::new().unwrap();
        assert_eq!(s.caps(), SourceCaps::default());
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        assert_eq!(
            s.start(tx).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
