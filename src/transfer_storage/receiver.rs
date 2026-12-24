//! Shared transfer state. Only the platform Stage touches destination paths.

use super::{input, PublishAction, PublishOutcome, ReceivePosition, Stage, MAX_CHUNK_BYTES};
use crate::transfer_manifest::{
    top_level_entries, validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_ENTRIES,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::{self, ErrorKind, Write},
    path::Path,
};

// Limit both the number of retained descriptors and the concurrent syncs.
// Each small file has already passed its own SHA-256 check before joining.
#[cfg(all(target_os = "linux", feature = "net"))]
const SYNC_GROUP: usize = 8;

#[cfg(all(target_os = "linux", feature = "net"))]
fn sync_group(files: &[File]) -> io::Result<()> {
    let Some((first, rest)) = files.split_first() else {
        return Ok(());
    };
    if rest.is_empty() {
        return first.sync_all();
    }
    // A journal commit can cover several writes. Still sync every original
    // descriptor, join before returning and surface any writeback failure.
    std::thread::scope(|scope| {
        let mut workers = Vec::with_capacity(rest.len());
        let mut result = Ok(());
        for file in rest {
            match std::thread::Builder::new().spawn_scoped(scope, || file.sync_all()) {
                Ok(worker) => workers.push(worker),
                Err(_) => result = result.and(file.sync_all()),
            }
        }
        result = result.and(first.sync_all());
        for worker in workers {
            let synced = worker
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("file sync worker failed")));
            result = result.and(synced);
        }
        result
    })
}

struct ActiveFile {
    file: File,
    offset: u64,
    digest: Sha256,
}

/// One receiving transaction, with at most one active file at a time.
pub struct Receiver {
    manifest: ValidatedManifest,
    hashes: Vec<[u8; 32]>,
    file_index: usize,
    hash_index: usize,
    // Close any open file before Stage::drop removes the staging tree on Windows.
    active: Option<ActiveFile>,
    #[cfg(all(target_os = "linux", feature = "net"))]
    pending_sync: Vec<File>,
    stage: Stage,
    failed: bool,
    tops: Vec<(u32, String)>,
    done: BTreeMap<u32, PublishOutcome>,
    conflicts: BTreeSet<u32>,
    entries_started: bool,
}

impl Receiver {
    /// Expected SHA-256 digests follow the order of file entries in the manifest.
    /// Includes a digest for each empty file.
    pub fn begin(
        destination: &Path,
        manifest: ValidatedManifest,
        hashes: Vec<[u8; 32]>,
        byte_limit: u64,
    ) -> io::Result<Self> {
        Self::begin_recorded(destination, manifest, hashes, byte_limit, |_, _| Ok(()))
    }

    pub(crate) fn begin_recorded(
        destination: &Path,
        manifest: ValidatedManifest,
        hashes: Vec<[u8; 32]>,
        byte_limit: u64,
        record: impl FnOnce(&str, &dyn Fn() -> io::Result<super::StageIdentity>) -> io::Result<()>,
    ) -> io::Result<Self> {
        Self::begin_with_progress(
            destination,
            manifest,
            hashes,
            byte_limit,
            record,
            |_| Ok(()),
        )
    }

    /// Check cancellation between filesystem operations. Count only explicit
    /// entries so the receiver, relay and sender use the same denominator.
    pub(crate) fn begin_with_progress(
        destination: &Path,
        manifest: ValidatedManifest,
        hashes: Vec<[u8; 32]>,
        byte_limit: u64,
        record: impl FnOnce(&str, &dyn Fn() -> io::Result<super::StageIdentity>) -> io::Result<()>,
        mut progress: impl FnMut(u32) -> io::Result<()>,
    ) -> io::Result<Self> {
        if manifest.total_file_bytes() > byte_limit {
            return Err(input("manifest exceeds the receive byte limit"));
        }
        let file_count = manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .count();
        if file_count != hashes.len() {
            return Err(input("expected one digest per file"));
        }

        let mut directories = BTreeMap::new();
        for entry in manifest.entries() {
            if entry.kind == EntryKind::Directory {
                directories.insert(entry.path.as_str(), true);
            }
            for (index, _) in entry.path.match_indices('/') {
                directories.entry(&entry.path[..index]).or_insert(false);
            }
            if directories.len() > MAX_ENTRIES - file_count {
                return Err(input("manifest exceeds the filesystem object limit"));
            }
        }
        let mut prepared = 0;
        progress(prepared)?;
        let stage = Stage::create(destination, super::new_stage_name()?)?;
        record(&stage.name, &|| stage.identity())?;
        // Parents sort before children. Create each distinct manifest spelling
        // exclusively so case/Unicode aliases supplied by the volume collide.
        for (path, explicit) in directories {
            progress(prepared)?;
            stage.create_dir(path)?;
            prepared += u32::from(explicit);
        }
        // Create all files first. Interleaving directory metadata changes
        // with each empty-file sync can force a separate journal commit.
        let files = manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind == EntryKind::File);
        for entry in files.clone() {
            progress(prepared)?;
            stage.create_file(&entry.path)?;
            prepared += u32::from(entry.size != 0);
        }
        // Empty files have no data frames. Verify and flush them before
        // announcing readiness, even when they follow a nonempty file.
        for (entry, hash) in files.zip(&hashes).filter(|(entry, _)| entry.size == 0) {
            progress(prepared)?;
            check_digest(Sha256::new(), hash)?;
            stage.open_for_write(&entry.path)?.sync_all()?;
            prepared += 1;
        }
        progress(prepared)?;
        let tops = top_level_entries(manifest.entries().iter().map(|e| e.path.as_str()));
        let mut receiver = Self {
            tops,
            done: BTreeMap::new(),
            conflicts: BTreeSet::new(),
            entries_started: false,
            stage,
            manifest,
            hashes,
            file_index: 0,
            hash_index: 0,
            active: None,
            #[cfg(all(target_os = "linux", feature = "net"))]
            pending_sync: Vec::new(),
            failed: false,
        };
        receiver.advance()?;
        Ok(receiver)
    }

    fn advance(&mut self) -> io::Result<()> {
        while let Some(entry) = self.manifest.entries().get(self.file_index) {
            if entry.kind == EntryKind::File {
                if entry.size != 0 {
                    self.active = Some(ActiveFile {
                        file: self.stage.open_for_write(&entry.path)?,
                        offset: 0,
                        digest: Sha256::new(),
                    });
                    return Ok(());
                }
                self.hash_index += 1;
            }
            self.file_index += 1;
        }
        Ok(())
    }

    /// The accepted prefix in the current in-memory transaction.
    pub fn position(&self) -> Option<ReceivePosition> {
        self.active.as_ref().map(|file| ReceivePosition {
            file_index: self.file_index,
            offset: file.offset,
        })
    }

    pub fn is_complete(&self) -> bool {
        !self.failed && !self.stage.published && self.active.is_none() && !self.sync_pending()
    }

    pub(crate) fn sync_pending(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "net"))]
        {
            !self.pending_sync.is_empty()
        }
        #[cfg(not(all(target_os = "linux", feature = "net")))]
        {
            false
        }
    }

    fn invalidate(&mut self) {
        self.failed = true;
        self.active = None;
        #[cfg(all(target_os = "linux", feature = "net"))]
        self.pending_sync.clear();
        let _ = self.stage.clean();
    }

    // Also called on interrupted reads, before handing a resumable position
    // back to the engine. A failed sync makes the entire stage unusable.
    #[cfg(all(target_os = "linux", feature = "net"))]
    pub(crate) fn flush_verified(&mut self) -> io::Result<()> {
        let result = sync_group(&self.pending_sync);
        self.pending_sync.clear();
        if result.is_err() {
            self.invalidate();
        }
        result
    }

    /// Accept exactly the next range of bytes. Invalid ranges are retryable.
    /// Disk and integrity failures invalidate the transaction.
    pub fn write_chunk(&mut self, position: ReceivePosition, bytes: &[u8]) -> io::Result<()> {
        self.write_range(position, bytes, false)
    }

    pub(crate) fn write_range(
        &mut self,
        position: ReceivePosition,
        bytes: &[u8],
        allow_batch: bool,
    ) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > MAX_CHUNK_BYTES || self.position() != Some(position) {
            return Err(input("unexpected transfer position or chunk length"));
        }
        let size = self.manifest.entries()[position.file_index].size;
        if bytes.len() as u64 > size - position.offset {
            return Err(input("chunk exceeds the declared file size"));
        }
        if let Err(e) = self.write_validated(bytes, size, allow_batch) {
            self.invalidate();
            return Err(e);
        }
        #[cfg(all(target_os = "linux", feature = "net"))]
        if !self.pending_sync.is_empty()
            && (!allow_batch
                || self.pending_sync.len() == SYNC_GROUP
                || self.active.is_none()
                || self.manifest.entries()[self.file_index].size > MAX_CHUNK_BYTES as u64)
        {
            self.flush_verified()?;
        }
        Ok(())
    }

    fn write_validated(&mut self, bytes: &[u8], size: u64, _allow_batch: bool) -> io::Result<()> {
        let active = self
            .active
            .as_mut()
            .expect("range validation requires an active file");
        active.file.write_all(bytes)?;
        active.digest.update(bytes);
        active.offset += bytes.len() as u64;
        if active.offset == size {
            let active = self.active.take().expect("completed file is active");
            check_digest(active.digest, &self.hashes[self.hash_index])?;
            #[cfg(all(target_os = "linux", feature = "net"))]
            if size <= MAX_CHUNK_BYTES as u64 && (_allow_batch || self.sync_pending()) {
                self.pending_sync.push(active.file);
            } else {
                active.file.sync_all()?;
            }
            #[cfg(not(all(target_os = "linux", feature = "net")))]
            active.file.sync_all()?;
            self.file_index += 1;
            self.hash_index += 1;
            self.advance()?;
        }
        Ok(())
    }

    /// Atomically publish the complete transfer without replacing any existing entry.
    /// An occupied name leaves the verified transfer available for another name.
    pub fn publish(&mut self, name: &str) -> io::Result<()> {
        if !self.is_complete() || self.entries_started {
            return Err(input("transfer is not ready to publish"));
        }
        if name.contains('/') {
            return Err(input("publication requires a single folder name"));
        }
        validate(vec![ManifestEntry {
            path: name.to_owned(),
            kind: EntryKind::Directory,
            size: 0,
        }])
        .map_err(|_| input("invalid publication folder name"))?;
        self.stage.publish(name)
    }

    /// Top-level manifest indices and names in manifest order.
    pub fn top_level(&self) -> Vec<(u32, String)> {
        self.tops.clone()
    }

    /// Indices of top-level entries still staged without a final outcome.
    pub fn pending(&self) -> Vec<u32> {
        self.tops
            .iter()
            .map(|&(index, _)| index)
            .filter(|index| !self.done.contains_key(index))
            .collect()
    }

    /// Final outcomes so far (published, skipped or failed), ordered by index.
    pub fn outcomes(&self) -> Vec<(u32, PublishOutcome)> {
        self.done
            .iter()
            .map(|(&index, outcome)| (index, outcome.clone()))
            .collect()
    }

    /// Publish top-level entries individually with exclusive rename. Require a complete, valid
    /// transfer that has never used `publish`. Reject invalid state, unknown indices and invalid
    /// `Rename` names with `InvalidInput` before making changes. Ignore actions on finalized
    /// entries. Only new entries default to `Keep`. Conflicts require an explicit retry action.
    /// Call `authorize` before each rename or deletion. An error stops the call and preserves
    /// published entries in `outcomes`. Occupied or reserved `.tetituts-` names stay staged as
    /// `Conflict`. If a rename runs out of disk space or quota, or the volume lacks exclusive
    /// rename, propagate the error and leave the remaining entries pending. Other I/O errors
    /// produce `Failed` and remove the affected staging tree. Remove
    /// staging once all outcomes are final. Return outcomes touched by this call in manifest
    /// order. On Windows, busy entries also stay staged as conflicts. Remove staged symlinks and
    /// junctions as links and mark them Failed.
    pub fn publish_entries(
        &mut self,
        actions: &[(u32, PublishAction)],
        authorize: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Vec<(u32, PublishOutcome)>> {
        self.publish_with_progress(actions, authorize, |_| {})
    }

    /// Count only completed top-level decisions in this call. A decision
    /// can be a conflict, skip or failure, so it is never a save receipt.
    pub(crate) fn publish_with_progress(
        &mut self,
        actions: &[(u32, PublishAction)],
        authorize: impl FnMut() -> io::Result<()>,
        processed: impl FnMut(u32),
    ) -> io::Result<Vec<(u32, PublishOutcome)>> {
        self.publish_entries_with(actions, authorize, Stage::entry_mover(), processed)
    }

    pub(super) fn publish_entries_with(
        &mut self,
        actions: &[(u32, PublishAction)],
        mut authorize: impl FnMut() -> io::Result<()>,
        mut rename: impl FnMut(&Stage, &str, &str) -> io::Result<()>,
        mut processed: impl FnMut(u32),
    ) -> io::Result<Vec<(u32, PublishOutcome)>> {
        if !self.is_complete() {
            return Err(input("transfer is not ready to publish"));
        }
        let mut chosen: HashMap<u32, &PublishAction> = HashMap::new();
        for (index, action) in actions {
            if self
                .tops
                .binary_search_by_key(index, |&(top, _)| top)
                .is_err()
            {
                return Err(input("unknown top-level entry index"));
            }
            if let PublishAction::Rename(name) = action {
                super::validate_publish_name(name)?;
            }
            chosen.insert(*index, action);
        }
        if self.done.len() == self.tops.len() {
            return Ok(Vec::new());
        }
        self.entries_started = true;
        self.stage.check_name()?;

        let mut results = Vec::new();
        for (index, name) in &self.tops {
            if self.done.contains_key(index) {
                continue;
            }
            // A conflict stays staged until the owner explicitly chooses an
            // action, even if the original name is now free.
            let action = match chosen.get(index) {
                Some(action) => *action,
                None if self.conflicts.contains(index) => continue,
                None => &PublishAction::Keep,
            };
            let outcome = match action {
                PublishAction::Skip => {
                    authorize()?;
                    match self.stage.remove_entry(name) {
                        Ok(()) => PublishOutcome::Skipped,
                        Err(_) => PublishOutcome::Failed,
                    }
                }
                PublishAction::Keep | PublishAction::Rename(_) => {
                    let (target, renamed) = match action {
                        PublishAction::Rename(new) => (new.as_str(), Some(new.clone())),
                        _ => (name.as_str(), None),
                    };
                    if renamed.is_none() && super::reserved_publish_name(target) {
                        PublishOutcome::Conflict
                    } else {
                        authorize()?;
                        match rename(&self.stage, name, target) {
                            Ok(()) => PublishOutcome::Published { renamed },
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    ErrorKind::StorageFull | ErrorKind::QuotaExceeded
                                ) =>
                            {
                                return Err(e);
                            }
                            Err(e) if Stage::keeps_staged(&e) => PublishOutcome::Conflict,
                            // Keep verified entries pending on Unix volumes without atomic no-replace.
                            #[cfg(unix)]
                            Err(e) if e.kind() == ErrorKind::Unsupported => return Err(e),
                            Err(_) => {
                                let _ = self.stage.remove_entry(name);
                                PublishOutcome::Failed
                            }
                        }
                    }
                }
            };
            if outcome == PublishOutcome::Conflict {
                self.conflicts.insert(*index);
            } else {
                self.conflicts.remove(index);
                self.done.insert(*index, outcome.clone());
            }
            results.push((*index, outcome));
            processed(results.len() as u32);
        }
        if self.done.len() == self.tops.len() {
            let _ = self.stage.clean();
        }
        Ok(results)
    }

    /// Remove staged files and report a cleanup error to the caller.
    pub fn cancel(mut self) -> io::Result<()> {
        self.active = None;
        if self.stage.published {
            return Ok(());
        }
        self.stage.clean()
    }
}

fn check_digest(digest: Sha256, expected: &[u8; 32]) -> io::Result<()> {
    if digest.finalize().as_slice() != expected {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "file SHA-256 mismatch",
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux", feature = "net"))]
mod sync_tests {
    use super::*;
    use std::os::{fd::OwnedFd, unix::net::UnixStream};

    fn tiny_files(root: &Path, count: usize) -> Receiver {
        let manifest = validate(
            (0..count)
                .map(|i| ManifestEntry {
                    path: format!("file-{i}"),
                    kind: EntryKind::File,
                    size: 1,
                })
                .collect(),
        )
        .unwrap();
        Receiver::begin(
            root,
            manifest,
            vec![Sha256::digest(b"x").into(); count],
            count as u64,
        )
        .unwrap()
    }

    #[test]
    fn sync_groups_are_bounded_and_never_outlive_the_last_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut rx = tiny_files(&root, SYNC_GROUP * 2 + 3);
        rx.write_chunk(rx.position().unwrap(), b"x").unwrap();
        assert!(!rx.sync_pending());
        for n in 1..=SYNC_GROUP * 2 + 2 {
            rx.write_range(rx.position().unwrap(), b"x", true).unwrap();
            if rx.position().is_some() {
                assert_eq!(rx.pending_sync.len(), n % SYNC_GROUP);
                assert!(!rx.is_complete());
            }
        }
        assert!(!rx.sync_pending());
        assert!(rx.is_complete());
        rx.publish("received").unwrap();
        for i in 0..SYNC_GROUP * 2 + 3 {
            assert_eq!(
                std::fs::read(root.join(format!("received/file-{i}"))).unwrap(),
                b"x"
            );
        }
    }

    #[test]
    fn failure_to_sync_any_descriptor_prevents_publish_and_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for index in [0, 1] {
            let mut rx = tiny_files(&root, 3);
            for _ in 0..2 {
                rx.write_range(rx.position().unwrap(), b"x", true).unwrap();
            }
            // An anonymous socket cannot be synced. Exercise both the
            // calling thread and a worker without needing a failing volume.
            let (socket, _) = UnixStream::pair().unwrap();
            rx.pending_sync[index] = File::from(OwnedFd::from(socket));
            assert!(rx.flush_verified().is_err());
            assert!(!rx.sync_pending());
            assert!(!rx.is_complete());
            assert!(rx.position().is_none());
            assert!(rx.publish("broken").is_err());
            assert_eq!(root.read_dir().unwrap().count(), 0);
        }
    }
}
