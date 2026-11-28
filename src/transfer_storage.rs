//! Receive a verified transfer in a fresh staging directory on its destination volume.
//!
//! A whole manifest is published under one locally selected folder name. The
//! destination must be a trusted, user-owned directory with no symlink components
//! and no write access for other users (including through ACLs). Operations use
//! a pinned directory descriptor, so replacing its pathname cannot redirect them.
//! This assumes local processes with the same OS identity are trusted.
//! Publishing requires exclusive rename support from macOS or Linux and the volume.
//!
//! Keep the same receiver for a recoverable disconnect. The caller must authenticate
//! the peer and bind the original destination, offer, manifest and hashes before
//! resuming. Cross-process resume would require a persisted journal and verification
//! of the staged prefix before any further writes.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceivePosition {
    /// Index in the validated manifest, including any preceding directories.
    pub file_index: usize,
    pub offset: u64,
}

pub const MAX_CHUNK_BYTES: usize = 64 * 1024;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::Receiver;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub use unsupported::Receiver;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::{ReceivePosition, MAX_CHUNK_BYTES};
    use crate::transfer_manifest::{
        validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_ENTRIES,
    };
    use ring::{
        digest::{Context, SHA256},
        rand::{SecureRandom, SystemRandom},
    };
    use rustix::{
        fd::OwnedFd,
        fs::{
            fstat, mkdirat, openat, renameat_with, statat, unlinkat, AtFlags, Dir, Mode, OFlags,
            RenameFlags, Stat, CWD,
        },
        io::Errno,
        process::geteuid,
    };
    use std::{
        collections::BTreeSet,
        fs::File,
        io::{self, ErrorKind, Write},
        path::{Component, Path},
    };

    const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    struct Stage {
        destination: OwnedFd,
        directory: OwnedFd,
        name: String,
        published: bool,
        cleaned: bool,
    }

    impl Stage {
        fn create(destination: &Path) -> io::Result<Self> {
            if !destination.is_absolute() {
                return Err(input("destination must be an absolute path"));
            }
            let mut directory = openat(CWD, "/", DIRECTORY_FLAGS, Mode::empty())?;
            for component in destination.components().skip(1) {
                let Component::Normal(name) = component else {
                    return Err(input("invalid destination path component"));
                };
                directory = openat(&directory, name, DIRECTORY_FLAGS, Mode::empty())?;
            }
            let metadata = fstat(&directory)?;
            if metadata.st_uid != geteuid().as_raw() || metadata.st_mode & 0o022 != 0 {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "destination must be user-owned and writable only by its owner",
                ));
            }

            let mut random = [0; 16];
            SystemRandom::new()
                .fill(&mut random)
                .map_err(|_| io::Error::other("could not generate a staging name"))?;
            let name = format!(".tetituts-{:032x}", u128::from_be_bytes(random));
            mkdirat(&directory, name.as_str(), Mode::RWXU)?;
            let staging = match openat(&directory, name.as_str(), DIRECTORY_FLAGS, Mode::empty()) {
                Ok(staging) => staging,
                Err(error) => {
                    let _ = unlinkat(&directory, name.as_str(), AtFlags::REMOVEDIR);
                    return Err(error.into());
                }
            };
            Ok(Self {
                destination: directory,
                directory: staging,
                name,
                published: false,
                cleaned: false,
            })
        }

        fn clean(&mut self) -> io::Result<()> {
            if self.cleaned {
                return Ok(());
            }
            clear_directory(&self.directory)?;
            self.check_name()?;
            unlinkat(&self.destination, self.name.as_str(), AtFlags::REMOVEDIR)?;
            self.cleaned = true;
            Ok(())
        }

        fn check_name(&self) -> io::Result<Stat> {
            let opened = fstat(&self.directory)?;
            let named = statat(
                &self.destination,
                self.name.as_str(),
                AtFlags::SYMLINK_NOFOLLOW,
            )?;
            if (opened.st_dev, opened.st_ino) != (named.st_dev, named.st_ino) {
                return Err(io::Error::other("staging directory was moved or replaced"));
            }
            Ok(opened)
        }

        fn publish(&mut self, name: &str) -> io::Result<()> {
            // An existing entry can be an alias of the staging name itself.
            // Reject this no-op explicitly. Exclusive rename handles all conflicts.
            let staging = self.check_name()?;
            match statat(&self.destination, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(existing)
                    if (existing.st_dev, existing.st_ino) == (staging.st_dev, staging.st_ino) =>
                {
                    return Err(ErrorKind::AlreadyExists.into());
                }
                Ok(_) | Err(Errno::NOENT) => {}
                Err(error) => return Err(error.into()),
            }
            renameat_with(
                &self.destination,
                self.name.as_str(),
                &self.destination,
                name,
                RenameFlags::NOREPLACE,
            )?;
            self.published = true;
            Ok(())
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            if !self.published {
                let _ = self.clean();
            }
        }
    }

    fn clear_directory(directory: &OwnedFd) -> io::Result<()> {
        for entry in Dir::read_from(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            // Try removal as a leaf first, including symlinks. Open only a
            // directory with no-follow if the leaf operation cannot remove it.
            match unlinkat(directory, name, AtFlags::empty()) {
                Ok(()) => continue,
                Err(Errno::ISDIR | Errno::PERM) => {}
                Err(error) => return Err(error.into()),
            }
            let subdirectory = openat(directory, name, DIRECTORY_FLAGS, Mode::empty())?;
            clear_directory(&subdirectory)?;
            unlinkat(directory, name, AtFlags::REMOVEDIR)?;
        }
        Ok(())
    }

    fn with_parent<T>(
        root: &OwnedFd,
        path: &str,
        operation: impl FnOnce(&OwnedFd, &str) -> io::Result<T>,
    ) -> io::Result<T> {
        let Some((parent, name)) = path.rsplit_once('/') else {
            return operation(root, path);
        };
        let mut directory = None;
        for component in parent.split('/') {
            directory = Some(openat(
                directory.as_ref().unwrap_or(root),
                component,
                DIRECTORY_FLAGS,
                Mode::empty(),
            )?);
        }
        operation(directory.as_ref().unwrap_or(root), name)
    }

    fn open_file(root: &OwnedFd, path: &str, flags: OFlags) -> io::Result<File> {
        with_parent(root, path, |parent, name| {
            let fd = openat(
                parent,
                name,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )?;
            Ok(File::from(fd))
        })
    }

    fn input(message: &'static str) -> io::Error {
        io::Error::new(ErrorKind::InvalidInput, message)
    }

    struct ActiveFile {
        file: File,
        offset: u64,
        digest: Context,
    }

    /// One receiving transaction, with at most one active file at a time.
    pub struct Receiver {
        manifest: ValidatedManifest,
        hashes: Vec<[u8; 32]>,
        file_index: usize,
        hash_index: usize,
        stage: Stage,
        active: Option<ActiveFile>,
        failed: bool,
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
            let stage = Stage::create(destination)?;
            // Parents sort before children. Create each distinct manifest spelling
            // exclusively so case/Unicode aliases supplied by the volume collide.
            for path in directories {
                with_parent(&stage.directory, path, |parent, name| {
                    mkdirat(parent, name, Mode::RWXU)?;
                    Ok(())
                })?;
            }
            for entry in manifest
                .entries()
                .iter()
                .filter(|entry| entry.kind == EntryKind::File)
            {
                open_file(
                    &stage.directory,
                    &entry.path,
                    OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY,
                )?;
            }
            let mut receiver = Self {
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
                    let file = open_file(&self.stage.directory, &entry.path, OFlags::WRONLY)?;
                    let digest = Context::new(&SHA256);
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
            if bytes.is_empty()
                || bytes.len() > MAX_CHUNK_BYTES
                || self.position() != Some(position)
            {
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
            if self.failed || self.stage.published || self.active.is_some() {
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

        /// Remove staged files and report a cleanup error to the caller.
        pub fn cancel(mut self) -> io::Result<()> {
            self.active = None;
            if self.stage.published {
                return Ok(());
            }
            self.stage.clean()
        }
    }

    fn check_digest(digest: Context, expected: &[u8; 32]) -> io::Result<()> {
        if digest.finish().as_ref() != expected {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "file SHA-256 mismatch",
            ));
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod unsupported {
    use super::ReceivePosition;
    use crate::transfer_manifest::ValidatedManifest;
    use std::{io, path::Path};

    /// Receiving requires a platform with a supported exclusive rename operation.
    pub struct Receiver {
        _private: (),
    }

    impl Receiver {
        pub fn begin(_: &Path, _: ValidatedManifest, _: Vec<[u8; 32]>, _: u64) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn position(&self) -> Option<ReceivePosition> {
            None
        }

        pub fn is_complete(&self) -> bool {
            false
        }

        pub fn write_chunk(&mut self, _: ReceivePosition, _: &[u8]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn publish(&mut self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn cancel(self) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::transfer_manifest::{
        validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_DEPTH, MAX_ENTRIES,
    };
    use ring::digest::{digest, SHA256};
    use std::{fs, io::ErrorKind, os::unix::fs::symlink, path::PathBuf};
    use tempfile::TempDir;

    fn destination() -> (TempDir, PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap();
        (temporary, path)
    }

    fn manifest(entries: &[(&str, EntryKind, u64)]) -> ValidatedManifest {
        validate(
            entries
                .iter()
                .map(|&(path, kind, size)| ManifestEntry {
                    path: path.into(),
                    kind,
                    size,
                })
                .collect(),
        )
        .unwrap()
    }

    fn hash(value: &[u8]) -> [u8; 32] {
        digest(&SHA256, value).as_ref().try_into().unwrap()
    }

    #[test]
    fn resumes_in_sequence_and_publishes_one_verified_tree() {
        let (_temporary, path) = destination();
        let offer = manifest(&[
            ("日本語/deeper/content", EntryKind::File, 6),
            ("日本語/empty", EntryKind::File, 0),
            ("empty-dir", EntryKind::Directory, 0),
        ]);
        let mut receiver =
            Receiver::begin(&path, offer, vec![hash(b"abcdef"), hash(b"")], 6).unwrap();
        let first = receiver.position().unwrap();
        receiver.write_chunk(first, b"abc").unwrap();
        assert_eq!(
            receiver.publish("received").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert!(receiver.write_chunk(first, b"abc").is_err());
        let resumed = receiver.position().unwrap();
        assert_eq!(resumed.offset, 3);
        assert!(receiver.write_chunk(resumed, b"defg").is_err());
        receiver.write_chunk(resumed, b"def").unwrap();
        assert_eq!(receiver.position(), None);
        assert!(!path.join("received").exists());

        // An entry created after begin must remain intact.
        fs::write(path.join("received"), b"existing").unwrap();
        assert_eq!(
            receiver.publish("received").unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(path.join("received")).unwrap(), b"existing");
        fs::create_dir(path.join("existing-folder")).unwrap();
        assert_eq!(
            receiver.publish("existing-folder").unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        receiver.publish("chosen-folder").unwrap();
        let published = path.join("chosen-folder");
        assert_eq!(
            fs::read(published.join("日本語/deeper/content")).unwrap(),
            b"abcdef"
        );
        assert_eq!(fs::read(published.join("日本語/empty")).unwrap(), b"");
        assert!(published.join("empty-dir").is_dir());
        assert_eq!(fs::read_dir(path).unwrap().count(), 3);
    }

    #[test]
    fn rejects_invalid_quota_digest_and_cleans_cancelled_receives() {
        let (_temporary, path) = destination();
        let offer = manifest(&[("nested/content", EntryKind::File, 4)]);
        assert!(Receiver::begin(&path, offer.clone(), vec![hash(b"data")], 3).is_err());
        assert!(Receiver::begin(&path, offer.clone(), vec![], 4).is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

        let mut cancelled = Receiver::begin(&path, offer.clone(), vec![hash(b"data")], 4).unwrap();
        cancelled
            .write_chunk(cancelled.position().unwrap(), b"dat")
            .unwrap();
        cancelled.cancel().unwrap();
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

        let mut corrupt = Receiver::begin(&path, offer, vec![hash(b"data")], 4).unwrap();
        assert_eq!(
            corrupt
                .write_chunk(corrupt.position().unwrap(), b"fail")
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert!(corrupt.publish("unexpected").is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

        let offer = manifest(&[
            ("verified", EntryKind::File, 4),
            ("corrupt", EntryKind::File, 4),
        ]);
        let mut receiver =
            Receiver::begin(&path, offer, vec![hash(b"data"), hash(b"data")], 8).unwrap();
        receiver
            .write_chunk(receiver.position().unwrap(), b"data")
            .unwrap();
        assert!(receiver
            .write_chunk(receiver.position().unwrap(), b"fail")
            .is_err());
        assert!(receiver.publish("unexpected").is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    }

    #[test]
    fn bounds_implicit_directories_before_opening_destination() {
        let suffix = "/x".repeat(MAX_DEPTH - 1);
        let entries = (0..=MAX_ENTRIES / MAX_DEPTH)
            .map(|index| ManifestEntry {
                path: format!("branch-{index}{suffix}"),
                kind: EntryKind::File,
                size: 0,
            })
            .collect();
        let offer = validate(entries).unwrap();
        let (_temporary, path) = destination();
        let result = Receiver::begin(
            &path.join("missing-destination"),
            offer,
            vec![hash(b""); MAX_ENTRIES / MAX_DEPTH + 1],
            0,
        );
        assert_eq!(result.err().unwrap().kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn rejects_links_and_stays_with_the_selected_directory_handle() {
        let (_temporary, path) = destination();
        let selected = path.join("selected");
        let moved = path.join("moved");
        let outside = path.join("outside");
        fs::create_dir(&selected).unwrap();
        fs::create_dir(&outside).unwrap();

        let offer = manifest(&[("folder", EntryKind::Directory, 0)]);
        let mut receiver = Receiver::begin(&selected, offer.clone(), vec![], 0).unwrap();
        fs::rename(&selected, &moved).unwrap();
        symlink(&outside, &selected).unwrap();
        assert!(Receiver::begin(&selected, offer, vec![], 0).is_err());

        symlink(&outside, moved.join("occupied")).unwrap();
        assert_eq!(
            receiver.publish("occupied").unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        receiver.publish("verified").unwrap();
        assert!(moved.join("verified/folder").is_dir());
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }

    #[test]
    fn rejects_aliases_on_volumes_that_equate_unicode_spellings() {
        let (_temporary, path) = destination();
        fs::create_dir(path.join("caf\u{e9}")).unwrap();
        let normalizes = path.join("cafe\u{301}").exists();
        fs::remove_dir(path.join("caf\u{e9}")).unwrap();

        let offer = manifest(&[
            ("caf\u{e9}/one", EntryKind::File, 0),
            ("cafe\u{301}/two", EntryKind::File, 0),
        ]);
        let receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0);
        if normalizes {
            assert!(receiver.is_err());
        } else {
            receiver.unwrap().cancel().unwrap();
        }
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }
}
