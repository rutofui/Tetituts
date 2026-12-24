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

/// Hasil pekerja (`Box<dyn Any + Send>` di `on_job`). Semua membawa (offer, peer,
/// generasi); yang terkait percobaan juga `attempt`.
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

fn classify_send(e: &io::Error) -> DataFailure {
    if is_source_changed(e) {
        return DataFailure::SourceChanged;
    }
    match e.kind() {
        // `InvalidInput` (EINVAL) sengaja TIDAK fatal: macOS mengembalikannya untuk
        // soket yang sudah ditutup lawan/penerus, yaitu putus yang dapat dipulihkan.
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
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            DataFailure::Fatal("no_space".into())
        }
        io::ErrorKind::PermissionDenied
        | io::ErrorKind::FileTooLarge
        | io::ErrorKind::ReadOnlyFilesystem => DataFailure::Fatal("io".into()),
        _ => DataFailure::Disconnected,
    }
}

impl XferPart {
    /// Sesi kendali `peer` masih hidup dengan generasi `gen`.
    pub(super) fn session_ok(cx: &HookCtx<'_>, peer: DeviceId, gen: u64) -> bool {
        cx.binding(peer)
            .is_some_and(|b| b.is_alive() && b.generation() == gen)
    }

    /// B-1: pekerja percobaan berjalan tuntas; tidak ada lagi koneksi data yang
    /// ditunggu (pengawas `DATA_WAIT` hanya untuk percobaan yang belum berjalan).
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

    /// Percobaan `attempt` masih yang berlaku untuk `offer` dan sesi `peer`/`gen` hidup.
    fn fresh(
        &self,
        cx: &HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
    ) -> bool {
        self.meta.get(&offer).is_some_and(|m| m.involves(peer))
            && self
                .run
                .get(&offer)
                .and_then(|r| r.start.as_ref())
                .is_some_and(|s| s.attempt == attempt)
            && Self::session_ok(cx, peer, gen)
    }

    /// `Err(job)` bila bukan job transfer.
    pub fn on_job(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: Box<dyn Any + Send>,
    ) -> Result<(), Box<dyn Any + Send>> {
        let job = *job.downcast::<Job>()?;
        let now = cx.now();
        match job {
            Job::Manifest { offer, gen, res } => {
                self.workers.remove(&offer);
                while let Some((next, paths, cancel)) = self.manifest_queue.pop_front() {
                    if !cancel.load(Ordering::Acquire) {
                        self.start_manifest(cx, next, paths, cancel);
                        break;
                    }
                }
                if self.meta.get(&offer).is_some_and(|m| {
                    m.purpose == Purpose::Clipboard && !Self::session_ok(cx, m.peer, gen)
                }) {
                    return Ok(());
                }
                let Some(run) = self
                    .run
                    .get_mut(&offer)
                    .filter(|_| self.meta.contains_key(&offer))
                else {
                    self.ev("stale_manifest");
                    return Ok(());
                };
                let outcome = match res {
                    Ok((manifest, hashes, source)) => {
                        let skipped = source.skipped().len();
                        if skipped > 0 {
                            cx.emit(EngineEvent::Notice {
                                code: "files_skipped",
                                message: format!(
                                    "Skipped {skipped} symbolic links or special files."
                                ),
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
                        return Ok(());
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
            Job::Preparing {
                offer,
                peer,
                gen,
                attempt,
                prepared,
            } => {
                if self.fresh(cx, offer, peer, gen, attempt) {
                    let eff = self.mgr.receiver_preparing(now, offer, attempt, prepared);
                    self.run(cx, eff);
                }
            }
            Job::ReceiverReady {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                if !self.fresh(cx, offer, peer, gen, attempt) {
                    self.ev("stale_receiver");
                    if let Ok((r, _)) = res {
                        self.dispose(cx, offer, r);
                    }
                    return Ok(());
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
                        let err = if e.kind() == io::ErrorKind::StorageFull
                            || e.kind() == io::ErrorKind::QuotaExceeded
                        {
                            SetupError::NoSpace
                        } else {
                            SetupError::Failed("io".into())
                        };
                        let eff = self.mgr.receiver_ready(now, offer, attempt, Err(err));
                        self.run(cx, eff);
                    }
                }
            }
            Job::Dialed {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                // Hasil dial basi (generasi/percobaan/tawaran berganti): `res` dijatuhkan,
                // koneksi ditutup.
                if !self.fresh(cx, offer, peer, gen, attempt) {
                    self.ev("stale_dialed");
                    return Ok(());
                }
                let leg = self.meta[&offer].leg(peer).unwrap_or(0);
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
                        self.fail(cx, offer, attempt, DataFailure::Disconnected);
                    }
                }
            }
            Job::Bound {
                offer,
                peer,
                gen,
                res,
            } => {
                // Selalu turunkan: sukses, gagal, maupun basi (B-2(b)).
                self.binds = self.binds.saturating_sub(1);
                let ok = self.meta.get(&offer).is_some_and(|m| m.involves(peer))
                    && (self.run.contains_key(&offer)
                        || self.meta.get(&offer).is_some_and(|m| m.kind == Kind::Relay))
                    && Self::session_ok(cx, peer, gen);
                let (true, Ok(conn)) = (ok, res) else {
                    self.ev("stale_bound");
                    return Ok(());
                };
                self.ev("bound_ok");
                let leg = self.meta[&offer].leg(peer).unwrap_or(0);
                let ready = self
                    .run
                    .get(&offer)
                    .is_some_and(|r| r.start.is_some() && r.answered);
                if ready {
                    if let Some(r) = self.run.get_mut(&offer) {
                        r.legs[leg].conn = Some(conn);
                    }
                    self.drive(cx, offer);
                } else {
                    // Ikat-lalu-parkir: jawaban/penerima belum siap.
                    self.park(cx, offer, peer, conn);
                }
            }
            Job::Progress {
                offer,
                peer,
                gen,
                attempt,
                done,
            } => {
                if self.fresh(cx, offer, peer, gen, attempt) {
                    let eff = self.mgr.progress(now, offer, attempt, done);
                    self.run(cx, eff);
                }
            }
            Job::Sent {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                let live = self.fresh(cx, offer, peer, gen, attempt);
                self.release_outgoing_worker(offer, attempt);
                match (res, live) {
                    (Ok(()), true) => {
                        self.mark_finished(offer);
                        self.mgr.data_sent(offer, attempt, now + VERIFIED_TIMEOUT);
                        self.ev("sent_ok");
                    }
                    (Ok(()), false) => self.ev("sent_ok_stale"),
                    (Err(_), false) => self.ev("stale_sent"),
                    (Err(e), true) => {
                        if e.kind() == io::ErrorKind::Interrupted {
                            self.ev("send_cancelled");
                        } else {
                            self.ev("sent_err");
                            self.fail(cx, offer, attempt, classify_send(&e));
                        }
                    }
                }
            }
            Job::Received {
                offer,
                peer,
                gen,
                attempt,
                receiver,
                res,
            } => {
                // `Receiver` selalu dikembalikan ke keadaan (resume memakainya lagi);
                // tanpa tawaran lagi, staging dihapus.
                let live = self.fresh(cx, offer, peer, gen, attempt);
                match self.run.get_mut(&offer) {
                    Some(run) => {
                        run.receiver = Some(receiver);
                        // Pekerja terima selalu tunggal per tawaran dan baru kembali bila
                        // ia selesai: bendera SELALU diturunkan, juga untuk hasil sesi mati
                        // (kembali sebelum `StartReceive{resume}` tiba). Dulu hanya bila
                        // `live`, sehingga resume menunggu pekerja yang sudah kembali
                        // selamanya (transfer macet di `Offered`).
                        run.worker = false;
                    }
                    None => {
                        self.dispose(cx, offer, receiver);
                        self.ev("received_orphan");
                        return Ok(());
                    }
                }
                let resumed = self
                    .run
                    .get_mut(&offer)
                    .is_some_and(|r| std::mem::take(&mut r.resume_pending));
                if resumed {
                    let a = self.run[&offer].start.as_ref().map(|s| s.attempt);
                    if let Some(a) = a {
                        self.receiver_ready(cx, offer, a);
                    }
                }
                if !live {
                    self.ev("stale_received");
                    return Ok(());
                }
                match res {
                    Ok(()) => {
                        self.mark_finished(offer);
                        self.ev("received_ok");
                        let eff = self.mgr.receive_complete(now, offer, attempt);
                        self.run(cx, eff);
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        self.ev("receive_cancelled");
                    }
                    Err(e) => {
                        self.ev("received_err");
                        let mut failure = classify_receive(&e);
                        // Penerima yang sudah dibatalkan (galat disk) tidak bisa dilanjutkan:
                        // mengirim ulang hanya akan berputar sampai anggaran coba-ulang habis.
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
            Job::Relayed {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                let live = self.fresh(cx, offer, peer, gen, attempt);
                self.release_outgoing_worker(offer, attempt);
                match (res, live) {
                    (Ok(_), true) => {
                        self.mark_finished(offer);
                        self.mgr.data_sent(offer, attempt, now + VERIFIED_TIMEOUT);
                        self.ev("relayed_ok");
                    }
                    (Ok(_), false) => self.ev("relayed_ok"),
                    (Err(_), false) => self.ev("stale_relayed"),
                    (Err(e), true) => {
                        if e.kind() != io::ErrorKind::Interrupted {
                            self.ev("relay_err");
                            // Relay putus: gagal bersih (`relay_broken`), tanpa resume.
                            self.fail(cx, offer, attempt, DataFailure::Disconnected);
                        }
                    }
                }
            }
            Job::Published {
                cancel,
                generation,
                attempt,
                offer,
                peer,
                receiver,
                res,
            } => {
                let known = self
                    .cancel_flag(offer)
                    .is_some_and(|flag| Arc::ptr_eq(&cancel, &flag))
                    && self.meta.get(&offer).is_some_and(|m| {
                        m.purpose != Purpose::Clipboard
                            || (!cancel.load(Ordering::Acquire)
                                && self.fresh(cx, offer, peer, generation, attempt))
                    });
                if (!known || res.is_err())
                    && self
                        .meta
                        .get(&offer)
                        .is_some_and(|m| m.purpose != Purpose::Clipboard)
                {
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
                    return Ok(());
                };
                let clipboard = self.meta[&offer].purpose == Purpose::Clipboard;
                // The receiver retains the original names through publication.
                // Only clipboard success needs a list of paths for the OS.
                let clip_entries = (clipboard && res.is_ok()).then(|| receiver.top_level());
                run.saving = None;
                run.receiver = Some(receiver);
                match res {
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
                        let eff = if clip_failed {
                            self.mgr.publish_failed(now, offer, "io".into())
                        } else {
                            self.mgr.publish_finished(now, offer, results)
                        };
                        self.run(cx, eff);
                    }
                    Err(e) => {
                        self.ev("publish_err");
                        if clipboard {
                            self.bridges.push(Bridge::Failed { from: peer, offer });
                        }
                        let why = if matches!(
                            e.kind(),
                            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
                        ) {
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
                        let eff = self.mgr.publish_failed(now, offer, why.into());
                        self.run(cx, eff);
                    }
                }
            }
        }
        Ok(())
    }

    /// Clipboard-file: semua entri terbit -> `files_ready` dengan jalur di `Cache`.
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
