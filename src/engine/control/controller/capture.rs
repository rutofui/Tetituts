//! Input source lifecycle, captured events and recovery after a failed release.

use super::*;
use crate::engine::diagnostics::Event;
use crate::router::HeldProbe;

/// Antrean `SyncSender<Captured>` yang diberikan ke `InputSource::start`.
const CAPTURE_QUEUE: usize = 1024;
/// Batas atas item `Captured` yang belum diproses di kanal `CtlIn` sebelum jembatan menahan baca
/// (menjaga backpressure `CAPTURE_QUEUE` dan `ForceLocal(Overflow)` tanpa memblokir `CtlCmd`).
const CAPTURE_PENDING_CAP: usize = 256;
/// Selang pengecekan bendera henti jembatan capture.
const BRIDGE_POLL: Duration = Duration::from_millis(100);

/// Jembatan `Captured` -> `CtlIn::Captured` sampai `stop`, `Stopped`, atau kanal putus.
pub(in crate::engine::control) fn bridge(
    rx: &Receiver<Captured>,
    stop: &AtomicBool,
    me: &Sender<CtlIn>,
    gen: u64,
    pending: &AtomicUsize,
) {
    loop {
        while pending.load(Ordering::Acquire) >= CAPTURE_PENDING_CAP {
            if stop.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        match rx.recv_timeout(BRIDGE_POLL) {
            Ok(c) => {
                let last = matches!(c, Captured::Stopped(_));
                if stop.load(Ordering::Acquire) {
                    return;
                }
                pending.fetch_add(1, Ordering::AcqRel);
                if me.send(CtlIn::Captured { gen, item: c }).is_err() {
                    pending.fetch_sub(1, Ordering::AcqRel);
                    return;
                }
                if last {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                // Sumber mati tanpa `Stopped` (utas capture panik) dan bukan karena kita:
                // perlakukan sebagai Fatal agar router kembali Local dan sumber dimulai ulang.
                if !stop.load(Ordering::Acquire) {
                    pending.fetch_add(1, Ordering::AcqRel);
                    if me
                        .send(CtlIn::Captured {
                            gen,
                            item: Captured::Stopped(StopReason::Fatal),
                        })
                        .is_err()
                    {
                        pending.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                return;
            }
        }
    }
}

/// Pembaca "tuts tertahan" saat sumber belum/tidak hidup: tidak pernah menahan.
struct NoHeld;

impl HeldProbe for NoHeld {
    fn any_held(&self) -> io::Result<bool> {
        Ok(false)
    }
}

pub(super) fn probe(capture: &Option<Box<dyn CaptureControl>>) -> &dyn HeldProbe {
    match capture {
        Some(c) => c,
        None => &NoHeld,
    }
}

#[derive(Clone, Copy)]
pub(super) enum RestoreCapture {
    Release {
        activation: Option<u64>,
        at: Option<(i32, i32)>,
    },
    Observe,
}

impl RestoreCapture {
    fn run(self, cap: &dyn CaptureControl) -> io::Result<()> {
        match self {
            Self::Release { activation, at } => cap.release(activation, at),
            Self::Observe => cap.set_mode(CaptureMode::Observe),
        }
    }
}

pub(super) struct CaptureRecovery {
    action: RestoreCapture,
    retries: u8,
    // None after retiring the failed source. Only a new Observe ACK can unblock it.
    pub(super) next: Option<Instant>,
}

impl Ctl {
    pub(super) fn control_blocked(&self) -> bool {
        self.locked || self.recovery.is_some()
    }

    fn confirm_release(&mut self) {
        if self.recovery.take().is_some() {
            self.ev.ctl(CtlEvent::Source(SourceState::Recovered));
        }
    }

    pub(super) fn restore_capture(&mut self, action: RestoreCapture, now: Instant) {
        let Some(cap) = self.capture.as_deref() else {
            return;
        };
        // Releasing an obsolete barrier activation is a successful no-op.
        // Only an explicit Observe ACK can resolve that ambiguity on retry.
        let activation_only = matches!(
            action,
            RestoreCapture::Release {
                activation: Some(_),
                ..
            }
        );
        if action.run(cap).is_ok() {
            if !activation_only {
                self.confirm_release();
            }
        } else if self.recovery.is_none() {
            self.recovery = Some(CaptureRecovery {
                action: if activation_only {
                    RestoreCapture::Observe
                } else {
                    action
                },
                retries: CAPTURE_RELEASE_RETRIES,
                next: Some(now + RELEASE_RETRY),
            });
            self.ev.ctl(CtlEvent::Source(SourceState::Recovering));
        }
    }

    pub(super) fn retry_release(&mut self, now: Instant, q: &mut VecDeque<RouterIn>) {
        let Some(recovery) = &mut self.recovery else {
            return;
        };
        let Some(cap) = self.capture.as_deref() else {
            recovery.next = None;
            return;
        };
        if recovery.action.run(cap).is_ok() {
            self.confirm_release();
            return;
        }
        recovery.retries -= 1;
        if recovery.retries > 0 {
            recovery.next = Some(now + RELEASE_RETRY);
            return;
        }
        // A hung adapter must not keep suppressing input while we wait for a
        // user action. Retire its bridge and require Observe on the new source.
        recovery.next = None;
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            cap.stop();
        }
        q.push_back(RouterIn::Captured(Captured::Stopped(StopReason::Fatal)));
        if self.want_source {
            self.start_source();
        }
    }

    pub(super) fn poll_source(&mut self) {
        if self.source_caps != SourceCaps::default() {
            return;
        }
        // Never wait on a start worker that owns the portal consent dialog.
        let Ok(source) = self.source.try_lock() else {
            return;
        };
        let caps = source.caps();
        if caps.barriers && !caps.pointer_observe {
            self.router.enable_barriers();
            self.source_caps = caps;
            self.ev.ctl(CtlEvent::SourceCaps(caps));
        }
    }

    pub(super) fn set_controller(&mut self, on: bool, q: &mut VecDeque<RouterIn>) {
        if on {
            self.want_source = true;
            if self.capture.is_none() && !self.starting {
                self.start_source();
            }
            return;
        }
        self.want_source = false;
        // A backend can still be waiting for permission without a control.
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            // Sumber dianggap mati bagi router: kembali lokal tanpa memanggil `cap`.
            q.push_back(RouterIn::Captured(Captured::Stopped(StopReason::Fatal)));
            cap.stop();
        }
        if !self.starting {
            self.source_off();
        }
    }

    /// Disabling capture is also a safe exit from recovery. The native
    /// control has stopped, and no pending start or bridge may outlive it.
    fn source_off(&mut self) {
        debug_assert!(!self.want_source && !self.starting && self.capture.is_none());
        if self.recovery.is_some() {
            for worker in self.source_workers.drain(..) {
                let _ = worker.join();
            }
            self.confirm_release();
        }
        self.ev.ctl(CtlEvent::Source(SourceState::Off));
    }

    pub(super) fn stop_bridge(&mut self) {
        if let Some(flag) = self.bridge_stop.take() {
            flag.store(true, Ordering::Release);
        }
    }

    /// `InputSource::start` boleh memblokir (dialog izin): jalankan di pekerja
    /// yang juga menjadi jembatan `Captured` -> `CtlIn::Captured`.
    pub(super) fn start_source(&mut self) {
        self.starting = true;
        self.source_gen = self.source_gen.wrapping_add(1).max(1);
        let gen = self.source_gen;
        let stop = Arc::new(AtomicBool::new(false));
        self.bridge_stop = Some(stop.clone());
        let source = self.source.clone();
        let me = self.me.clone();
        let pending = self.captured_pending.clone();
        let spawned = std::thread::Builder::new()
            .name("tetituts-src".into())
            .spawn(move || {
                let (tx, rx) = mpsc::sync_channel::<Captured>(CAPTURE_QUEUE);
                let started = lock(&source).start_cancellable(tx, stop.clone());
                drop(source);
                match started {
                    Ok(cap) if stop.load(Ordering::Acquire) => {
                        cap.stop();
                        let _ = me.send(CtlIn::SourceReady {
                            gen,
                            res: Err(io::ErrorKind::Interrupted.into()),
                        });
                    }
                    Ok(cap) => match me.send(CtlIn::SourceReady { gen, res: Ok(cap) }) {
                        Ok(()) => bridge(&rx, &stop, &me, gen, &pending),
                        Err(mpsc::SendError(CtlIn::SourceReady { res: Ok(cap), .. })) => cap.stop(),
                        Err(_) => unreachable!("only a successful capture start was sent"),
                    },
                    Err(e) => {
                        let _ = me.send(CtlIn::SourceReady { gen, res: Err(e) });
                    }
                }
            });
        self.source_workers.retain(|worker| !worker.is_finished());
        match spawned {
            Ok(worker) => self.source_workers.push(worker),
            Err(e) => {
                self.starting = false;
                self.stop_bridge();
                self.ev
                    .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
            }
        }
    }

    pub(super) fn on_source_ready(&mut self, gen: u64, r: io::Result<Box<dyn CaptureControl>>) {
        if gen != self.source_gen {
            if let Ok(cap) = r {
                cap.stop();
            }
            return;
        }
        self.starting = false;
        self.poll_source();
        if !self.want_source || self.bridge_stop.is_none() {
            // A new enable may have arrived before the old dialog closed.
            // Always discard its result and use a fresh consent attempt.
            self.stop_bridge();
            if let Ok(cap) = r {
                cap.stop();
            }
            if self.want_source {
                self.start_source();
            } else {
                self.source_off();
            }
            return;
        }
        match r {
            Ok(cap) => {
                if self.recovery.is_some() {
                    if let Err(e) = cap.set_mode(CaptureMode::Observe) {
                        self.stop_bridge();
                        cap.stop();
                        self.ev
                            .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
                        return;
                    }
                    self.confirm_release();
                }
                // Galat di sini tidak fatal: sumber memakai chord/watchdog bawaannya.
                let _ = cap.set_chord(&self.chord);
                cap.set_hide_cursor(self.shared);
                let _ = cap.set_watchdog(self.watchdog);
                self.capture = Some(cap);
                self.ev
                    .ctl(CtlEvent::Source(SourceState::Started(self.source_caps)));
            }
            Err(e) => {
                self.stop_bridge();
                self.ev
                    .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
            }
        }
    }

    pub(super) fn on_captured(
        &mut self,
        gen: u64,
        c: Captured,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        // Sisa kiriman jembatan lama setelah sumber dimatikan/mati/diganti.
        if gen != self.source_gen || self.capture.is_none() {
            return;
        }
        if let Captured::Input { at, .. } | Captured::Pointer { at, .. } = c {
            if self.resumed_at.is_some_and(|start| at < start) {
                return;
            }
        }
        if self.control_blocked() {
            match c {
                // Keep the router's pre-lock held-key bookkeeping current.
                Captured::Input {
                    input: Input::Up(_),
                    ..
                } => {}
                Captured::Input { .. } | Captured::Pointer { .. } => return,
                Captured::Activated { activation, .. } => {
                    // A barrier can already be holding the local pointer. Never
                    // let the router defer this handoff until after unlock.
                    self.restore_capture(
                        RestoreCapture::Release {
                            activation: Some(activation),
                            at: None,
                        },
                        now,
                    );
                    return;
                }
                _ => {}
            }
        }
        match &c {
            Captured::Input { input, at } => {
                self.inputs += 1;
                #[cfg(feature = "dev-hooks")]
                if let Some(log) = &self.latency {
                    log.record_v2(
                        None,
                        "capture",
                        self.inputs,
                        (self.inputs, self.inputs, 1),
                        at.elapsed(),
                    );
                }
                lat(&self.latency, None, LatencyEvent::InputIn, self.inputs);
                if let (true, Input::Motion { dx, dy }) = (self.shared, *input) {
                    // C1: hanya gerakan fisik dari jembatan capture yang boleh
                    // mengklaim (bukan `Pointer`, bukan umpan `Injected`).
                    let idle = self.router.is_local()
                        && self.router.capture_mode() == CaptureMode::Observe;
                    let acts = self.belief.on_physical_motion(dx, dy, *at, idle);
                    self.act(acts, q);
                }
            }
            Captured::ForceLocal(reason) => self.ev.diagnostics.record(Event::ForceLocal(*reason)),
            Captured::Chord(_) => {
                self.ev.diagnostics.record(Event::Shortcut);
                // C2: chord darurat selagi fokus bukan lokal.
                self.claim_after |= self.router.focus() != FocusView::Local;
            }
            Captured::Stopped(why) => {
                // Bendera jembatan dulu: `cap.stop()` menjatuhkan pengirim.
                self.stop_bridge();
                if let Some(cap) = self.capture.take() {
                    cap.stop();
                }
                self.ev.ctl(CtlEvent::Source(SourceState::Stopped(*why)));
                if *why != StopReason::PermissionLost && self.recovery.is_some() && self.want_source
                {
                    self.start_source();
                }
            }
            _ => {}
        }
        q.push_back(RouterIn::Captured(c));
    }

    pub(super) fn set_capture(&mut self, mode: CaptureMode) -> io::Result<()> {
        let n = u64::from(mode == CaptureMode::Suppress);
        lat(&self.latency, None, LatencyEvent::CaptureMode, n);
        self.capture
            .as_ref()
            .ok_or_else(|| io::Error::other("capture stopped"))?
            .set_mode(mode)
            .inspect(|_| self.ev.diagnostics.record(Event::Mode(mode)))
            .inspect_err(|e| self.ev.diagnostics.record(Event::Error(e.kind())))
    }
}
