//! Shared transfer state. Only the platform Stage touches destination paths.

use super::{input, PublishAction, PublishOutcome, ReceivePosition, Stage, MAX_CHUNK_BYTES};
use crate::transfer_manifest::{
    validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_ENTRIES,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::{self, ErrorKind, Write},
    path::Path,
};

/// Entri tingkat atas manifest: (indeks, nama) urut indeks. Indeks = entri
/// satu-komponen bila ada, selain itu entri pertama di bawah direktori implisit.
fn top_level_entries(entries: &[ManifestEntry]) -> Vec<(u32, String)> {
    let mut by_name: HashMap<&str, u32> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let (first, rest) = match entry.path.split_once('/') {
            Some((first, _)) => (first, false),
            None => (entry.path.as_str(), true),
        };
        let slot = by_name.entry(first).or_insert(index as u32);
        if rest {
            *slot = index as u32;
        }
    }
    let mut tops: Vec<(u32, String)> = by_name
        .into_iter()
        .map(|(name, index)| (index, name.to_owned()))
        .collect();
    tops.sort();
    tops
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

        let mut directories = BTreeSet::new();
        for entry in manifest.entries() {
            if entry.kind == EntryKind::Directory {
                directories.insert(entry.path.as_str());
            }
            directories.extend(
                entry
                    .path
                    .match_indices('/')
                    .map(|(index, _)| &entry.path[..index]),
            );
            if directories.len() > MAX_ENTRIES - file_count {
                return Err(input("manifest exceeds the filesystem object limit"));
            }
        }
        let stage = Stage::create(destination, super::new_stage_name()?)?;
        record(&stage.name, &|| stage.identity())?;
        // Parents sort before children. Create each distinct manifest spelling
        // exclusively so case/Unicode aliases supplied by the volume collide.
        for path in directories {
            stage.create_dir(path)?;
        }
        for entry in manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
        {
            stage.create_file(&entry.path)?;
        }
        let tops = top_level_entries(manifest.entries());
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
            failed: false,
        };
        receiver.advance()?;
        Ok(receiver)
    }

    fn advance(&mut self) -> io::Result<()> {
        while let Some(entry) = self.manifest.entries().get(self.file_index) {
            if entry.kind == EntryKind::File {
                let file = self.stage.open_for_write(&entry.path)?;
                let digest = Sha256::new();
                if entry.size != 0 {
                    self.active = Some(ActiveFile {
                        file,
                        offset: 0,
                        digest,
                    });
                    return Ok(());
                }
                check_digest(digest, &self.hashes[self.hash_index])?;
                file.sync_all()?;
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
        !self.failed && !self.stage.published && self.active.is_none()
    }

    /// Accept exactly the next range of bytes. Invalid ranges are retryable.
    /// Disk and integrity failures invalidate the transaction.
    pub fn write_chunk(&mut self, position: ReceivePosition, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > MAX_CHUNK_BYTES || self.position() != Some(position) {
            return Err(input("unexpected transfer position or chunk length"));
        }
        let size = self.manifest.entries()[position.file_index].size;
        if bytes.len() as u64 > size - position.offset {
            return Err(input("chunk exceeds the declared file size"));
        }
        let result = self.write_validated(bytes, size);
        if result.is_err() {
            self.failed = true;
            self.active = None;
            let _ = self.stage.clean();
        }
        result
    }

    fn write_validated(&mut self, bytes: &[u8], size: u64) -> io::Result<()> {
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

    /// Entri tingkat atas manifest: (indeks, nama), urut manifest.
    pub fn top_level(&self) -> Vec<(u32, String)> {
        self.tops.clone()
    }

    /// Indeks entri tingkat atas yang masih di staging (belum berstatus akhir).
    pub fn pending(&self) -> Vec<u32> {
        self.tops
            .iter()
            .map(|&(index, _)| index)
            .filter(|index| !self.done.contains_key(index))
            .collect()
    }

    /// Semua hasil akhir (terbit, dilewati, gagal) sejauh ini, urut indeks.
    pub fn outcomes(&self) -> Vec<(u32, PublishOutcome)> {
        self.done
            .iter()
            .map(|(&index, outcome)| (index, outcome.clone()))
            .collect()
    }

    /// Terbitkan per entri tingkat atas dengan rename tanpa-menimpa. Hanya bila
    /// transfer lengkap, tidak gagal, dan `publish` belum dipakai (selain itu
    /// `InvalidInput`). Indeks tak dikenal atau nama `Rename` tidak sah ditolak
    /// (`InvalidInput`) sebelum menyentuh apa pun; aksi untuk entri yang sudah
    /// berstatus akhir diabaikan. Hanya entri baru yang memakai `Keep` secara
    /// default. Konflik memerlukan aksi eksplisit pada percobaan berikutnya.
    /// `authorize` dipanggil sebelum tiap rename/hapus; `Err` menghentikan
    /// panggilan (yang sudah terbit tetap terbit dan tercatat di `outcomes`).
    /// `Conflict` (nama terpakai atau nama cadangan `.tetituts-`) bukan status
    /// akhir: entri tetap di staging. Volume tanpa rename eksklusif mengembalikan
    /// `Unsupported`, dan entri tetap pending. Galat I/O lain = `Failed` (pohon staging
    /// entri dihapus). Setelah semua entri berstatus akhir staging dihapus.
    /// Kembalian: hasil entri yang disentuh panggilan ini, urut manifest.
    /// Di Windows, entri sibuk juga tetap di staging sebagai konflik.
    /// Symlink atau junction di staging dihapus sebagai link dan berstatus Failed.
    pub fn publish_entries(
        &mut self,
        actions: &[(u32, PublishAction)],
        authorize: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Vec<(u32, PublishOutcome)>> {
        self.publish_entries_with(actions, authorize, Stage::entry_mover())
    }

    pub(super) fn publish_entries_with(
        &mut self,
        actions: &[(u32, PublishAction)],
        mut authorize: impl FnMut() -> io::Result<()>,
        mut rename: impl FnMut(&Stage, &str, &str) -> io::Result<()>,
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
                    if renamed.is_none()
                        && target
                            .get(..10)
                            .is_some_and(|p| p.eq_ignore_ascii_case(".tetituts-"))
                    {
                        PublishOutcome::Conflict
                    } else {
                        authorize()?;
                        match rename(&self.stage, name, target) {
                            Ok(()) => PublishOutcome::Published { renamed },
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
