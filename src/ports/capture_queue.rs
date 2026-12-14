//! Antrean nonblokir untuk callback capture. Adaptor mengatur ambang overflow,
//! pemulihan input lokal dan pelaporan kegagalan OS.

use super::Captured;
use crate::lease::Input;
use std::collections::VecDeque;
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

/// Gerakan satu mode yang belum bisa masuk kanal. Timestamp terakhir hanya
/// berlaku dalam kelompok ini, tidak pernah melintasi transisi mode.
struct Samples {
    motion: (i32, i32),
    scroll: (i32, i32),
    pointer: Option<(i32, i32)>,
    at: Instant,
}

impl Samples {
    fn pending(&self) -> bool {
        self.motion != (0, 0) || self.scroll != (0, 0) || self.pointer.is_some()
    }

    /// Kosongkan hanya sampel yang diterima tujuan, dalam urutan tetap.
    fn drain_to(&mut self, mut send: impl FnMut(Captured) -> bool) {
        let at = self.at;
        if self.motion != (0, 0) {
            let (dx, dy) = self.motion;
            if !send(Captured::Input {
                input: Input::Motion { dx, dy },
                at,
            }) {
                return;
            }
            self.motion = (0, 0);
        }
        if self.scroll != (0, 0) {
            let (dx, dy) = self.scroll;
            if !send(Captured::Input {
                input: Input::Scroll { dx, dy },
                at,
            }) {
                return;
            }
            self.scroll = (0, 0);
        }
        if let Some((x, y)) = self.pointer {
            if send(Captured::Pointer { x, y, at }) {
                self.pointer = None;
            }
        }
    }
}

/// Pengirim untuk [`super::InputSource`]. Panggil [`Self::mode_boundary`] setiap
/// berganti mode dan [`Self::flush`] berkala meskipun tidak ada input baru.
pub struct CaptureQueue {
    tx: SyncSender<Captured>,
    backlog: VecDeque<Captured>,
    samples: Samples,
    disconnected: bool,
    stalled_since: Option<Instant>,
    backlog_limit: usize,
    dropped: u64,
}

impl CaptureQueue {
    pub fn new(tx: SyncSender<Captured>, now: Instant) -> Self {
        Self {
            tx,
            backlog: VecDeque::new(),
            samples: Samples {
                motion: (0, 0),
                scroll: (0, 0),
                pointer: None,
                at: now,
            },
            disconnected: false,
            stalled_since: None,
            backlog_limit: usize::MAX,
            dropped: 0,
        }
    }

    /// Batas darurat X11 untuk menerima event esensial saat engine tidak
    /// menguras antrean sama sekali. Adaptor lain mempertahankan semua event.
    pub fn with_backlog_limit(mut self, max: usize) -> Self {
        self.backlog_limit = max.max(1);
        self
    }

    pub fn pending(&self) -> bool {
        !self.backlog.is_empty() || self.samples.pending()
    }

    pub fn backlog_len(&self) -> usize {
        self.backlog.len()
    }

    pub fn is_disconnected(&self) -> bool {
        self.disconnected
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn stalled_for(&self, now: Instant) -> Option<Duration> {
        self.stalled_since
            .map(|since| now.saturating_duration_since(since))
    }

    pub fn input(&mut self, input: Input, at: Instant) {
        self.push(Captured::Input { input, at }, at);
    }

    pub fn pointer(&mut self, x: i32, y: i32, at: Instant) {
        self.push(Captured::Pointer { x, y, at }, at);
    }

    /// Gabungkan hanya gerak, scroll, dan posisi. Simpan urutan terhadap
    /// semua event lain termasuk Up, chord, ForceLocal dan Stopped.
    pub fn push(&mut self, event: Captured, now: Instant) {
        let samples = &mut self.samples;
        match event {
            Captured::Input {
                input: Input::Motion { dx, dy },
                at,
            } => {
                samples.motion.0 = samples.motion.0.saturating_add(dx);
                samples.motion.1 = samples.motion.1.saturating_add(dy);
                samples.at = at;
            }
            Captured::Input {
                input: Input::Scroll { dx, dy },
                at,
            } => {
                samples.scroll.0 = samples.scroll.0.saturating_add(dx);
                samples.scroll.1 = samples.scroll.1.saturating_add(dy);
                samples.at = at;
            }
            Captured::Pointer { x, y, at } => {
                samples.pointer = Some((x, y));
                samples.at = at;
            }
            _ => {
                self.spill();
                if self.backlog.len() >= self.backlog_limit {
                    self.dropped += 1;
                    if let Some(i) = self.backlog.iter().position(|e| {
                        matches!(
                            e,
                            Captured::Pointer { .. }
                                | Captured::Input {
                                    input: Input::Motion { .. } | Input::Scroll { .. },
                                    ..
                                }
                        )
                    }) {
                        self.backlog.remove(i);
                    } else if matches!(
                        event,
                        Captured::Chord(_) | Captured::ForceLocal(_) | Captured::Stopped(_)
                    ) {
                        self.backlog.pop_front();
                    } else {
                        // Losing a discrete input makes further forwarding unsafe.
                        if !self.backlog.iter().any(|e| {
                            matches!(
                                e,
                                Captured::ForceLocal(_) | Captured::Chord(_) | Captured::Stopped(_)
                            )
                        }) {
                            self.backlog.clear();
                            self.backlog
                                .push_back(Captured::ForceLocal(super::ForceReason::Overflow));
                        }
                        self.flush(now);
                        return;
                    }
                }
                self.backlog.push_back(event);
            }
        }
        self.flush(now);
    }

    /// Pisahkan sampel mode lama tanpa menunggu ruang di kanal engine.
    pub fn mode_boundary(&mut self) {
        self.spill();
    }

    fn spill(&mut self) {
        self.samples.drain_to(|event| {
            if self.backlog.len() < self.backlog_limit {
                self.backlog.push_back(event);
            } else {
                self.dropped += 1;
            }
            true
        });
    }

    /// Gunakan waktu dari adaptor agar watchdog dan antrean memakai jam yang sama.
    pub fn flush(&mut self, now: Instant) {
        self.drain();
        if self.pending() && !self.disconnected {
            self.stalled_since.get_or_insert(now);
        } else {
            self.stalled_since = None;
        }
    }

    fn drain(&mut self) {
        let mut send = |event| match self.tx.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => {
                self.disconnected = true;
                false
            }
        };
        while let Some(front) = self.backlog.front().copied() {
            if !send(front) {
                return;
            }
            self.backlog.pop_front();
        }
        self.samples.drain_to(send);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{ChordAction, StopReason};
    use std::sync::mpsc::sync_channel;

    #[test]
    fn full_queue_preserves_motion_scroll_and_position_across_modes() {
        let (tx, rx) = sync_channel(1);
        let t = Instant::now();
        let remote = t + Duration::from_millis(1);
        let mut queue = CaptureQueue::new(tx, t);
        let chord = Captured::Chord(ChordAction::ReturnLocal);
        queue.push(chord, t);
        queue.input(
            Input::Motion {
                dx: i32::MAX,
                dy: 0,
            },
            t,
        );
        queue.input(Input::Motion { dx: 2, dy: 1 }, t);
        queue.input(Input::Scroll { dx: 0, dy: -2 }, t);
        queue.pointer(10, 20, t);
        queue.pointer(11, 21, t);
        queue.mode_boundary();
        queue.input(Input::Motion { dx: -1, dy: 0 }, remote);
        queue.input(Input::Scroll { dx: 0, dy: 3 }, remote);
        let stopped = Captured::Stopped(StopReason::Fatal);
        queue.push(stopped, remote);
        let input = |input, at| Captured::Input { input, at };
        for event in [
            chord,
            input(
                Input::Motion {
                    dx: i32::MAX,
                    dy: 1,
                },
                t,
            ),
            input(Input::Scroll { dx: 0, dy: -2 }, t),
            Captured::Pointer {
                x: 11,
                y: 21,
                at: t,
            },
            input(Input::Motion { dx: -1, dy: 0 }, remote),
            input(Input::Scroll { dx: 0, dy: 3 }, remote),
            stopped,
        ] {
            assert_eq!(rx.try_recv().unwrap(), event);
            queue.flush(remote);
        }
        assert!(!queue.pending());
        assert_eq!(queue.stalled_for(remote), None);
    }

    #[test]
    fn only_explicit_backlog_limit_drops_essential_events() {
        let (tx, _rx) = sync_channel(1);
        let t = Instant::now();
        let mut queue = CaptureQueue::new(tx, t).with_backlog_limit(2);
        for _ in 0..4 {
            queue.push(Captured::Chord(ChordAction::ReturnLocal), t);
        }
        assert_eq!(queue.backlog_len(), 2);
        assert_eq!(queue.dropped(), 1);
    }
}
