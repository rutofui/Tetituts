//! `ScriptedSource`: `InputSource` + `CaptureControl` berskrip (murni).
//!
//! Peristiwa dikirim lewat `SyncSender` yang diberikan `start` dengan
//! `try_send` (tidak pernah memblokir). Yang tidak muat disimpan di antrean
//! keluar dan dikirim ulang oleh `SourceHandle::pump` (juga otomatis tiap
//! panggilan kendali).
//!
//! Mode penghalang (`caps.barriers`): aktivasi didaftarkan lewat
//! `SourceHandle::arm_activation(rev, ...)` dan baru dikirim bila tes memicu
//! `fire(rev)` atau bila `set_barriers(rev, ..)` dipanggil dengan rev itu.
//! Chord yang berlaku di-reset ke `Chord::default()` pada tiap `start`. Bila
//! skrip/`emit` memancarkan `Captured::Chord(_)` saat mode terakhir `Suppress`,
//! sumber mencatat turun ke `CaptureMode::Observe` di `modes` (gagal-terbuka,
//! seperti capture sungguhan).
//!
//! Overflow (`ForceReason::Overflow`) tidak ditiru: antrean penuh hanya
//! menumpuk di `backlog` (aturan antrean penuh: lihat `ports::InputSource`).
//!
//! `release(Some(a), ..)` untuk aktivasi yang bukan aktivasi terakhir yang
//! dikirim diabaikan dan dicatat di `ignored_releases`.

use super::lock;
use crate::lease::Input;
use crate::ports::{
    Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, SourceCaps,
};
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `(activation, at)` argumen `release`.
pub type Release = (Option<u64>, Option<(i32, i32)>);

struct State {
    caps: SourceCaps,
    script: VecDeque<Captured>,
    outbox: VecDeque<Captured>,
    tx: Option<SyncSender<Captured>>,
    starts: u32,
    stopped: bool,
    modes: Vec<CaptureMode>,
    reject_suppress: bool,
    reject_park: bool,
    reject_release: bool,
    reject_observe: bool,
    down_before_ack: Option<crate::lease::Control>,
    inputs_at_switch: Option<crate::lease::Control>,
    suppress_started_at: Option<Instant>,
    barriers: Vec<(u32, Vec<Barrier>)>,
    ignored_barrier_calls: u32,
    armed: Vec<(u32, Captured)>,
    current_activation: Option<u64>,
    releases: Vec<Release>,
    ignored_releases: Vec<Release>,
    warps: Vec<(i32, i32)>,
    parks: Vec<(i32, i32)>,
    hide_cursor: Vec<bool>,
    any_held: bool,
    held_summary: Option<crate::ports::HeldSummary>,
    chords: Vec<Chord>,
    watchdogs: Vec<Option<Duration>>,
}

impl State {
    /// Kirim sebanyak mungkin tanpa memblokir. Mengembalikan jumlah terkirim.
    /// Capture sungguhan turun ke `Observe` sendiri saat chord terdeteksi
    /// dalam `Suppress`; tiru dengan mencatatnya di `modes` saat terkirim.
    fn note_sent(&mut self, ev: &Captured) {
        if matches!(ev, Captured::Chord(_)) && self.modes.last() == Some(&CaptureMode::Suppress) {
            self.modes.push(CaptureMode::Observe);
        }
    }

    fn flush(&mut self) -> usize {
        let Some(tx) = self.tx.clone() else { return 0 };
        let mut sent = 0;
        while let Some(ev) = self.outbox.pop_front() {
            match tx.try_send(ev) {
                Ok(()) => {
                    sent += 1;
                    self.note_sent(&ev);
                    if let Captured::Activated { activation, .. } = ev {
                        self.current_activation = Some(activation);
                    }
                }
                Err(TrySendError::Full(ev)) => {
                    self.outbox.push_front(ev);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.outbox.clear();
                    break;
                }
            }
        }
        sent
    }

    fn fire(&mut self, rev: u32) -> usize {
        let mut fired = 0;
        let mut i = 0;
        while i < self.armed.len() {
            if self.armed[i].0 == rev {
                let (_, ev) = self.armed.remove(i);
                self.outbox.push_back(ev);
                fired += 1;
            } else {
                i += 1;
            }
        }
        self.flush();
        fired
    }
}

pub struct ScriptedSource {
    shared: Arc<Mutex<State>>,
}

#[derive(Clone)]
pub struct SourceHandle {
    shared: Arc<Mutex<State>>,
}

struct Control {
    shared: Arc<Mutex<State>>,
}

impl ScriptedSource {
    /// `script` diputar berurutan saat `start`.
    pub fn new(caps: SourceCaps, script: Vec<Captured>) -> Self {
        Self {
            shared: Arc::new(Mutex::new(State {
                caps,
                script: script.into(),
                outbox: VecDeque::new(),
                tx: None,
                starts: 0,
                stopped: false,
                modes: Vec::new(),
                reject_suppress: false,
                reject_park: false,
                reject_release: false,
                reject_observe: false,
                down_before_ack: None,
                inputs_at_switch: None,
                suppress_started_at: None,
                barriers: Vec::new(),
                ignored_barrier_calls: 0,
                armed: Vec::new(),
                current_activation: None,
                releases: Vec::new(),
                ignored_releases: Vec::new(),
                warps: Vec::new(),
                parks: Vec::new(),
                hide_cursor: Vec::new(),
                any_held: false,
                held_summary: None,
                chords: Vec::new(),
                watchdogs: Vec::new(),
            })),
        }
    }

    /// Sumber pengamat penunjuk (macOS/Windows/X11) tanpa skrip.
    pub fn observing() -> Self {
        Self::new(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            Vec::new(),
        )
    }

    /// Sumber mode penghalang (Wayland) tanpa skrip.
    pub fn barrier_mode() -> Self {
        Self::new(
            SourceCaps {
                pointer_observe: false,
                barriers: true,
            },
            Vec::new(),
        )
    }

    pub fn handle(&self) -> SourceHandle {
        SourceHandle {
            shared: self.shared.clone(),
        }
    }

    pub fn pair(caps: SourceCaps, script: Vec<Captured>) -> (Self, SourceHandle) {
        let s = Self::new(caps, script);
        let h = s.handle();
        (s, h)
    }
}

impl InputSource for ScriptedSource {
    fn caps(&self) -> SourceCaps {
        lock(&self.shared).caps
    }

    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        let mut s = lock(&self.shared);
        s.starts += 1;
        s.stopped = false;
        s.suppress_started_at = None;
        s.chords.clear();
        s.tx = Some(events);
        let script = std::mem::take(&mut s.script);
        s.outbox.extend(script);
        s.flush();
        Ok(Box::new(Control {
            shared: self.shared.clone(),
        }))
    }
}

impl CaptureControl for Control {
    fn set_mode(&self, mode: CaptureMode) -> io::Result<()> {
        let mut s = lock(&self.shared);
        if mode == CaptureMode::Observe && s.reject_observe {
            return Err(io::Error::other("Observe not acknowledged"));
        }
        if mode == CaptureMode::Suppress {
            if s.reject_suppress {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "suppress rejected",
                ));
            }
            if let Some(control) = s.down_before_ack.take() {
                s.outbox.push_back(Captured::Input {
                    input: Input::Down(control),
                    at: Instant::now(),
                });
                s.flush();
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "local Down before ACK",
                ));
            }
            let boundary = Instant::now();
            s.suppress_started_at = Some(boundary);
            if let Some(c) = s.inputs_at_switch.take() {
                // Klik lokal selesai, lalu Down milik remote sebelum pemanggil menerima ACK.
                for input in [Input::Down(c), Input::Up(c)] {
                    s.outbox.push_back(Captured::Input {
                        input,
                        at: boundary - Duration::from_nanos(1),
                    });
                }
                s.outbox.push_back(Captured::Input {
                    input: Input::Down(c),
                    at: boundary,
                });
            }
        }
        s.modes.push(mode);
        s.flush();
        Ok(())
    }

    fn suppress_started_at(&self) -> Option<Instant> {
        lock(&self.shared).suppress_started_at
    }

    fn set_barriers(&self, rev: u32, barriers: &[Barrier]) -> io::Result<()> {
        let mut s = lock(&self.shared);
        if !s.caps.barriers {
            s.ignored_barrier_calls += 1;
            return Ok(());
        }
        s.barriers.push((rev, barriers.to_vec()));
        s.fire(rev);
        Ok(())
    }

    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()> {
        let mut s = lock(&self.shared);
        if s.reject_release {
            return Err(io::Error::other("release failed"));
        }
        if let Some(a) = activation {
            if s.current_activation != Some(a) {
                s.ignored_releases.push((activation, at));
                return Ok(());
            }
        }
        s.current_activation = None;
        s.releases.push((activation, at));
        if activation.is_none() && s.caps.pointer_observe {
            s.modes.push(CaptureMode::Observe);
            s.flush();
        }
        Ok(())
    }

    fn warp(&self, x: i32, y: i32) -> io::Result<()> {
        lock(&self.shared).warps.push((x, y));
        Ok(())
    }

    fn park_cursor(&self, x: i32, y: i32) -> io::Result<()> {
        let mut s = lock(&self.shared);
        if s.reject_park {
            Err(io::Error::other("park failed"))
        } else {
            s.parks.push((x, y));
            Ok(())
        }
    }

    fn set_hide_cursor(&self, on: bool) {
        lock(&self.shared).hide_cursor.push(on);
    }

    fn any_held(&self) -> io::Result<bool> {
        Ok(lock(&self.shared).any_held)
    }

    fn held_sample(&self) -> io::Result<(bool, Option<crate::ports::HeldSummary>)> {
        let state = lock(&self.shared);
        Ok((state.any_held, state.held_summary))
    }

    fn set_chord(&self, chord: &Chord) -> io::Result<()> {
        if !chord.is_valid() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid chord"));
        }
        lock(&self.shared).chords.push(chord.clone());
        Ok(())
    }

    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()> {
        lock(&self.shared).watchdogs.push(max);
        Ok(())
    }

    fn stop(self: Box<Self>) {
        let mut s = lock(&self.shared);
        s.stopped = true;
        s.tx = None;
        s.outbox.clear();
    }
}

impl SourceHandle {
    /// Identify the current suppression interval, including a regrant to the same peer.
    #[cfg(feature = "dev-hooks")]
    pub fn playback_epoch(&self) -> Option<Instant> {
        let s = lock(&self.shared);
        if s.stopped || s.modes.last() != Some(&CaptureMode::Suppress) {
            return None;
        }
        s.suppress_started_at
    }

    /// Admit directly into the bounded source channel while the same suppression
    /// interval is active. Never leave a pending event for a subsequent lease.
    #[cfg(feature = "dev-hooks")]
    pub fn try_playback(&self, epoch: Instant, input: Input) -> io::Result<()> {
        let s = lock(&self.shared);
        if s.suppress_started_at != Some(epoch) || s.modes.last() != Some(&CaptureMode::Suppress) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let tx = s.tx.as_ref().ok_or(io::ErrorKind::BrokenPipe)?;
        tx.try_send(Captured::Input {
            input,
            at: Instant::now(),
        })
        .map_err(|err| match err {
            TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
            TrySendError::Disconnected(_) => io::ErrorKind::BrokenPipe.into(),
        })
    }

    /// Kirim ulang peristiwa yang tertahan karena kanal penuh; jumlah terkirim.
    pub fn pump(&self) -> usize {
        lock(&self.shared).flush()
    }

    /// Kirim satu peristiwa sekarang (antre bila kanal penuh).
    pub fn emit(&self, ev: Captured) {
        let mut s = lock(&self.shared);
        s.outbox.push_back(ev);
        s.flush();
    }

    /// Jumlah peristiwa yang belum terkirim (kanal penuh).
    pub fn backlog(&self) -> usize {
        lock(&self.shared).outbox.len()
    }

    /// Daftarkan aktivasi tertunda untuk `rev`; dikirim oleh `fire(rev)` atau
    /// `set_barriers(rev, ..)`.
    pub fn arm_activation(&self, rev: u32, activation: u64, barrier: u32, x: i32, y: i32) {
        lock(&self.shared).armed.push((
            rev,
            Captured::Activated {
                rev,
                activation,
                barrier,
                x,
                y,
            },
        ));
    }

    /// Picu aktivasi tertunda untuk `rev`; jumlah yang dikirim/diantrekan.
    pub fn fire(&self, rev: u32) -> usize {
        lock(&self.shared).fire(rev)
    }

    pub fn armed_count(&self) -> usize {
        lock(&self.shared).armed.len()
    }

    pub fn set_held_summary(&self, summary: Option<crate::ports::HeldSummary>) {
        lock(&self.shared).held_summary = summary;
    }

    pub fn set_any_held(&self, held: bool) {
        lock(&self.shared).any_held = held;
    }

    /// `set_mode(Suppress)` mengembalikan Err (mis. SecureInput).
    pub fn reject_suppress(&self, reject: bool) {
        lock(&self.shared).reject_suppress = reject;
    }

    /// Aksi callback sintetis di sela probe dan ACK, saat input masih lokal.
    pub fn down_before_ack(&self, control: crate::lease::Control) {
        lock(&self.shared).down_before_ack = Some(control);
    }

    pub fn inputs_at_switch(&self, control: crate::lease::Control) {
        lock(&self.shared).inputs_at_switch = Some(control);
    }

    pub fn reject_park(&self, reject: bool) {
        lock(&self.shared).reject_park = reject;
    }

    /// `release` gagal tanpa mengubah mode (input lokal tetap tertahan).
    pub fn reject_release(&self, reject: bool) {
        lock(&self.shared).reject_release = reject;
    }

    /// Fail an explicit Observe request, including after a capture restart.
    pub fn reject_observe(&self, reject: bool) {
        lock(&self.shared).reject_observe = reject;
    }

    pub fn start_count(&self) -> u32 {
        lock(&self.shared).starts
    }

    pub fn is_stopped(&self) -> bool {
        lock(&self.shared).stopped
    }

    pub fn modes(&self) -> Vec<CaptureMode> {
        lock(&self.shared).modes.clone()
    }

    pub fn last_mode(&self) -> Option<CaptureMode> {
        lock(&self.shared).modes.last().copied()
    }

    /// Riwayat `set_barriers` yang berefek: `(rev, segmen)`.
    pub fn barrier_history(&self) -> Vec<(u32, Vec<Barrier>)> {
        lock(&self.shared).barriers.clone()
    }

    /// `set_barriers` yang diabaikan karena `!caps.barriers`.
    pub fn ignored_barrier_calls(&self) -> u32 {
        lock(&self.shared).ignored_barrier_calls
    }

    pub fn releases(&self) -> Vec<Release> {
        lock(&self.shared).releases.clone()
    }

    /// Pelepasan untuk aktivasi lama yang diabaikan.
    pub fn ignored_releases(&self) -> Vec<Release> {
        lock(&self.shared).ignored_releases.clone()
    }

    pub fn warps(&self) -> Vec<(i32, i32)> {
        lock(&self.shared).warps.clone()
    }

    /// Argumen `park_cursor` yang berhasil.
    pub fn parks(&self) -> Vec<(i32, i32)> {
        lock(&self.shared).parks.clone()
    }

    /// Riwayat panggilan `set_hide_cursor`.
    pub fn hide_cursor_calls(&self) -> Vec<bool> {
        lock(&self.shared).hide_cursor.clone()
    }

    /// Aktivasi yang sedang berlaku (terakhir terkirim dan belum dilepas).
    pub fn current_activation(&self) -> Option<u64> {
        lock(&self.shared).current_activation
    }

    /// Riwayat `set_chord` yang diterima sejak `start` terakhir (direset tiap
    /// `start`; chord tidak sah ditolak, tidak dicatat).
    pub fn chords(&self) -> Vec<Chord> {
        lock(&self.shared).chords.clone()
    }

    /// Chord yang berlaku: terakhir diterima sejak `start` terakhir, atau
    /// `Chord::default()` (setelah `start` ulang kembali ke bawaan).
    pub fn current_chord(&self) -> Chord {
        lock(&self.shared)
            .chords
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// Riwayat `set_watchdog`.
    pub fn watchdogs(&self) -> Vec<Option<Duration>> {
        lock(&self.shared).watchdogs.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lease::Input;
    use crate::ports::{ChordAction, StopReason};
    use std::sync::mpsc::{sync_channel, TryRecvError};
    use std::time::Instant;

    #[test]
    fn plays_script_and_records_controls() {
        let at = Instant::now();
        let script = vec![
            Captured::Input {
                input: Input::Motion { dx: 1, dy: 0 },
                at,
            },
            Captured::Chord(ChordAction::ReturnLocal),
            Captured::Pointer { x: 3, y: 4, at },
        ];
        let (mut src, h) = ScriptedSource::pair(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            script.clone(),
        );
        assert_eq!(
            src.caps(),
            SourceCaps {
                pointer_observe: true,
                barriers: false
            }
        );
        let (tx, rx) = sync_channel(8);
        let ctl = src.start(tx).unwrap();
        for want in &script {
            assert_eq!(rx.try_recv().unwrap(), *want);
        }
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Empty);
        ctl.set_mode(CaptureMode::Suppress).unwrap();
        ctl.warp(5, 6).unwrap();
        ctl.release(None, Some((1, 2))).unwrap();
        // tanpa penghalang: set_barriers tanpa efek
        ctl.set_barriers(1, &[]).unwrap();
        assert!(!ctl.any_held().unwrap());
        h.set_any_held(true);
        assert!(ctl.any_held().unwrap());
        assert_eq!(h.modes(), [CaptureMode::Suppress, CaptureMode::Observe]);
        assert_eq!(h.warps(), [(5, 6)]);
        assert_eq!(h.releases(), [(None, Some((1, 2)))]);
        assert_eq!(h.ignored_barrier_calls(), 1);
        assert!(h.barrier_history().is_empty());
        h.reject_suppress(true);
        assert!(ctl.set_mode(CaptureMode::Suppress).is_err());
        assert!(ctl.set_mode(CaptureMode::Observe).is_ok());
        ctl.stop();
        assert!(h.is_stopped());
        // pengirim dijatuhkan: penerima melihat Disconnected
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Disconnected);
    }

    #[test]
    fn full_channel_backlogs_and_pump_resumes() {
        let at = Instant::now();
        let script: Vec<_> = (0..5)
            .map(|i| Captured::Input {
                input: Input::Motion { dx: i, dy: 0 },
                at,
            })
            .collect();
        let (mut src, h) = ScriptedSource::pair(SourceCaps::default(), script);
        let (tx, rx) = sync_channel(2);
        let _ctl = src.start(tx).unwrap();
        assert_eq!(h.backlog(), 3);
        let mut got = Vec::new();
        while got.len() < 5 {
            while let Ok(ev) = rx.try_recv() {
                got.push(ev);
            }
            if h.pump() == 0 && h.backlog() == 0 {
                break;
            }
        }
        while let Ok(ev) = rx.try_recv() {
            got.push(ev);
        }
        assert_eq!(got.len(), 5);
        for (i, ev) in got.iter().enumerate() {
            assert!(
                matches!(ev, Captured::Input { input: Input::Motion { dx, .. }, .. } if *dx == i as i32)
            );
        }
    }

    #[test]
    fn delayed_activation_and_stale_release() {
        let (mut src, h) = ScriptedSource::pair(
            SourceCaps {
                pointer_observe: false,
                barriers: true,
            },
            vec![],
        );
        let (tx, rx) = sync_channel(8);
        let ctl = src.start(tx).unwrap();
        let bar = Barrier {
            id: 7,
            x1: 0,
            y1: 0,
            x2: 0,
            y2: 10,
        };
        h.arm_activation(2, 200, 7, 0, 5);
        h.arm_activation(1, 100, 7, 0, 4);
        // set_barriers(1) memicu hanya rev 1
        ctl.set_barriers(1, &[bar]).unwrap();
        assert_eq!(
            rx.try_recv().unwrap(),
            Captured::Activated {
                rev: 1,
                activation: 100,
                barrier: 7,
                x: 0,
                y: 4
            }
        );
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Empty);
        assert_eq!(h.armed_count(), 1);
        assert_eq!(h.current_activation(), Some(100));
        // tes memicu rev 2 secara manual; aktivasi 100 kini lama
        assert_eq!(h.fire(2), 1);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Captured::Activated {
                activation: 200,
                ..
            }
        ));
        ctl.release(Some(100), Some((0, 4))).unwrap();
        assert_eq!(h.ignored_releases(), [(Some(100), Some((0, 4)))]);
        assert!(h.releases().is_empty());
        assert_eq!(h.current_activation(), Some(200));
        ctl.release(Some(200), None).unwrap();
        assert_eq!(h.releases(), [(Some(200), None)]);
        assert_eq!(h.current_activation(), None);
        assert_eq!(h.barrier_history(), vec![(1, vec![bar])]);
        h.emit(Captured::Stopped(StopReason::Fatal));
        assert_eq!(rx.try_recv().unwrap(), Captured::Stopped(StopReason::Fatal));
    }

    #[test]
    fn start_resets_chord_to_default() {
        let (mut src, h) = ScriptedSource::pair(SourceCaps::default(), Vec::new());
        let (tx, _rx) = sync_channel(4);
        let ctl = src.start(tx).unwrap();
        let c = Chord {
            meta: true,
            key: "KeyQ".into(),
            ..Chord::default()
        };
        ctl.set_chord(&c).unwrap();
        assert_eq!(h.current_chord(), c);
        ctl.stop();
        let (tx, _rx2) = sync_channel(4);
        let _ctl = src.start(tx).unwrap();
        assert_eq!(h.current_chord(), Chord::default());
        assert!(h.chords().is_empty());
    }

    #[test]
    fn chord_in_suppress_drops_to_observe() {
        let (mut src, h) = ScriptedSource::pair(
            SourceCaps::default(),
            vec![Captured::Chord(ChordAction::ReturnLocal)],
        );
        let (tx, rx) = sync_channel(4);
        let ctl = src.start(tx).unwrap();
        // Chord dalam Observe: tidak ada perubahan mode.
        assert_eq!(
            rx.try_recv().unwrap(),
            Captured::Chord(ChordAction::ReturnLocal)
        );
        assert!(h.modes().is_empty());
        ctl.set_mode(CaptureMode::Suppress).unwrap();
        h.emit(Captured::Chord(ChordAction::ReturnLocal));
        assert_eq!(
            rx.try_recv().unwrap(),
            Captured::Chord(ChordAction::ReturnLocal)
        );
        assert_eq!(h.modes(), [CaptureMode::Suppress, CaptureMode::Observe]);
        assert_eq!(h.last_mode(), Some(CaptureMode::Observe));
        // Chord kedua dalam Observe: tidak menambah catatan.
        h.emit(Captured::Chord(ChordAction::ReturnLocal));
        assert_eq!(h.modes().len(), 2);
    }

    #[test]
    fn records_chord_and_watchdog() {
        let (mut src, h) = ScriptedSource::pair(SourceCaps::default(), Vec::new());
        let (tx, _rx) = sync_channel(4);
        let ctl = src.start(tx).unwrap();
        assert_eq!(h.current_chord(), Chord::default());
        let c = Chord {
            meta: true,
            key: "KeyQ".into(),
            ..Chord::default()
        };
        ctl.set_chord(&c).unwrap();
        let bad = Chord {
            key: "Nope".into(),
            ..Chord::default()
        };
        assert_eq!(
            ctl.set_chord(&bad).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(h.chords(), std::slice::from_ref(&c));
        assert_eq!(h.current_chord(), c);
        ctl.set_watchdog(Some(Duration::from_secs(20))).unwrap();
        ctl.set_watchdog(None).unwrap();
        assert_eq!(h.watchdogs(), [Some(Duration::from_secs(20)), None]);
        ctl.park_cursor(3, 4).unwrap();
        h.reject_park(true);
        assert!(ctl.park_cursor(5, 6).is_err());
        assert_eq!(h.parks(), [(3, 4)]);
        h.reject_release(true);
        assert!(ctl.release(None, None).is_err());
        h.reject_release(false);
        ctl.release(None, None).unwrap();
        ctl.set_hide_cursor(true);
        ctl.set_hide_cursor(false);
        assert_eq!(h.hide_cursor_calls(), [true, false]);
    }
}
