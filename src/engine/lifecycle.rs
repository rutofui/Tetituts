//! Koordinasi izin mulai ulang, pemasangan pembaruan, dan penghentian pekerja.

use super::*;

/// Batas menunggu thread pembantu saat berhenti.
const JOIN_BUDGET: Duration = Duration::from_secs(2);

/// Each restart or update attempt has a distinct epoch. A fence blocks new
/// work immediately, but is usable only after the control thread acknowledges it.
#[derive(Default)]
pub(super) struct Lifecycle {
    epoch: u64,
    fence: Option<Fence>,
}

struct Fence {
    waiting: Option<PendingFence>,
    deferred_monitors: bool,
}

struct PendingFence {
    until: Instant,
    ack: Receiver<(u64, bool)>,
    reply: api::ReplyTx,
}

impl Lifecycle {
    pub(super) fn fenced(&self) -> bool {
        self.fence.is_some()
    }

    pub(super) fn waiting(&self) -> bool {
        self.fence.as_ref().is_some_and(|f| f.waiting.is_some())
    }

    pub(super) fn permits(&self, epoch: u64) -> bool {
        self.epoch == epoch && self.fence.as_ref().is_some_and(|f| f.waiting.is_none())
    }

    pub(super) fn defer_monitors(&mut self) {
        if let Some(fence) = &mut self.fence {
            fence.deferred_monitors = true;
        }
    }

    fn poll(&mut self, now: Instant) -> Option<(api::ReplyTx, bool)> {
        let fence = self.fence.as_mut()?;
        let pending = fence.waiting.as_ref()?;
        let result = pending.ack.try_recv();
        let in_time = now < pending.until;
        if in_time && matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        let granted = in_time && result == Ok((self.epoch, true));
        Some((fence.waiting.take()?.reply, granted))
    }
}

/// Tunggu `h` selesai paling lama sampai `deadline`; setelahnya dilepas (detach).
fn join_until(h: JoinHandle<()>, deadline: Instant) -> bool {
    while !h.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    h.is_finished() && h.join().is_ok()
}

impl Engine {
    fn lifecycle_busy_reason(&self) -> Option<&'static str> {
        let c = &self.core;
        if c.source_recovering {
            Some("Local input release is still unconfirmed. Wait for capture to recover before continuing.")
        } else if !c.shared_incoming.is_empty() {
            Some("Another device is following this pointer. Turn off “Share one pointer across devices” in Settings before continuing.")
        } else if c
            .holder
            .is_some_and(|id| id != c.id && self.is_shared_peer(id))
        {
            Some("This computer is following another device’s pointer. Turn off “Share one pointer across devices” in Settings before continuing.")
        } else if c.focus != FocusView::Local
            || c.incoming.is_some()
            || !c.outgoing.is_empty()
            || c.broadcast.is_some()
        {
            Some("End the device control or broadcast session before continuing.")
        } else if c.pairing.lifecycle_busy()
            || c.peers.values().any(|p| p.pending_deadline.is_some())
        {
            Some("Finish pairing or close the pairing window before continuing.")
        } else if c.drags.busy(self.now()) {
            Some("Finish or cancel the file drag before continuing.")
        } else if self.hooks.lifecycle_busy() || !c.hook_workers.is_empty() {
            Some("Finish or cancel pending transfers in Sharing and wait for background work to finish.")
        } else if c.shutting_down {
            Some("The application is shutting down.")
        } else {
            None
        }
    }

    pub(super) fn acquire_lifecycle(&mut self, reply: api::ReplyTx) {
        // Once every producer finished, drain its final messages before testing idle.
        self.core.hook_workers.retain(|h| !h.is_finished());
        self.drain_jobs();
        if let Some(reason) = self.lifecycle_busy_reason().or(self
            .lifecycle
            .fenced()
            .then_some("Restart or installation is in progress."))
        {
            let _ = reply.send(Err(engine_err("sesi_aktif", reason)));
            return;
        }
        self.lifecycle.epoch += 1;
        let until = Instant::now() + Duration::from_secs(2);
        let (ack, rx) = mpsc::channel();
        self.ctl_cmd(CtlCmd::Fence {
            epoch: self.lifecycle.epoch,
            until,
            ack,
        });
        self.lifecycle.fence = Some(Fence {
            waiting: Some(PendingFence {
                until,
                ack: rx,
                reply,
            }),
            deferred_monitors: false,
        });
    }

    pub(super) fn poll_fence(&mut self) {
        let Some((reply, granted)) = self.lifecycle.poll(Instant::now()) else {
            return;
        };
        let reason = self.lifecycle_busy_reason();
        if granted && reason.is_none() {
            if reply.send(Ok(Reply::LifecyclePermit {
                epoch: self.lifecycle.epoch,
            })) {
                return;
            }
        } else {
            let _ = reply.send(Err(engine_err(
                "sesi_aktif",
                reason.unwrap_or(
                    "Device control is busy or the engine did not confirm idle in time.",
                ),
            )));
        }
        // Dropping a timed-out caller must also restore admission.
        self.unfence();
    }

    pub(super) fn unfence(&mut self) {
        let Some(fence) = self.lifecycle.fence.take() else {
            return;
        };
        self.ctl_cmd(CtlCmd::Unfence(self.lifecycle.epoch));
        if fence.deferred_monitors {
            self.handle_os(OsEvent::MonitorsChanged);
        }
    }

    /// Berhenti rapi: pairing, sesi (`Bye { Shutdown }`), jaringan, thread kendali,
    /// power guard; thread pump di-join dengan batas waktu.
    pub(super) fn finish(&mut self) -> bool {
        self.hooks.shutdown();
        self.core.pairing.shutdown();
        self.core.gate.close();
        let live: Vec<DeviceId> = self
            .core
            .peers
            .iter()
            .filter(|(_, e)| e.live.is_some())
            .map(|(id, _)| *id)
            .collect();
        let mut pumps = Vec::new();
        for id in live {
            pumps.extend(self.end_session(id, Some(ByeReason::Shutdown), CloseWhy::Local));
        }
        self.core.net.shutdown();
        let mut clean = self.core.ctl.shutdown();
        self.core.power_guard = None;
        let deadline = Instant::now() + JOIN_BUDGET;
        for h in pumps.into_iter().chain(self.core.hook_workers.drain(..)) {
            clean &= join_until(h, deadline);
        }
        clean
    }
}
