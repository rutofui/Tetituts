//! Manifest, receive, publication and cleanup workers.

use super::jobs::{Job, ReceiveDir};
use super::recovery::sweep_batch;
use super::{nfc, Bridge, Start, XferPart};
use crate::engine::api::HookCtx;
use crate::proto::{DeviceId, EntryWire, FolderGesture, Message, OfferId, Purpose};
use crate::transfer_channel;
use crate::transfer_manifest::{self, SourceSet, ValidatedManifest, MAX_TOTAL_BYTES};
use crate::transfer_mgr::{FileLimitError, JobFlags, SetupError, PROGRESS_INTERVAL};
use crate::transfer_storage::{prepare_receive_dir, Cache, PublishAction, Receiver};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Validate canonical names before hashing file content. SourceSet still
/// opens each file by its original native path and index.
#[cfg(test)]
pub(super) fn build_nfc(
    paths: &[PathBuf],
) -> io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)> {
    build_nfc_checked(paths, &mut |_, _| Ok(()), |_| Ok(()))
}

pub(super) fn build_nfc_checked(
    paths: &[PathBuf],
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
    check_manifest: impl FnOnce(&ValidatedManifest) -> io::Result<()>,
) -> io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)> {
    transfer_manifest::build_manifest_checked(paths, check, Some(nfc), check_manifest)
}

// ------------------------------------------------------------------ pembantu

/// `EntryWire` -> manifest tervalidasi.
pub(super) fn manifest_of(entries: &[EntryWire]) -> io::Result<ValidatedManifest> {
    ValidatedManifest::from_wire(entries)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("{e:?}")))
}

pub(super) fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Transfer canceled")
}

/// Tolak lebih awal (`no_space`) bila ruang bebas folder penerimaan < ukuran tawaran.
pub(super) fn check_free_space(dir: &Path, need: u64) -> io::Result<()> {
    #[cfg(unix)]
    if let Ok(s) = rustix::fs::statvfs(dir) {
        if s.f_bavail.saturating_mul(s.f_frsize) < need {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Not enough disk space",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut free_avail = 0_u64;
        // SAFETY: `wide` berakhiran NUL; `free_avail` menunjuk u64 yang dapat ditulis.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 && free_avail < need {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Not enough disk space",
            ));
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (dir, need);
    Ok(())
}

// Resolve volume identities on the worker. A destination may have changed
// while a previous receive was still writing into the old directory.
// When an existing reservation cannot be located, count it conservatively.
pub(super) fn volume_need(dest: &Path, own: u64, others: &[(PathBuf, u64)]) -> u64 {
    use crate::transfer_storage::receive_volume;
    let volume = receive_volume(dest).ok();
    others.iter().fold(own, |need, (path, bytes)| {
        match (volume, receive_volume(path).ok()) {
            (Some(a), Some(b)) if a != b => need,
            _ => need.saturating_add(*bytes),
        }
    })
}

impl XferPart {
    pub(super) fn start_manifest(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        paths: Vec<PathBuf>,
        cancel: Arc<AtomicBool>,
    ) {
        let Some(m) = self.meta.get(&offer) else {
            self.ev("manifest_no_meta");
            let effects = self.mgr.cancel(cx.now(), offer);
            self.run(cx, effects);
            return;
        };
        let gen = m.gen[0];
        self.run.entry(offer).or_default().cancel0 = Some(cancel.clone());
        if self.workers.len() >= self.limits.max_concurrent_transfers as usize {
            self.manifest_queue.push_back((offer, paths, cancel));
            return;
        }
        let counters = Arc::new(Mutex::new(super::PreparationProgress::default()));
        self.workers.insert(offer, counters.clone());
        let clipboard = m.purpose == Purpose::Clipboard;
        let file_limit = cx
            .route_class(m.peer)
            .map(|route| (route, self.limits.max_file_bytes(route)));
        let quota = self.cache_quota.min(MAX_TOTAL_BYTES);
        cx.spawn(
            "xfer-manifest",
            Box::new(move |tx| {
                let res = build_nfc_checked(
                    &paths,
                    &mut |entries, bytes| {
                        if cancel.load(Ordering::Acquire) {
                            return Err(cancelled());
                        }
                        if entries != 0 || bytes != 0 {
                            let mut p = counters.lock().unwrap_or_else(|e| e.into_inner());
                            p.entries += entries;
                            p.checked += bytes;
                            if clipboard
                                && (p.entries as usize > transfer_manifest::MAX_ENTRIES
                                    || p.checked > quota)
                            {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "manifest limit",
                                ));
                            }
                        }
                        Ok(())
                    },
                    |manifest| {
                        if cancel.load(Ordering::Acquire) {
                            return Err(cancelled());
                        }
                        if let Some((route, limit)) = file_limit {
                            FileLimitError::check(manifest, route, limit)
                                .map_err(|e| io::Error::new(io::ErrorKind::FileTooLarge, e))?;
                        }
                        let total = manifest.total_file_bytes();
                        if clipboard && total > quota {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "manifest limit",
                            ));
                        }
                        counters.lock().unwrap_or_else(|e| e.into_inner()).total = Some(total);
                        Ok(())
                    },
                );
                tx.send(Box::new(Job::Manifest { offer, gen, res }));
            }),
        );
    }

    /// `StartSend` (kaki `peer`) atau `StartRelay` (kaki `peer`/`to`).
    pub(super) fn start_attempt(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        to: Option<DeviceId>,
        resume: Option<(u32, u64)>,
        flags: JobFlags,
    ) {
        let Some(b) = cx.binding(peer) else {
            self.ev("start_no_session");
            let effects = self.mgr.cancel(cx.now(), offer);
            self.run(cx, effects);
            return;
        };
        let b2 = match to {
            Some(t) => match cx.binding(t) {
                Some(b) => Some(b),
                None => {
                    self.ev("start_no_session");
                    let effects = self.mgr.cancel(cx.now(), offer);
                    self.run(cx, effects);
                    return;
                }
            },
            None => None,
        };
        let Some(m) = self.meta.get_mut(&offer) else {
            self.ev("start_no_meta");
            let effects = self.mgr.cancel(cx.now(), offer);
            self.run(cx, effects);
            return;
        };
        let gen = [b.generation(), b2.as_ref().map_or(0, |b| b.generation())];
        m.gen = gen;
        let run = self.run.entry(offer).or_default();
        run.reset_attempt();
        run.worker = false;
        run.answered = true;
        run.start = Some(Start {
            attempt: flags.attempt,
            flags,
            resume,
            at: cx.now(),
        });
        self.drive(cx, offer);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_receive(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        entries: Vec<EntryWire>,
        hashes: Vec<[u8; 32]>,
        resume: bool,
        flags: JobFlags,
    ) {
        let Some(b) = cx.binding(peer) else {
            self.ev("start_no_session");
            let eff = self.mgr.receiver_ready(
                cx.now(),
                offer,
                flags.attempt,
                Err(SetupError::Failed("peer_gone".into())),
            );
            self.run(cx, eff);
            return;
        };
        let gen = b.generation();
        let Some(meta) = self.meta.get_mut(&offer) else {
            self.ev("start_no_meta");
            let effects = self.mgr.cancel(cx.now(), offer);
            self.run(cx, effects);
            return;
        };
        meta.gen[0] = gen;
        let purpose = meta.purpose;
        let attempt = flags.attempt;
        let run = self.run.entry(offer).or_default();
        run.reset_attempt();
        // Manifest penerima (untuk kursor progres); validasi murni tanpa I/O.
        if run.manifest.is_none() {
            run.manifest = manifest_of(&entries).ok().map(Arc::new);
        }
        run.start = Some(Start {
            attempt,
            flags: flags.clone(),
            resume: None,
            at: cx.now(),
        });
        if resume {
            // Pekerja lama mungkin masih memegang `Receiver`: ia dihentikan
            // (`reset_attempt`), lalu hasilnya mengembalikan penerima.
            if run.worker {
                run.resume_pending = true;
            } else if run.receiver.is_some() {
                self.receiver_ready(cx, offer, attempt);
            } else {
                run.resume_pending = false;
                let eff = self.mgr.receiver_ready(
                    cx.now(),
                    offer,
                    attempt,
                    Err(SetupError::Failed("io".into())),
                );
                self.run(cx, eff);
            }
            return;
        }
        let dir = if purpose == Purpose::Drag {
            let Some(dir) = meta.drop_dir.clone() else {
                let effects = self.mgr.cancel(cx.now(), offer);
                self.run(cx, effects);
                return;
            };
            dir
        } else {
            self.receive_dir.clone()
        };
        if purpose != Purpose::Clipboard {
            run.reserved = run
                .manifest
                .as_ref()
                .map(|m| (dir.clone(), m.total_file_bytes()));
        }
        let others: Vec<_> = self
            .run
            .iter()
            .filter(|(id, _)| **id != offer)
            .filter_map(|(_, run)| run.reserved.clone())
            .collect();
        let (cache, cache_dir, quota) =
            (self.cache.clone(), self.cache_dir.clone(), self.cache_quota);
        let ledger = self.ledger.clone();
        let me = self.me.id;
        cx.spawn(
            "xfer-receiver",
            Box::new(move |tx| {
                let res = (|| {
                    if flags.is_cancelled() {
                        return Err(cancelled());
                    }
                    let manifest = manifest_of(&entries)?;
                    let mut last = Instant::now();
                    let mut reported = 0;
                    let progress = |prepared| {
                        if flags.is_cancelled() {
                            return Err(cancelled());
                        }
                        if purpose != Purpose::Clipboard
                            && prepared > reported
                            && last.elapsed() >= PROGRESS_INTERVAL
                        {
                            if !tx.send(Box::new(Job::Preparing {
                                offer,
                                peer,
                                gen,
                                attempt,
                                prepared,
                            })) {
                                return Err(cancelled());
                            }
                            last = Instant::now();
                            reported = prepared;
                        }
                        Ok(())
                    };
                    if purpose == Purpose::Clipboard {
                        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(Cache::open(&cache_dir, quota)?);
                        }
                        let c = guard.as_mut().expect("dibuka di atas");
                        let dest = c.reserve(offer, manifest.total_file_bytes(), Instant::now())?;
                        drop(guard);
                        match Receiver::begin_with_progress(
                            &dest,
                            manifest,
                            hashes,
                            MAX_TOTAL_BYTES,
                            |_, _| Ok(()),
                            progress,
                        ) {
                            Ok(r) => Ok((r, ReceiveDir::Clipboard(dest))),
                            Err(e) => {
                                if let Some(c) =
                                    cache.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                                {
                                    let _ = c.revoke(offer);
                                }
                                Err(e)
                            }
                        }
                    } else {
                        let (dir, batches) = ledger.activate(&dir, me)?;
                        for batch in batches {
                            if flags.is_cancelled() {
                                return Err(cancelled());
                            }
                            let _ = sweep_batch(&dir, &batch);
                        }
                        let dest = prepare_receive_dir(&dir)?;
                        let need = volume_need(&dest, manifest.total_file_bytes(), &others);
                        check_free_space(&dest, need)?;
                        let r = Receiver::begin_with_progress(
                            &dest,
                            manifest,
                            hashes,
                            MAX_TOTAL_BYTES,
                            |name, id| ledger.note(&dir, me, &dest, name, id()?),
                            progress,
                        )?;
                        Ok((r, ReceiveDir::Files(dest)))
                    }
                })();
                tx.send(Box::new(Job::ReceiverReady {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    /// Penerima siap: laporkan posisi ke mgr (yang mengirim `TransferAnswer`).
    pub(super) fn receiver_ready(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, attempt: u64) {
        let Some(run) = self.run.get_mut(&offer) else {
            return;
        };
        let Some(pos) = run.receiver.as_ref().map(|r| r.position()) else {
            return;
        };
        let Some(start) = run.start.as_mut().filter(|s| s.attempt == attempt) else {
            return;
        };
        if run.answered || start.flags.is_cancelled() {
            return;
        }
        // The peer cannot initiate data I/O before receiving our answer.
        start.at = cx.now();
        run.answered = true;
        let wire = transfer_channel::resume_to_wire(pos);
        let eff = self.mgr.receiver_ready(cx.now(), offer, attempt, Ok(wire));
        self.run(cx, eff);
        self.drive(cx, offer);
    }

    pub(super) fn start_publish(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        actions: Vec<(u32, PublishAction)>,
    ) {
        let Some(run) = self.run.get_mut(&offer) else {
            let eff = self.mgr.publish_failed(cx.now(), offer, "io".into());
            self.run(cx, eff);
            return;
        };
        let Some(mut receiver) = run.receiver.take() else {
            let eff = self.mgr.publish_failed(cx.now(), offer, "io".into());
            self.run(cx, eff);
            return;
        };
        let generation = self.meta[&offer].gen[0];
        let attempt = run.start.as_ref().map_or(0, |s| s.attempt);
        let cancel = run
            .start
            .as_ref()
            .map(|s| s.flags.cancel.clone())
            .unwrap_or_default();
        // Initial publication has one action per top-level entry. A conflict
        // retry includes only the decisions submitted in this round.
        let saving = Arc::new(super::SaveRound::new(actions.len() as u32));
        run.saving = Some(saving.clone());
        self.watch.remove(&offer);
        cx.spawn(
            "xfer-publish",
            Box::new(move |tx| {
                let res = receiver.publish_with_progress(
                    &actions,
                    || {
                        if cancel.load(Ordering::SeqCst) {
                            Err(cancelled())
                        } else {
                            Ok(())
                        }
                    },
                    |n| saving.processed.store(n, Ordering::Relaxed),
                );
                tx.send(Box::new(Job::Published {
                    cancel,
                    generation,
                    attempt,
                    offer,
                    peer,
                    receiver,
                    res,
                }));
            }),
        );
    }

    pub(super) fn cleanup(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        reason: crate::transfer_mgr::CleanupReason,
    ) {
        use crate::transfer_mgr::CleanupReason::Completed;
        self.watch.remove(&offer);
        self.parked.retain(|p| p.offer != offer);
        // Manifest relay tidak dibutuhkan lagi; Meta tetap hidup selama tampilan (prune).
        if let Some(m) = self.meta.get_mut(&offer) {
            m.entries = None;
            // A scan failure or cancellation before TransferOffer leaves no
            // transfer to cancel at the destination, only a reserved folder.
            if m.pending_placement
                .take()
                .is_some_and(|session| cx.binding(peer).is_some_and(|b| b.generation() == session))
            {
                let _ = cx.send(
                    peer,
                    Message::FolderDrag {
                        offer,
                        event: FolderGesture::Cancel,
                    },
                );
            }
        }
        let purpose = self.meta.get(&offer).map(|m| m.purpose);
        if let Some(mut run) = self.run.remove(&offer) {
            for h in run.handles.drain(..) {
                let _ = h.shutdown();
            }
            if let Some(r) = run.receiver.take() {
                if reason == Completed {
                    drop(r);
                } else {
                    self.dispose(cx, offer, r);
                }
            }
        }
        self.manifest_queue.retain(|(id, _, _)| *id != offer);
        if purpose == Some(Purpose::Clipboard) && reason == Completed {
            self.bridges.push(Bridge::Done(offer));
        }
        if purpose == Some(Purpose::Clipboard) && reason != Completed {
            self.bridges.push(Bridge::Failed { from: peer, offer });
        }
    }

    /// Hapus staging `Receiver` yatim di pekerja (disk) dan cabut entri cache.
    pub(super) fn dispose(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, receiver: Receiver) {
        let cache = self.cache.clone();
        let clip = self
            .meta
            .get(&offer)
            .is_some_and(|m| m.purpose == Purpose::Clipboard);
        cx.spawn(
            "xfer-cleanup",
            Box::new(move |_tx| {
                let _ = receiver.cancel();
                if clip {
                    if let Some(c) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                        let _ = c.revoke(offer);
                    }
                }
            }),
        );
    }
}
