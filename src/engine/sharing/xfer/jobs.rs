//! Apply worker results after checking the session and transfer attempt.

use super::{Bridge, Kind, XferPart, VERIFIED_TIMEOUT};
use crate::engine::api::{EngineEvent, HookCtx};
use crate::proto::{DeviceId, OfferId, Purpose};
use crate::transfer_manifest::{is_source_changed, SourceSet, ValidatedManifest};
use crate::transfer_mgr::{DataFailure, FileLimitError, ManifestOutcome, SetupError};
use crate::transfer_storage::{PublishOutcome, Receiver};
use crate::transport::Connection;
use std::any::Any;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Only ordinary file transfers may expose the saved folder in a view.
pub(super) enum ReceiveDir {
    Clipboard(PathBuf),
    Files(PathBuf),
}

/// A worker result, sent to `on_job` as `Box<dyn Any + Send>`. Each one identifies the offer
/// and session generation it belongs to. Results of a data attempt also carry `attempt`.
pub(super) enum Job {
    Manifest {
        offer: OfferId,
        gen: u64,
        res: io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)>,
    },
    Preparing {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        prepared: u32,
    },
    ReceiverReady {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<(Receiver, ReceiveDir)>,
    },
    Dialed {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<Connection>,
    },
    Bound {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        res: io::Result<Connection>,
    },
    Progress {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        done: u64,
    },
    Sent {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<()>,
    },
    Received {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        receiver: Receiver,
        res: io::Result<()>,
    },
    Relayed {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<u64>,
    },
    Published {
        cancel: Arc<AtomicBool>,
        generation: u64,
        attempt: u64,
        offer: OfferId,
        peer: DeviceId,
        receiver: Receiver,
        res: io::Result<Vec<(u32, PublishOutcome)>>,
    },
}

fn out_of_space(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

fn classify_send(e: &io::Error) -> DataFailure {
    if is_source_changed(e) {
        return DataFailure::SourceChanged;
    }
    match e.kind() {
        // `InvalidInput` (EINVAL) is deliberately NOT fatal. macOS returns it for a socket
        // already closed by the peer or a successor, which is a recoverable disconnect.
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => {
            DataFailure::Fatal("io".into())
        }
        _ => DataFailure::Disconnected,
    }
}

pub(super) fn classify_receive(e: &io::Error) -> DataFailure {
    if e.kind() == io::ErrorKind::InvalidData && e.to_string().contains("SHA-256") {
        return DataFailure::VerifyFailed;
    }
    if out_of_space(e) {
        return DataFailure::Fatal("no_space".into());
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied
        | io::ErrorKind::FileTooLarge
        | io::ErrorKind::ReadOnlyFilesystem => DataFailure::Fatal("io".into()),
        _ => DataFailure::Disconnected,
    }
}

/// The session and attempt a worker was started for. Results can arrive after either changed.
#[derive(Clone, Copy)]
struct Origin {
    offer: OfferId,
    peer: DeviceId,
    gen: u64,
    attempt: u64,
}

impl XferPart {
    /// Whether the control session with `peer` is still alive in generation `gen`.
    pub(super) fn session_ok(cx: &HookCtx<'_>, peer: DeviceId, gen: u64) -> bool {
        cx.binding(peer)
            .is_some_and(|b| b.is_alive() && b.generation() == gen)
    }

    /// B-1: the attempt's worker ran to completion and no data connection is pending.
    /// The `DATA_WAIT` watchdog only covers attempts that have not started running.
    fn mark_finished(&mut self, offer: OfferId) {
        if let Some(r) = self.run.get_mut(&offer) {
            r.finished = true;
        }
    }

    // A late send or relay result must never clear the next attempt's worker.
    // Receivers instead return the same staged files to a pending resume.
    fn release_outgoing_worker(&mut self, offer: OfferId, attempt: u64) {
        if let Some(run) = self.run.get_mut(&offer) {
            if run.start.as_ref().is_some_and(|s| s.attempt == attempt) {
                run.worker = false;
            }
        }
    }

    /// Whether `from` is still the offer's current attempt on a live session.
    fn fresh(&self, cx: &HookCtx<'_>, from: Origin) -> bool {
        self.meta
            .get(&from.offer)
            .is_some_and(|m| m.involves(from.peer))
            && self
                .run
                .get(&from.offer)
                .and_then(|r| r.start.as_ref())
                .is_some_and(|s| s.attempt == from.attempt)
            && Self::session_ok(cx, from.peer, from.gen)
    }

    /// Returns `Err(job)` when it is not a transfer job.
    pub fn on_job(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: Box<dyn Any + Send>,
    ) -> Result<(), Box<dyn Any + Send>> {
        let origin = |offer, peer, gen, attempt| Origin {
            offer,
            peer,
            gen,
            attempt,
        };
        match *job.downcast::<Job>()? {
            Job::Manifest { offer, gen, res } => self.on_manifest(cx, offer, gen, res),
            Job::Preparing {
                offer,
                peer,
                gen,
                attempt,
                prepared,
            } => {
                if self.fresh(cx, origin(offer, peer, gen, attempt)) {
                    let eff = self
                        .mgr
                        .receiver_preparing(cx.now(), offer, attempt, prepared);
                    self.run(cx, eff);
                }
            }
            Job::ReceiverReady {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => self.on_receiver_ready(cx, origin(offer, peer, gen, attempt), res),
            Job::Dialed {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => self.on_dialed(cx, origin(offer, peer, gen, attempt), res),
            Job::Bound {
                offer,
                peer,
                gen,
                res,
            } => self.on_bound(cx, offer, peer, gen, res),
            Job::Progress {
                offer,
                peer,
                gen,
                attempt,
                done,
            } => {
                if self.fresh(cx, origin(offer, peer, gen, attempt)) {
                    let eff = self.mgr.progress(cx.now(), offer, attempt, done);
                    self.run(cx, eff);
                }
            }
            Job::Sent {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => self.on_sent(cx, origin(offer, peer, gen, attempt), res),
            Job::Received {
                offer,
                peer,
                gen,
                attempt,
                receiver,
                res,
            } => self.on_received(cx, origin(offer, peer, gen, attempt), receiver, res),
            Job::Relayed {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => self.on_relayed(cx, origin(offer, peer, gen, attempt), res),
            Job::Published {
                cancel,
                generation,
                attempt,
                offer,
                peer,
                receiver,
                res,
            } => {
                let from = origin(offer, peer, generation, attempt);
                self.on_published(cx, from, cancel, receiver, res);
            }
        }
        Ok(())
    }

    fn on_manifest(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        gen: u64,
        res: io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)>,
    ) {
        let now = cx.now();
        self.workers.remove(&offer);
        while let Some((next, paths, cancel)) = self.manifest_queue.pop_front() {
            if !cancel.load(Ordering::Acquire) {
                self.start_manifest(cx, next, paths, cancel);
                break;
            }
        }
        if self
            .meta
            .get(&offer)
            .is_some_and(|m| m.purpose == Purpose::Clipboard && !Self::session_ok(cx, m.peer, gen))
        {
            return;
        }
        let Some(run) = self
            .run
            .get_mut(&offer)
            .filter(|_| self.meta.contains_key(&offer))
        else {
            self.ev("stale_manifest");
            return;
        };
        let outcome = match res {
            Ok((manifest, hashes, source)) => {
                let skipped = source.skipped().len();
                if skipped > 0 {
                    cx.emit(EngineEvent::Notice {
                        code: "files_skipped",
                        message: format!("Skipped {skipped} symbolic links or special files."),
                    });
                }
                run.manifest = Some(Arc::new(manifest.clone()));
                run.source = Some(Arc::new(source));
                ManifestOutcome::Ready { manifest, hashes }
            }
            Err(e)
                if e.get_ref()
                    .is_some_and(|source| source.is::<FileLimitError>()) =>
            {
                cx.emit(EngineEvent::Notice {
                    code: "file_too_large",
                    message: e.to_string(),
                });
                ManifestOutcome::Failed("file_too_large".into())
            }
            Err(e) if is_source_changed(&e) => ManifestOutcome::SourceChanged,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                self.ev("manifest_cancelled");
                return;
            }
            Err(e) => ManifestOutcome::Failed(match e.kind() {
                io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => {
                    "invalid_manifest".into()
                }
                _ => "io".into(),
            }),
        };
        let eff = self.mgr.manifest_ready(now, offer, outcome);
        self.run(cx, eff);
    }

    fn on_receiver_ready(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: Origin,
        res: io::Result<(Receiver, ReceiveDir)>,
    ) {
        let Origin { offer, attempt, .. } = from;
        if !self.fresh(cx, from) {
            self.ev("stale_receiver");
            if let Ok((r, _)) = res {
                self.dispose(cx, offer, r);
            }
            return;
        }
        match res {
            Ok((receiver, dir)) => {
                let run = self.run.get_mut(&offer).expect("fresh attempt");
                run.receiver = Some(receiver);
                match dir {
                    ReceiveDir::Clipboard(cache) => run.cache_dir = Some(cache),
                    ReceiveDir::Files(saved) => {
                        let meta = self.meta.get_mut(&offer).expect("fresh offer");
                        meta.saved_dir = Some(saved);
                    }
                }
                self.receiver_ready(cx, offer, attempt);
            }
            Err(e) => {
                let err = if out_of_space(&e) {
                    SetupError::NoSpace
                } else {
                    SetupError::Failed("io".into())
                };
                let eff = self.mgr.receiver_ready(cx.now(), offer, attempt, Err(err));
                self.run(cx, eff);
            }
        }
    }

    fn on_dialed(&mut self, cx: &mut HookCtx<'_>, from: Origin, res: io::Result<Connection>) {
        let offer = from.offer;
        // The generation, attempt or offer changed. Dropping `res` closes the connection.
        if !self.fresh(cx, from) {
            self.ev("stale_dialed");
            return;
        }
        let leg = self.meta[&offer].leg(from.peer).unwrap_or(0);
        if let Some(r) = self.run.get_mut(&offer) {
            r.legs[leg].dialing = false;
        }
        match res {
            Ok(conn) => {
                if let Some(r) = self.run.get_mut(&offer) {
                    r.legs[leg].conn = Some(conn);
                }
                self.drive(cx, offer);
            }
            Err(_) => {
                self.ev("dial_err");
                self.fail(cx, offer, from.attempt, DataFailure::Disconnected);
            }
        }
    }

    fn on_bound(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        res: io::Result<Connection>,
    ) {
        // Always decrement, whether the result is a success, a failure or stale (B-2(b)).
        self.binds = self.binds.saturating_sub(1);
        let ok = self.meta.get(&offer).is_some_and(|m| {
            m.involves(peer) && (self.run.contains_key(&offer) || m.kind == Kind::Relay)
        }) && Self::session_ok(cx, peer, gen);
        let (true, Ok(conn)) = (ok, res) else {
            self.ev("stale_bound");
            return;
        };
        self.ev("bound_ok");
        let leg = self.meta[&offer].leg(peer).unwrap_or(0);
        match self.run.get_mut(&offer) {
            Some(run) if run.start.is_some() && run.answered => {
                run.legs[leg].conn = Some(conn);
                self.drive(cx, offer);
            }
            // Bound before the answer or receiver was ready. Park the connection.
            _ => self.park(cx, offer, peer, conn),
        }
    }

    fn on_sent(&mut self, cx: &mut HookCtx<'_>, from: Origin, res: io::Result<()>) {
        let Origin { offer, attempt, .. } = from;
        let live = self.fresh(cx, from);
        self.release_outgoing_worker(offer, attempt);
        match (res, live) {
            (Ok(()), true) => {
                self.mark_finished(offer);
                self.mgr
                    .data_sent(offer, attempt, cx.now() + VERIFIED_TIMEOUT);
                self.ev("sent_ok");
            }
            (Ok(()), false) => self.ev("sent_ok_stale"),
            (Err(_), false) => self.ev("stale_sent"),
            (Err(e), true) if e.kind() == io::ErrorKind::Interrupted => self.ev("send_cancelled"),
            (Err(e), true) => {
                self.ev("sent_err");
                self.fail(cx, offer, attempt, classify_send(&e));
            }
        }
    }

    fn on_received(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: Origin,
        receiver: Receiver,
        res: io::Result<()>,
    ) {
        let Origin { offer, attempt, .. } = from;
        let live = self.fresh(cx, from);
        // Always keep the `Receiver` for a resume. Delete its staging once the offer is gone.
        let Some(run) = self.run.get_mut(&offer) else {
            self.dispose(cx, offer, receiver);
            self.ev("received_orphan");
            return;
        };
        run.receiver = Some(receiver);
        // An offer has one receive worker, which only reports back when it is done. ALWAYS
        // clear the flag, even for a dead session whose result arrives before
        // `StartReceive{resume}`. Clearing it only when `live` left the resume waiting
        // forever for a worker that had already returned, with the transfer stuck in `Offered`.
        run.worker = false;
        if std::mem::take(&mut run.resume_pending) {
            if let Some(current) = run.start.as_ref().map(|s| s.attempt) {
                self.receiver_ready(cx, offer, current);
            }
        }
        if !live {
            self.ev("stale_received");
            return;
        }
        match res {
            Ok(()) => {
                self.mark_finished(offer);
                self.ev("received_ok");
                let eff = self.mgr.receive_complete(cx.now(), offer, attempt);
                self.run(cx, eff);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => self.ev("receive_cancelled"),
            Err(e) => {
                self.ev("received_err");
                let mut failure = classify_receive(&e);
                // A receiver invalidated by a disk error cannot continue. Sending again
                // would only loop until the retry budget runs out.
                let invalidated = self
                    .run
                    .get(&offer)
                    .and_then(|r| r.receiver.as_ref())
                    .is_some_and(|r| r.position().is_none() && !r.is_complete());
                if invalidated && matches!(failure, DataFailure::Disconnected) {
                    failure = DataFailure::Fatal("io".into());
                }
                self.fail(cx, offer, attempt, failure);
            }
        }
    }

    fn on_relayed(&mut self, cx: &mut HookCtx<'_>, from: Origin, res: io::Result<u64>) {
        let Origin { offer, attempt, .. } = from;
        let live = self.fresh(cx, from);
        self.release_outgoing_worker(offer, attempt);
        match (res, live) {
            (Ok(_), true) => {
                self.mark_finished(offer);
                self.mgr
                    .data_sent(offer, attempt, cx.now() + VERIFIED_TIMEOUT);
                self.ev("relayed_ok");
            }
            (Ok(_), false) => self.ev("relayed_ok"),
            (Err(_), false) => self.ev("stale_relayed"),
            (Err(e), true) if e.kind() == io::ErrorKind::Interrupted => {}
            (Err(_), true) => {
                self.ev("relay_err");
                // A broken relay fails cleanly (`relay_broken`) and cannot resume.
                self.fail(cx, offer, attempt, DataFailure::Disconnected);
            }
        }
    }

    fn on_published(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: Origin,
        cancel: Arc<AtomicBool>,
        receiver: Receiver,
        res: io::Result<Vec<(u32, PublishOutcome)>>,
    ) {
        let Origin { offer, peer, .. } = from;
        let now = cx.now();
        let purpose = self.meta.get(&offer).map(|m| m.purpose);
        let known = self
            .cancel_flag(offer)
            .is_some_and(|flag| Arc::ptr_eq(&cancel, &flag))
            && purpose.is_some_and(|purpose| {
                purpose != Purpose::Clipboard
                    || (!cancel.load(Ordering::Acquire) && self.fresh(cx, from))
            });
        if (!known || res.is_err()) && purpose.is_some_and(|p| p != Purpose::Clipboard) {
            self.mgr.interrupted_publication(
                offer,
                &cancel,
                receiver.top_level(),
                receiver.outcomes(),
            );
        }
        let Some(run) = self.run.get_mut(&offer).filter(|_| known) else {
            self.dispose(cx, offer, receiver);
            self.ev("published_orphan");
            return;
        };
        let clipboard = purpose == Some(Purpose::Clipboard);
        // The receiver retains the original names through publication.
        // Only clipboard success needs a list of paths for the OS.
        let clip_entries = (clipboard && res.is_ok()).then(|| receiver.top_level());
        run.saving = None;
        run.receiver = Some(receiver);
        let eff = match res {
            Ok(results) => {
                let clip_failed = if let Some(tops) = clip_entries {
                    let dir = run.cache_dir.clone();
                    self.clip_result(offer, peer, &tops, dir, &results);
                    results.len() != tops.len()
                        || results
                            .iter()
                            .any(|(_, o)| !matches!(o, PublishOutcome::Published { .. }))
                } else {
                    false
                };
                if clip_failed {
                    self.mgr.publish_failed(now, offer, "io".into())
                } else {
                    self.mgr.publish_finished(now, offer, results)
                }
            }
            Err(e) => {
                self.ev("publish_err");
                if clipboard {
                    self.bridges.push(Bridge::Failed { from: peer, offer });
                }
                let why = if out_of_space(&e) {
                    "no_space"
                } else if e.kind() == io::ErrorKind::Unsupported {
                    let message = if clipboard {
                        "The clipboard cache cannot safely save these files. Try sending them from Files instead."
                    } else {
                        "This volume cannot safely save the transfer. Choose a different receive folder and send the files again."
                    };
                    cx.emit(EngineEvent::Notice {
                        code: "files_publish_unsupported",
                        message: message.into(),
                    });
                    "unsafe_volume"
                } else {
                    "io"
                };
                self.mgr.publish_failed(now, offer, why.into())
            }
        };
        self.run(cx, eff);
    }

    /// Report `files_ready` with paths in `Cache` once every clipboard entry is published.
    pub(super) fn clip_result(
        &mut self,
        offer: OfferId,
        from: DeviceId,
        tops: &[(u32, String)],
        dir: Option<PathBuf>,
        results: &[(u32, PublishOutcome)],
    ) {
        let paths = dir
            .filter(|_| !tops.is_empty() && results.len() == tops.len())
            .and_then(|d| {
                tops.iter()
                    .zip(results)
                    .map(|((expected, name), (actual, outcome))| match outcome {
                        PublishOutcome::Published { renamed } if expected == actual => {
                            Some(d.join(renamed.as_ref().unwrap_or(name)))
                        }
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
            });
        if let Some(paths) = paths {
            self.bridges.push(Bridge::Ready { from, offer, paths });
            self.cache_owners.insert(offer, from);
            self.published_cache.push(offer);
        } else {
            self.bridges.push(Bridge::Failed { from, offer });
        }
    }
}
