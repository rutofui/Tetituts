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
//! of the staged prefix before any further writes. Resume therefore applies only to
//! direct transfers; a relayed transfer cannot be resumed.
//!
//! Bagian WS-15 (semua murni, tanpa `net`):
//! - `Receiver::publish_entries` menerbitkan per entri tingkat atas (rename tanpa
//!   menimpa), dengan hasil akhir per entri dan entri konflik tetap di staging;
//! - `prepare_receive_dir` menyiapkan folder penerimaan yang aman;
//! - `Cache` adalah cache privat berkuota untuk copy/paste file.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceivePosition {
    /// Index in the validated manifest, including any preceding directories.
    pub file_index: usize,
    pub offset: u64,
}

pub const MAX_CHUNK_BYTES: usize = 64 * 1024;

/// Keputusan untuk satu entri tingkat atas saat `Receiver::publish_entries`.
/// `Keep` = terbitkan dengan nama aslinya (juga dipakai untuk `EntryAction::Retry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishAction {
    Keep,
    Rename(String),
    Skip,
}

/// Hasil satu entri tingkat atas dari `Receiver::publish_entries`.
/// `Conflict` bukan status akhir: entri tetap di staging sampai diputuskan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    Published { renamed: Option<String> },
    Skipped,
    Conflict,
    Failed,
}

/// Nama terbitan (`PublishAction::Rename`) yang sah: satu komponen menurut aturan
/// manifest, bukan `.`/`..`, dan bukan awalan cadangan `.tetituts-`. Murni (semua
/// platform), dipakai `Receiver::publish_entries` dan `TransferMgr::resolve`.
pub fn validate_publish_name(name: &str) -> io::Result<()> {
    use crate::transfer_manifest::{validate, EntryKind, ManifestEntry};
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid publication name");
    if name.contains('/')
        || matches!(name, "." | "..")
        || name
            .get(..10)
            .is_some_and(|p| p.eq_ignore_ascii_case(".tetituts-"))
    {
        return Err(invalid());
    }
    validate(vec![ManifestEntry {
        path: name.to_owned(),
        kind: EntryKind::Directory,
        size: 0,
    }])
    .map_err(|_| invalid())?;
    Ok(())
}

/// Menyiapkan folder penerimaan. Jalur dikanonikalisasi dan harus berupa
/// direktori yang ada. Bila direktori itu milik pengguna saat ini dan tidak dapat
/// ditulis grup/lainnya (`mode & 0o022 == 0`), jalur kanoniknya dikembalikan apa
/// adanya. Bila tidak, dipakai (atau dibuat) subfolder `Tetituts` bermode 0700:
/// subfolder yang sudah ada harus direktori sungguhan (bukan symlink) milik
/// pengguna (mode longgar di-chmod ke 0700), selain itu `PermissionDenied`.
/// Hasilnya diterima `Receiver::begin`. Non-Unix (selain Linux/macOS): hanya
/// kanonikalisasi dan pemeriksaan direktori; tidak ada pemeriksaan kepemilikan.
pub fn prepare_receive_dir(path: &Path) -> io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    if !canonical.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "receive folder must be an existing directory",
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        if private::is_safe_destination(&canonical)? {
            return Ok(canonical);
        }
        let sub = canonical.join("Tetituts");
        private::ensure_private_dir(&sub)?;
        sub.canonicalize()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Ok(canonical)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod private {
    use rustix::{
        fs::{fchmod, fstat, mkdirat, openat, Mode, OFlags, CWD},
        process::geteuid,
    };
    use std::{
        fs,
        io::{self, ErrorKind},
        path::Path,
    };

    const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    /// Milik pengguna saat ini dan tidak dapat ditulis pihak lain.
    pub fn is_safe_destination(path: &Path) -> io::Result<bool> {
        let fd = openat(CWD, path, DIRECTORY_FLAGS, Mode::empty())?;
        let metadata = fstat(&fd)?;
        Ok(metadata.st_uid == geteuid().as_raw() && metadata.st_mode & 0o022 == 0)
    }

    /// Membuat (bila belum ada) direktori bermode 0700 milik pengguna. Yang sudah
    /// ada harus direktori sungguhan milik pengguna; modenya dipaksa ke 0700.
    pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "private directory must not be a symlink",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let name = path
                    .file_name()
                    .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
                let parent = path
                    .parent()
                    .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
                let parent_fd = openat(CWD, parent, DIRECTORY_FLAGS, Mode::empty())?;
                match mkdirat(&parent_fd, name, Mode::RWXU) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error),
        }
        let fd = openat(CWD, path, DIRECTORY_FLAGS, Mode::empty()).map_err(|error| {
            if error == rustix::io::Errno::LOOP {
                io::Error::new(
                    ErrorKind::PermissionDenied,
                    "private directory is a symlink",
                )
            } else {
                error.into()
            }
        })?;
        let metadata = fstat(&fd)?;
        if metadata.st_uid != geteuid().as_raw() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "private directory must be owned by the current user",
            ));
        }
        if metadata.st_mode & 0o777 != 0o700 {
            fchmod(&fd, Mode::RWXU)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod private {
    use std::{
        fs,
        io::{self, ErrorKind},
        path::Path,
    };

    /// Membuat (bila belum ada) direktori privat. Yang sudah ada harus direktori
    /// sungguhan, bukan symlink/junction (reparse point name-surrogate; placeholder
    /// awan/dedup diterima).
    /// Batas: ACL tidak diperketat (belum diuji di Windows nyata; DACL salah bisa
    /// mengunci pemilik). Privasi bergantung pada ACL warisan induknya.
    pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "private directory must be a real directory, not a symlink or junction",
            ));
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod private {
    use std::{io, path::Path};

    pub fn ensure_private_dir(_: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Masa tenggang minimum setelah referensi clipboard dilepas.
pub const CACHE_GRACE: Duration = Duration::from_secs(600);
/// Usia maksimum mutlak entri cache (juga untuk entri yang masih dirujuk).
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

struct CacheEntry {
    path: PathBuf,
    bytes: u64,
    created: Instant,
    released: Option<Instant>,
}

/// Cache privat untuk copy/paste file, berkuota. Aturan:
/// - `open` membuat direktori privat 0700 milik pengguna (bukan symlink; mode
///   longgar milik sendiri di-chmod ke 0700) dan menghapus seluruh sisa isinya dari
///   proses sebelumnya; tidak ada resume lintas proses.
/// - `reserve(key, bytes, now)` membuat subdirektori privat 0700 bernama hex `key`
///   dan menghitung `bytes` terhadap kuota. Kunci ganda: `AlreadyExists`. Bila total
///   melebihi kuota, dijalankan penggusuran (entri lepas yang masa tenggangnya
///   lewat, tertua dulu, dan batas usia mutlak); bila tetap melebihi: galat
///   `QuotaExceeded` "cache quota exceeded". Jalur hasilnya dipakai sebagai
///   `destination` `Receiver::begin`.
/// - `release(key, now)`: referensi clipboard dilepas; entri boleh dihapus paling
///   cepat `now + CACHE_GRACE` (rilis berulang tidak memundurkan/memajukan tenggat
///   pertama). `retain(key)` membatalkan pelepasan.
/// - `revoke(key)`: hapus segera apa pun statusnya (pencabutan izin).
/// - `sweep(now)`: (1) entri APA PUN, termasuk yang masih dirujuk, dengan usia
///   (sejak `reserve`) lebih dari `CACHE_MAX_AGE` dihapus (batas mutlak); (2) bila
///   total melebihi kuota, entri lepas yang tenggangnya lewat (`now >= released +
///   CACHE_GRACE`) dihapus tertua dulu sampai total <= kuota. Entri lepas tidak
///   pernah dihapus sebelum tenggangnya lewat kecuali oleh `revoke`, dan entri yang
///   masih dirujuk tidak pernah digusur karena kuota.
/// - Pemakaian (`usage`) = jumlah `bytes` yang dipesan.
///
/// Hanya Linux/macOS; platform lain: `open` mengembalikan `Unsupported`.
pub struct Cache {
    dir: PathBuf,
    quota: u64,
    entries: HashMap<[u8; 16], CacheEntry>,
}

impl Cache {
    pub fn open(dir: &Path, quota_bytes: u64) -> io::Result<Cache> {
        if let Some(parent) = dir.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        private::ensure_private_dir(dir)?;
        let dir = dir.canonicalize()?;
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                let removed = std::fs::remove_file(&path);
                // Di Windows, tautan direktori/junction melaporkan is_dir() == false tetapi harus dihapus dengan remove_dir.
                #[cfg(windows)]
                let removed = removed.or_else(|e| std::fs::remove_dir(&path).map_err(|_| e));
                removed?;
            }
        }
        Ok(Cache {
            dir,
            quota: quota_bytes,
            entries: HashMap::new(),
        })
    }

    pub fn reserve(&mut self, key: [u8; 16], bytes: u64, now: Instant) -> io::Result<PathBuf> {
        if self.entries.contains_key(&key) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "cache key already reserved",
            ));
        }
        let exceeded = || io::Error::new(io::ErrorKind::QuotaExceeded, "cache quota exceeded");
        if bytes > self.quota {
            return Err(exceeded());
        }
        if self.usage().saturating_add(bytes) > self.quota {
            let evict_err = self.evict(now, bytes).err();
            if self.usage().saturating_add(bytes) > self.quota {
                return Err(evict_err.unwrap_or_else(exceeded));
            }
        }
        let path = self.dir.join(format!("{:032x}", u128::from_be_bytes(key)));
        private::ensure_private_dir(&path)?;
        self.entries.insert(
            key,
            CacheEntry {
                path: path.clone(),
                bytes,
                created: now,
                released: None,
            },
        );
        Ok(path)
    }

    pub fn release(&mut self, key: [u8; 16], now: Instant) {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.released.get_or_insert(now);
        }
    }

    pub fn retain(&mut self, key: [u8; 16]) {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.released = None;
        }
    }

    pub fn revoke(&mut self, key: [u8; 16]) -> io::Result<()> {
        self.remove(key)
    }

    pub fn sweep(&mut self, now: Instant) -> io::Result<()> {
        self.evict(now, 0)
    }

    pub fn usage(&self) -> u64 {
        self.entries.values().map(|entry| entry.bytes).sum()
    }

    pub fn path(&self, key: [u8; 16]) -> Option<PathBuf> {
        self.entries.get(&key).map(|entry| entry.path.clone())
    }

    pub fn contains(&self, key: [u8; 16]) -> bool {
        self.entries.contains_key(&key)
    }

    fn remove(&mut self, key: [u8; 16]) -> io::Result<()> {
        let Some(entry) = self.entries.get(&key) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(&entry.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.entries.remove(&key);
        Ok(())
    }

    /// Hapus entri melewati batas usia, lalu gusur entri lepas (tenggang lewat,
    /// tertua dulu) sampai `usage + extra <= quota`. Galat pertama dikembalikan
    /// setelah semua kandidat dicoba.
    fn evict(&mut self, now: Instant, extra: u64) -> io::Result<()> {
        let mut first_error = None;
        let mut note = |result: io::Result<()>| {
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        };
        let expired: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| now.saturating_duration_since(entry.created) > CACHE_MAX_AGE)
            .map(|(&key, _)| key)
            .collect();
        for key in expired {
            note(self.remove(key));
        }
        if self.usage().saturating_add(extra) > self.quota {
            let mut candidates: Vec<_> = self
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .released
                        .is_some_and(|at| now.saturating_duration_since(at) >= CACHE_GRACE)
                })
                .map(|(&key, entry)| (entry.created, key))
                .collect();
            candidates.sort();
            for (_, key) in candidates {
                if self.usage().saturating_add(extra) <= self.quota {
                    break;
                }
                note(self.remove(key));
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(all(feature = "net", any(target_os = "macos", target_os = "linux")))]
pub(crate) use unix::remove_recorded_stage;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn new_stage_name() -> io::Result<String> {
    let mut random = [0; 16];
    getrandom::fill(&mut random)
        .map_err(|_| io::Error::other("could not generate a staging name"))?;
    Ok(format!(".tetituts-s2-{:032x}", u128::from_be_bytes(random)))
}

/// Volume, file identifier, and creation time of the pinned destination and stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct StageIdentity {
    parent: [u64; 3],
    stage: [u64; 3],
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::Receiver;

#[cfg(all(windows, feature = "net"))]
pub(crate) use win::remove_recorded_stage;
#[cfg(windows)]
pub use win::{move_durable, Receiver};

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub use unsupported::Receiver;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::{PublishAction, PublishOutcome, ReceivePosition, MAX_CHUNK_BYTES};
    use crate::transfer_manifest::{
        validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_ENTRIES,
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
    use sha2::{Digest, Sha256};
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        fs::File,
        io::{self, ErrorKind, Write},
        path::{Component, Path},
    };

    const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    fn open_destination(destination: &Path) -> io::Result<OwnedFd> {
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

        Ok(directory)
    }

    fn file_id(fd: &OwnedFd) -> io::Result<[u64; 3]> {
        use std::os::unix::fs::MetadataExt;
        let meta = File::from(fd.try_clone()?).metadata()?;
        let birth = meta
            .created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        Ok([meta.dev(), meta.ino(), birth])
    }

    #[cfg(feature = "net")]
    pub(crate) fn remove_recorded_stage(
        destination: &Path,
        name: &str,
        expected: super::StageIdentity,
    ) -> io::Result<()> {
        let destination = open_destination(destination)?;
        let directory = openat(&destination, name, DIRECTORY_FLAGS, Mode::empty())?;
        let mut stage = Stage {
            destination,
            directory,
            name: name.to_owned(),
            published: true,
            cleaned: false,
        };
        if expected.stage[1] == 0 || expected.stage[2] == 0 || stage.identity()? != expected {
            return Err(io::Error::other("recorded staging identity changed"));
        }
        stage.clean()?;
        rustix::fs::fsync(&stage.destination)?;
        Ok(())
    }

    pub(super) struct Stage {
        destination: OwnedFd,
        directory: OwnedFd,
        name: String,
        published: bool,
        cleaned: bool,
    }

    fn rename_exclusively(
        from: &OwnedFd,
        name: &str,
        to: &OwnedFd,
        target: &str,
    ) -> rustix::io::Result<()> {
        renameat_with(from, name, to, target, RenameFlags::NOREPLACE)
    }

    fn rename_error(error: Errno) -> io::Error {
        if matches!(error, Errno::INVAL | Errno::NOSYS)
            || error == Errno::NOTSUP
            || error == Errno::OPNOTSUPP
        {
            io::Error::new(
                ErrorKind::Unsupported,
                "This volume does not support saving a transfer without replacing existing files.",
            )
        } else {
            error.into()
        }
    }

    impl Stage {
        fn identity(&self) -> io::Result<super::StageIdentity> {
            Ok(super::StageIdentity {
                parent: file_id(&self.destination)?,
                stage: file_id(&self.directory)?,
            })
        }

        pub(super) fn create(destination: &Path, name: String) -> io::Result<Self> {
            let directory = open_destination(destination)?;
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
            rename_exclusively(
                &self.destination,
                self.name.as_str(),
                &self.destination,
                name,
            )
            .map_err(rename_error)?;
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

    /// macOS: tandai berkas dari peer dengan xattr `com.apple.quarantine` agar
    /// Gatekeeper memeriksa pembukaan pertamanya seperti berkas unduhan. Format
    /// `flag;waktu-hex;agen;`. Gagal diabaikan (sistem berkas tanpa xattr).
    #[cfg(target_os = "macos")]
    pub(super) fn quarantine(file: &File) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let value = format!("0081;{secs:08x};Tetituts;");
        let _ = rustix::fs::fsetxattr(
            file,
            "com.apple.quarantine",
            value.as_bytes(),
            rustix::fs::XattrFlags::empty(),
        );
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

    /// Hapus satu entri (berkas, symlink, atau pohon direktori) tanpa mengikuti symlink.
    fn remove_entry(directory: &OwnedFd, name: &str) -> io::Result<()> {
        match unlinkat(directory, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => return Ok(()),
            Err(Errno::ISDIR | Errno::PERM) => {}
            Err(error) => return Err(error.into()),
        }
        let subdirectory = openat(directory, name, DIRECTORY_FLAGS, Mode::empty())?;
        clear_directory(&subdirectory)?;
        unlinkat(directory, name, AtFlags::REMOVEDIR)?;
        Ok(())
    }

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

    fn input(message: &'static str) -> io::Error {
        io::Error::new(ErrorKind::InvalidInput, message)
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
        stage: Stage,
        active: Option<ActiveFile>,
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
                    let file = open_file(&self.stage.directory, &entry.path, OFlags::WRONLY)?;
                    #[cfg(target_os = "macos")]
                    quarantine(&file);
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
            if self.failed || self.stage.published || self.active.is_some() || self.entries_started
            {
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
        pub fn publish_entries(
            &mut self,
            actions: &[(u32, PublishAction)],
            authorize: impl FnMut() -> io::Result<()>,
        ) -> io::Result<Vec<(u32, PublishOutcome)>> {
            self.publish_entries_with(actions, authorize, rename_exclusively)
        }

        pub(super) fn publish_entries_with(
            &mut self,
            actions: &[(u32, PublishAction)],
            mut authorize: impl FnMut() -> io::Result<()>,
            rename: impl Fn(&OwnedFd, &str, &OwnedFd, &str) -> rustix::io::Result<()>,
        ) -> io::Result<Vec<(u32, PublishOutcome)>> {
            if self.failed || self.stage.published || self.active.is_some() {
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
                        match remove_entry(&self.stage.directory, name) {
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
                            match rename(
                                &self.stage.directory,
                                name,
                                &self.stage.destination,
                                target,
                            )
                            .map_err(rename_error)
                            {
                                Ok(()) => PublishOutcome::Published { renamed },
                                Err(e)
                                    if e.kind() == ErrorKind::AlreadyExists
                                        || e.kind() == ErrorKind::DirectoryNotEmpty =>
                                {
                                    PublishOutcome::Conflict
                                }
                                // No atomic no-replace move is available on this volume.
                                // Keep this verified entry pending for its owner's cleanup or retry.
                                Err(e) if e.kind() == ErrorKind::Unsupported => return Err(e),
                                Err(_) => {
                                    let _ = remove_entry(&self.stage.directory, name);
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
}

/// Logika Windows yang murni (tanpa FFI): dites di host.
#[cfg(any(windows, test))]
mod winpure {
    use std::path::{Path, PathBuf};

    const ERROR_FILE_EXISTS: i32 = 80;
    const ERROR_ALREADY_EXISTS: i32 = 183;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;

    /// Jeda (ms) antar percobaan ulang pindah satu entri: total 1550 ms, 5 percobaan ulang.
    pub const MOVE_RETRY_DELAYS_MS: [u64; 5] = [50, 100, 200, 400, 800];

    /// Anggaran total jeda coba ulang per panggilan `publish`, untuk SEMUA entri bersama:
    /// banyak entri yang terkunci tidak menahan utas `xfer-publish` N × 1,55 s.
    pub const MOVE_RETRY_BUDGET_MS: u64 = 2000;

    /// Jeda sebelum percobaan ulang ke-`attempt` (0-based), dipotong ke sisa `budget` lalu
    /// dikurangkan darinya; `None` = berhenti (jadwal atau anggaran habis).
    pub fn take_retry_delay(attempt: usize, budget: &mut u64) -> Option<u64> {
        let ms = (*MOVE_RETRY_DELAYS_MS.get(attempt)?).min(*budget);
        if ms == 0 {
            return None;
        }
        *budget -= ms;
        Some(ms)
    }

    /// Galat pindah yang lazim sesaat (pemindai AV/pengindeks memegang berkas):
    /// dicoba ulang, dan bila menetap data TETAP di staging (tidak dihapus).
    pub fn is_transient_code(code: i32) -> bool {
        matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
    }

    /// Kode galat Win32 "nama tujuan sudah ada" untuk `MoveFileExW` tanpa menimpa.
    pub fn is_exists_code(code: i32) -> bool {
        matches!(code, ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS)
    }

    /// Galat pindah yang membiarkan entri tetap di staging (`Conflict`, dapat dicoba lagi);
    /// kode lain berarti entri dihapus (`Failed`).
    pub fn keeps_staged_code(code: i32) -> bool {
        is_exists_code(code) || is_transient_code(code)
    }

    /// Jalur manifest ('/') menjadi jalur relatif per komponen di bawah `base`.
    pub fn join_manifest(base: &Path, path: &str) -> PathBuf {
        let mut out = base.to_path_buf();
        out.extend(path.split('/'));
        out
    }

    /// Jalur UTF-16 siap `MoveFileExW`: jalur panjang (>= 240 unit) diberi awalan
    /// `\\?\` (UNC: `\\?\UNC\`) agar tidak terkena batas MAX_PATH. Jalur yang sudah
    /// berawalan `\\?\` atau `\\.\` dan jalur pendek tidak diubah. Hasil berakhir NUL.
    pub fn wide_path(path: &[u16]) -> Vec<u16> {
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let bs = u16::from(b'\\');
        let mut out = if path.len() < 240
            || path.starts_with(&units(r"\\?\"))
            || path.starts_with(&units(r"\\.\"))
        {
            path.to_vec()
        } else if path.starts_with(&[bs, bs]) {
            let mut v = units(r"\\?\UNC\");
            v.extend_from_slice(&path[2..]);
            v
        } else {
            let mut v = units(r"\\?\");
            v.extend_from_slice(path);
            v
        };
        out.push(0);
        out
    }
}

#[cfg(windows)]
mod win {
    use super::winpure::{
        is_transient_code, join_manifest, keeps_staged_code, take_retry_delay, wide_path,
        MOVE_RETRY_BUDGET_MS,
    };
    use super::{PublishAction, PublishOutcome, ReceivePosition, MAX_CHUNK_BYTES};
    use crate::transfer_manifest::{
        validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_ENTRIES,
    };
    use sha2::{Digest, Sha256};
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        fs::{self, File, OpenOptions},
        io::{self, ErrorKind, Write},
        os::windows::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
        path::{Component, Path, PathBuf},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_WRITE_THROUGH,
    };

    // Batas yang tersisa, belum terbukti di Windows nyata (GF-WIN.9):
    // - Windows tidak punya `openat`: operasi bernama lewat jalur penuh. TOCTOU
    //   dikurangi dengan menahan handle direktori tujuan dan staging TANPA
    //   `FILE_SHARE_DELETE`, sehingga keduanya (dan induknya) tak bisa diganti nama
    //   atau dihapus selama transaksi. Komponen jalur dicek reparse point SETELAH
    //   handle ditahan. Isi staging (subdirektori) tidak dikunci: proses lokal
    //   berhak sama dipercaya (asumsi modul ini), seperti di Unix.
    // - Saat `publish` (pindah seluruh staging) handle staging dilepas sebentar.
    // - ACL tujuan tidak diperiksa/diperketat (lihat `private::ensure_private_dir`).
    // - Yang ditolak hanya symlink/junction (`file_type().is_symlink()`: reparse
    //   point name-surrogate); placeholder OneDrive/dedup diterima.

    fn input(message: &'static str) -> io::Error {
        io::Error::new(ErrorKind::InvalidInput, message)
    }

    /// Galat yang membiarkan entri tetap di staging (dapat dicoba lagi), bukan dihapus.
    fn keeps_staged(error: &io::Error) -> bool {
        error.kind() == ErrorKind::AlreadyExists
            || error.raw_os_error().is_some_and(keeps_staged_code)
    }

    /// `move_no_replace` dengan percobaan ulang bertahap untuk galat sesaat, memakai anggaran
    /// jeda bersama `budget` (ms) milik pemanggil.
    fn move_with_retry(from: &Path, to: &Path, budget: &mut u64) -> io::Result<()> {
        let mut attempt = 0;
        loop {
            match move_no_replace(from, to) {
                Err(error) if error.raw_os_error().is_some_and(is_transient_code) => {
                    match take_retry_delay(attempt, budget) {
                        Some(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                        None => return Err(error),
                    }
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// Pindah tanpa menimpa (tanpa `MOVEFILE_REPLACE_EXISTING`, tanpa
    /// `MOVEFILE_COPY_ALLOWED`: tidak pernah salin-lalu-hapus lintas volume).
    fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        // Pra-cek: pindah direktori ke nama yang ada tidak selalu memberi kode "ada".
        match fs::symlink_metadata(to) {
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        move_durable(from, to, false)
    }

    /// Commit a same-volume rename with Windows write-through semantics.
    pub fn move_durable(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
        use windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING;
        let flags = MOVEFILE_WRITE_THROUGH
            | if replace {
                MOVEFILE_REPLACE_EXISTING
            } else {
                0
            };
        let wide = |p: &Path| -> io::Result<Vec<u16>> {
            let units: Vec<_> = p.as_os_str().encode_wide().collect();
            if units.contains(&0) {
                return Err(input("path contains a NUL character"));
            }
            Ok(wide_path(&units))
        };
        let (from, to) = (wide(from)?, wide(to)?);
        // SAFETY: kedua buffer berakhir NUL dan hidup selama panggilan.
        let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Buka direktori untuk ditahan: tidak mengikuti reparse point, tanpa berbagi
    /// hapus/ganti nama; atributnya diperiksa lewat handle (bukan lewat nama).
    fn pin_directory(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
            || metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0
        {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "destination must be a real directory, not a symlink or junction",
            ));
        }
        Ok(file)
    }

    /// Tolak bila jalur atau komponen mana pun (kecuali awalan drive/akar) reparse point.
    fn reject_reparse_components(path: &Path) -> io::Result<()> {
        let mut current = PathBuf::new();
        for component in path.components() {
            match component {
                Component::Prefix(_) | Component::RootDir => current.push(component),
                Component::Normal(_) => {
                    current.push(component);
                    if fs::symlink_metadata(&current)?.file_attributes()
                        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                        != 0
                    {
                        return Err(io::Error::new(
                            ErrorKind::PermissionDenied,
                            "destination path contains a symlink or junction",
                        ));
                    }
                }
                _ => return Err(input("invalid destination path component")),
            }
        }
        Ok(())
    }

    /// Hapus satu entri tanpa mengikuti reparse point (link dihapus, targetnya tidak).
    fn remove_entry(path: &Path) -> io::Result<()> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        match (
            metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0,
            metadata.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0,
        ) {
            (true, true) => fs::remove_dir(path),
            (true, false) => fs::remove_dir_all(path),
            (false, _) => fs::remove_file(path),
        }
    }

    fn file_id(file: &File) -> io::Result<[u64; 3]> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the live handle, info is a writable output buffer.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok([
            u64::from(info.dwVolumeSerialNumber),
            u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
            u64::from(info.ftCreationTime.dwHighDateTime) << 32
                | u64::from(info.ftCreationTime.dwLowDateTime),
        ])
    }

    #[cfg(feature = "net")]
    pub(crate) fn remove_recorded_stage(
        destination: &Path,
        name: &str,
        expected: super::StageIdentity,
    ) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
            FILE_READ_ATTRIBUTES,
        };
        let parent = pin_directory(destination)?;
        let path = destination.join(name);
        let pin = OpenOptions::new()
            .access_mode(DELETE | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        reject_reparse_components(&path)?;
        if expected.stage[1] == 0
            || expected.stage[2] == 0
            || !pin.metadata()?.is_dir()
            || file_id(&parent)? != expected.parent
            || file_id(&pin)? != expected.stage
        {
            return Err(io::Error::other("recorded staging identity changed"));
        }
        for entry in fs::read_dir(&path)? {
            remove_entry(&entry?.path())?;
        }
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: pin owns the verified handle; info lives throughout the call.
        if unsafe {
            SetFileInformationByHandle(
                pin.as_raw_handle(),
                FileDispositionInfo,
                (&info as *const FILE_DISPOSITION_INFO).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) struct Stage {
        destination: PathBuf,
        // Penahan (tidak dibaca): menjaga tujuan/staging dari rename/hapus.
        _destination_pin: File,
        dir: PathBuf,
        pin: Option<File>,
        name: String,
        published: bool,
        cleaned: bool,
    }

    fn remove_with_retry(path: &Path) -> io::Result<()> {
        let mut budget = MOVE_RETRY_BUDGET_MS;
        let mut attempt = 0;
        loop {
            match remove_entry(path) {
                Err(error) if error.raw_os_error().is_some_and(is_transient_code) => {
                    match take_retry_delay(attempt, &mut budget) {
                        Some(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                        None => return Err(error),
                    }
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    impl Stage {
        fn identity(&self) -> io::Result<super::StageIdentity> {
            Ok(super::StageIdentity {
                parent: file_id(&self._destination_pin)?,
                stage: file_id(self.pin.as_ref().ok_or(io::ErrorKind::NotFound)?)?,
            })
        }

        pub(super) fn create(destination: &Path, name: String) -> io::Result<Self> {
            if !destination.is_absolute() {
                return Err(input("destination must be an absolute path"));
            }
            let destination_pin = pin_directory(destination)?;
            // Setelah penahanan: komponen induk tak bisa lagi diganti.
            reject_reparse_components(destination)?;

            let dir = destination.join(&name);
            fs::create_dir(&dir)?;
            let pin = match pin_directory(&dir) {
                Ok(pin) => pin,
                Err(error) => {
                    let _ = fs::remove_dir(&dir);
                    return Err(error);
                }
            };
            Ok(Self {
                destination: destination.to_path_buf(),
                _destination_pin: destination_pin,
                dir,
                pin: Some(pin),
                name,
                published: false,
                cleaned: false,
            })
        }

        fn clean(&mut self) -> io::Result<()> {
            if self.cleaned {
                return Ok(());
            }
            self.pin = None;
            remove_with_retry(&self.dir)?;
            self.cleaned = true;
            Ok(())
        }

        fn check_name(&self) -> io::Result<()> {
            if self.pin.is_none() {
                return Err(io::Error::other("staging directory is no longer pinned"));
            }
            Ok(())
        }

        fn publish(&mut self, name: &str) -> io::Result<()> {
            self.check_name()?;
            if name.eq_ignore_ascii_case(&self.name) {
                return Err(ErrorKind::AlreadyExists.into());
            }
            // Memindahkan direktori yang handlenya ditahan gagal: lepas dulu.
            self.pin = None;
            let mut budget = MOVE_RETRY_BUDGET_MS;
            let result = move_with_retry(&self.dir, &self.destination.join(name), &mut budget);
            match result {
                Ok(()) => {
                    self.published = true;
                    Ok(())
                }
                Err(error) => {
                    // Nama terpakai: transfer tetap tersedia untuk nama lain.
                    self.pin = pin_directory(&self.dir).ok();
                    Err(error)
                }
            }
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            if !self.published {
                let _ = self.clean();
            }
        }
    }

    /// Buka berkas staging tanpa mengikuti reparse point; handle diperiksa.
    fn open_file(path: &Path, create_new: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        if create_new {
            options.create_new(true);
        }
        let file = options.open(path)?;
        if file.metadata()?.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "staged file is a symlink",
            ));
        }
        Ok(file)
    }

    /// Entri tingkat atas manifest: (indeks, nama) urut indeks (sama dengan Unix).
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
        stage: Stage,
        active: Option<ActiveFile>,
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
            // Parents sort before children. `create_dir` fails when the name exists,
            // so case-insensitive aliases on the volume collide.
            for path in directories {
                fs::create_dir(join_manifest(&stage.dir, path))?;
            }
            for entry in manifest
                .entries()
                .iter()
                .filter(|entry| entry.kind == EntryKind::File)
            {
                open_file(&join_manifest(&stage.dir, &entry.path), true)?;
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
                    let file = open_file(&join_manifest(&self.stage.dir, &entry.path), false)?;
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
            if self.failed || self.stage.published || self.active.is_some() || self.entries_started
            {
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

        /// Kontrak sama dengan Unix: terbitkan per entri tingkat atas dengan pindah
        /// tanpa-menimpa; `Conflict` (nama terpakai atau awalan cadangan
        /// `.tetituts-`) tetap di staging; galat lain = `Failed` (pohon entri dihapus).
        /// Tambahan Windows: entri yang menjadi reparse point di staging tidak
        /// diterbitkan (dihapus sebagai link, `Failed`).
        pub fn publish_entries(
            &mut self,
            actions: &[(u32, PublishAction)],
            mut authorize: impl FnMut() -> io::Result<()>,
        ) -> io::Result<Vec<(u32, PublishOutcome)>> {
            if self.failed || self.stage.published || self.active.is_some() {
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
            let mut retry_budget = MOVE_RETRY_BUDGET_MS;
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
                let source = self.stage.dir.join(name);
                let outcome = match action {
                    PublishAction::Skip => {
                        authorize()?;
                        match remove_entry(&source) {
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
                            let linked = fs::symlink_metadata(&source)
                                .map(|metadata| metadata.file_type().is_symlink())
                                .unwrap_or(true);
                            if linked {
                                let _ = remove_entry(&source);
                                PublishOutcome::Failed
                            } else {
                                let to = self.stage.destination.join(target);
                                match move_with_retry(&source, &to, &mut retry_budget) {
                                    Ok(()) => PublishOutcome::Published { renamed },
                                    // Ada atau galat sesaat yang menetap: tetap di staging.
                                    // `Conflict` di sini juga bisa berarti berkas sibuk/izin
                                    // (ERROR_ACCESS_DENIED/SHARING_VIOLATION), bukan hanya
                                    // bentrok nama (GF-WIN.9; KEWAJIBAN ke WS-80).
                                    Err(error) if keeps_staged(&error) => PublishOutcome::Conflict,
                                    Err(_) => {
                                        let _ = remove_entry(&source);
                                        PublishOutcome::Failed
                                    }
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
}

#[cfg(test)]
mod winpure_tests {
    use super::winpure::*;
    use std::path::Path;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn transient_move_codes_are_retried_and_never_mean_delete() {
        // ACCESS_DENIED / SHARING_VIOLATION: sesaat (dicoba ulang, lalu tetap di staging).
        assert!(is_transient_code(5) && is_transient_code(32));
        // Kode "ada" ditangani sebagai Conflict, bukan galat sesaat; sisanya fatal.
        assert!(!is_transient_code(80) && !is_transient_code(183));
        assert!(!is_transient_code(2) && !is_transient_code(3) && !is_transient_code(112));
        // Keputusan publish: ada/sesaat → tetap di staging; galat lain → hapus.
        for code in [5, 32, 80, 183] {
            assert!(keeps_staged_code(code), "{code}");
        }
        for code in [2, 3, 112, 1] {
            assert!(!keeps_staged_code(code), "{code}");
        }
    }

    #[test]
    fn move_retry_is_bounded_to_about_two_seconds() {
        assert_eq!(MOVE_RETRY_DELAYS_MS.len(), 5);
        let total: u64 = MOVE_RETRY_DELAYS_MS.iter().sum();
        assert!((1000..=2000).contains(&total), "{total}");
        assert!(MOVE_RETRY_DELAYS_MS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn retry_budget_is_shared_by_all_entries_of_one_publish() {
        let mut budget = MOVE_RETRY_BUDGET_MS;
        // entri pertama yang terkunci: jadwal penuh (1550 ms)
        let first: Vec<u64> = (0..)
            .map_while(|a| take_retry_delay(a, &mut budget))
            .collect();
        assert_eq!(first, MOVE_RETRY_DELAYS_MS);
        // entri kedua: hanya sisa anggaran (450 ms), jeda terakhir dipotong
        let second: Vec<u64> = (0..)
            .map_while(|a| take_retry_delay(a, &mut budget))
            .collect();
        assert_eq!(second, [50, 100, 200, 100]);
        // entri berikutnya: tanpa jeda sama sekali; total tidak pernah melewati anggaran
        assert_eq!(take_retry_delay(0, &mut budget), None);
        assert_eq!(budget, 0);
    }

    #[test]
    fn exists_codes() {
        assert!(is_exists_code(80) && is_exists_code(183));
        assert!(!is_exists_code(5) && !is_exists_code(2));
    }

    #[test]
    fn manifest_path_joins_per_component() {
        let joined = join_manifest(Path::new("base"), "a/b/c.txt");
        assert_eq!(joined, Path::new("base").join("a").join("b").join("c.txt"));
    }

    #[test]
    fn wide_path_short_is_only_nul_terminated() {
        let mut want = u(r"C:\short");
        want.push(0);
        assert_eq!(wide_path(&u(r"C:\short")), want);
    }

    #[test]
    fn wide_path_long_gets_verbatim_prefix() {
        let long = format!(r"C:\{}", "a".repeat(300));
        assert_eq!(
            wide_path(&u(&long)),
            [u(r"\\?\"), u(&long), vec![0]].concat()
        );
        let unc = format!(r"\\srv\share\{}", "a".repeat(300));
        let want = [u(r"\\?\UNC\"), u(&unc[2..]), vec![0]].concat();
        assert_eq!(wide_path(&u(&unc)), want);
        let verbatim = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(wide_path(&u(&verbatim)), [u(&verbatim), vec![0]].concat());
    }

    #[test]
    fn windows_names_rejected_by_publication_name_rule() {
        for bad in [
            "CON", "nul", "Com1", "LPT9.txt", "aux.", "name ", "name.", "a:b", "a\\b", "a<b",
            "a>b", "a\"b", "a|b", "a?b", "a*b", "CONIN$",
        ] {
            assert!(super::validate_publish_name(bad).is_err(), "{bad}");
        }
        assert!(super::validate_publish_name("Report 2026.txt").is_ok());
    }
}

#[cfg(all(
    feature = "net",
    not(any(target_os = "linux", target_os = "macos", windows))
))]
pub(crate) fn remove_recorded_stage(_: &Path, _: &str, _: StageIdentity) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported {
    use super::{PublishAction, PublishOutcome, ReceivePosition};
    use crate::transfer_manifest::ValidatedManifest;
    use std::{io, path::Path};

    /// Receiving requires a platform with a supported exclusive rename operation.
    pub struct Receiver {
        _private: (),
    }

    impl Receiver {
        pub(crate) fn begin_recorded(
            _: &Path,
            _: ValidatedManifest,
            _: Vec<[u8; 32]>,
            _: u64,
            _: impl FnOnce(&str, &dyn Fn() -> io::Result<super::StageIdentity>) -> io::Result<()>,
        ) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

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

        pub fn top_level(&self) -> Vec<(u32, String)> {
            Vec::new()
        }

        pub fn pending(&self) -> Vec<u32> {
            Vec::new()
        }

        pub fn outcomes(&self) -> Vec<(u32, PublishOutcome)> {
            Vec::new()
        }

        pub fn publish_entries(
            &mut self,
            _: &[(u32, PublishAction)],
            _: impl FnMut() -> io::Result<()>,
        ) -> io::Result<Vec<(u32, PublishOutcome)>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
#[test]
fn forced_staging_collision_preserves_existing_directory_and_contents() {
    #[cfg(not(windows))]
    use unix::Stage;
    #[cfg(windows)]
    use win::Stage;
    let tmp = tempfile::tempdir().unwrap();
    let root = prepare_receive_dir(tmp.path()).unwrap();
    let name = new_stage_name().unwrap();
    assert!(validate_publish_name(&name).is_err());
    let stage = root.join(&name);
    std::fs::create_dir(&stage).unwrap();
    std::fs::write(stage.join("sentinel"), b"original").unwrap();
    assert_eq!(
        Stage::create(&root, name).err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(stage.join("sentinel")).unwrap(), b"original");
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::transfer_manifest::{
        validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_DEPTH, MAX_ENTRIES,
    };
    use sha2::{Digest, Sha256};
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
        Sha256::digest(value).into()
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

    /// berkas yang diterima di macOS membawa xattr `com.apple.quarantine`.
    #[cfg(target_os = "macos")]
    #[test]
    fn received_files_are_quarantined_on_macos() {
        let (_temporary, path) = destination();
        let offer = manifest(&[
            ("a/isi", EntryKind::File, 3),
            ("kosong", EntryKind::File, 0),
        ]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b"abc"), hash(b"")], 3).unwrap();
        let at = receiver.position().unwrap();
        receiver.write_chunk(at, b"abc").unwrap();
        receiver.publish("terima").unwrap();
        for f in ["terima/a/isi", "terima/kosong"] {
            let mut buf = [0u8; 128];
            let n = rustix::fs::getxattr(path.join(f), "com.apple.quarantine", &mut buf)
                .unwrap_or_else(|e| panic!("{f}: {e}"));
            let v = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(
                v.starts_with("0081;") && v.ends_with(";Tetituts;"),
                "{f}: {v}"
            );
        }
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

    // ---- WS-15: publish_entries, prepare_receive_dir, Cache ----

    fn names(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn assert_no_staging(path: &Path) {
        for name in names(path) {
            assert!(!name.starts_with(".tetituts-"), "staging left: {name}");
        }
    }

    fn ok() -> io::Result<()> {
        Ok(())
    }

    /// Menulis tiap berkas (urut manifest, ukuran tidak nol) dalam satu potongan.
    fn feed(receiver: &mut Receiver, contents: &[&[u8]]) {
        for content in contents {
            let position = receiver.position().unwrap();
            receiver.write_chunk(position, content).unwrap();
        }
        assert_eq!(receiver.position(), None);
        assert!(receiver.is_complete());
    }

    #[test]
    fn unsupported_exclusive_rename_preserves_staged_payload_and_destination() {
        use rustix::io::Errno;
        let (_tmp, dir) = destination();
        let offer = manifest(&[("payload", EntryKind::File, 3)]);
        let mut receiver = Receiver::begin(&dir, offer, vec![hash(b"new")], 3).unwrap();
        feed(&mut receiver, &[b"new"]);
        let stage = dir.join(&names(&dir)[0]);
        fs::write(dir.join("sentinel"), b"original").unwrap();

        // Exercise both an absent target and a rename to an existing user file.
        for errno in [Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS] {
            for actions in [vec![], vec![(0, PublishAction::Rename("sentinel".into()))]] {
                let err = receiver
                    .publish_entries_with(&actions, ok, |_, _, _, _| Err(errno))
                    .unwrap_err();
                assert_eq!(err.kind(), ErrorKind::Unsupported);
                assert_eq!(fs::read(stage.join("payload")).unwrap(), b"new");
                assert_eq!(fs::read(dir.join("sentinel")).unwrap(), b"original");
                assert!(!dir.join("payload").exists());
                assert_eq!(receiver.pending(), [0]);
                assert!(receiver.outcomes().is_empty());
            }
        }
        receiver.publish_entries(&[], ok).unwrap();
        assert_eq!(fs::read(dir.join("payload")).unwrap(), b"new");
        assert_no_staging(&dir);
    }

    #[test]
    fn publishes_empty_nested_and_unicode_entries_one_by_one() {
        let (_temporary, path) = destination();
        let offer = manifest(&[
            ("kosong", EntryKind::File, 0),
            ("日本語/dalam/isi", EntryKind::File, 3),
            ("日本語/dalam/kosong", EntryKind::File, 0),
            ("folder-kosong", EntryKind::Directory, 0),
        ]);
        let hashes = vec![hash(b""), hash(b"abc"), hash(b"")];
        let mut receiver = Receiver::begin(&path, offer, hashes, 3).unwrap();
        assert_eq!(
            receiver.top_level(),
            vec![
                (0, "kosong".to_owned()),
                (1, "日本語".to_owned()),
                (3, "folder-kosong".to_owned())
            ]
        );
        feed(&mut receiver, &[b"abc"]);
        assert_eq!(receiver.pending(), vec![0, 1, 3]);
        let results = receiver.publish_entries(&[], ok).unwrap();
        let published = PublishOutcome::Published { renamed: None };
        assert_eq!(
            results,
            vec![
                (0, published.clone()),
                (1, published.clone()),
                (3, published)
            ]
        );
        assert!(receiver.pending().is_empty());
        assert_eq!(receiver.outcomes(), results);
        assert_eq!(fs::read(path.join("kosong")).unwrap(), b"");
        assert_eq!(fs::read(path.join("日本語/dalam/isi")).unwrap(), b"abc");
        assert_eq!(fs::read(path.join("日本語/dalam/kosong")).unwrap(), b"");
        assert!(path.join("folder-kosong").is_dir());
        assert_eq!(names(&path).len(), 3);
        // Panggilan ulang tidak menyentuh apa pun; publish lama tidak lagi boleh.
        assert!(receiver.publish_entries(&[], ok).unwrap().is_empty());
        assert_eq!(
            receiver.publish("x").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        receiver.cancel().unwrap();
        assert_eq!(names(&path).len(), 3);
    }

    #[test]
    fn directory_only_and_empty_file_manifests_are_complete_immediately() {
        let (_temporary, path) = destination();
        let offer = manifest(&[("d/e", EntryKind::Directory, 0), ("z", EntryKind::File, 0)]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b"")], 0).unwrap();
        assert_eq!(receiver.position(), None);
        assert!(receiver.is_complete());
        // Direktori tingkat atas implisit `d` berindeks entri pertama di bawahnya.
        assert_eq!(
            receiver.top_level(),
            vec![(0, "d".to_owned()), (1, "z".to_owned())]
        );
        receiver.publish_entries(&[], ok).unwrap();
        assert!(path.join("d/e").is_dir());
        assert_eq!(fs::read(path.join("z")).unwrap(), b"");
        assert_no_staging(&path);

        let offer = manifest(&[("a/b", EntryKind::File, 0), ("a", EntryKind::Directory, 0)]);
        let receiver = Receiver::begin(&path, offer, vec![hash(b"")], 0).unwrap();
        assert_eq!(receiver.top_level(), vec![(1, "a".to_owned())]);
        receiver.cancel().unwrap();
        assert_no_staging(&path);
    }

    fn conflict_receiver(path: &Path) -> Receiver {
        let offer = manifest(&[("one", EntryKind::File, 3), ("two", EntryKind::File, 3)]);
        let mut receiver =
            Receiver::begin(path, offer, vec![hash(b"uno"), hash(b"dos")], 6).unwrap();
        fs::write(path.join("two"), b"existing").unwrap();
        feed(&mut receiver, &[b"uno", b"dos"]);
        let published = PublishOutcome::Published { renamed: None };
        assert_eq!(
            receiver.publish_entries(&[], ok).unwrap(),
            vec![(0, published), (1, PublishOutcome::Conflict)]
        );
        assert_eq!(receiver.pending(), vec![1]);
        assert_eq!(fs::read(path.join("one")).unwrap(), b"uno");
        assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
        receiver
    }

    #[test]
    fn conflict_then_rename() {
        let (_temporary, path) = destination();
        let mut receiver = conflict_receiver(&path);
        let results = receiver
            .publish_entries(&[(1, PublishAction::Rename("two-b".into()))], ok)
            .unwrap();
        assert_eq!(
            results,
            vec![(
                1,
                PublishOutcome::Published {
                    renamed: Some("two-b".into())
                }
            )]
        );
        assert_eq!(names(&path), vec!["one", "two", "two-b"]);
        assert_eq!(fs::read(path.join("two-b")).unwrap(), b"dos");
        assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
        assert!(receiver.pending().is_empty());
    }

    #[test]
    fn conflict_then_skip() {
        let (_temporary, path) = destination();
        let mut receiver = conflict_receiver(&path);
        // Rename ke nama yang juga terpakai tetap konflik.
        assert_eq!(
            receiver
                .publish_entries(&[(1, PublishAction::Rename("one".into()))], ok)
                .unwrap(),
            vec![(1, PublishOutcome::Conflict)]
        );
        let results = receiver
            .publish_entries(&[(1, PublishAction::Skip)], ok)
            .unwrap();
        assert_eq!(results, vec![(1, PublishOutcome::Skipped)]);
        assert_eq!(names(&path), vec!["one", "two"]);
        assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
        assert_eq!(receiver.outcomes().len(), 2);
    }

    #[test]
    fn conflict_then_cancel_cleans_staging() {
        let (_temporary, path) = destination();
        let receiver = conflict_receiver(&path);
        receiver.cancel().unwrap();
        assert_eq!(names(&path), vec!["one", "two"]);
        assert_eq!(fs::read(path.join("one")).unwrap(), b"uno");
        assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
    }

    #[test]
    fn conflict_then_drop_cleans_staging() {
        let (_temporary, path) = destination();
        drop(conflict_receiver(&path));
        assert_eq!(names(&path), vec!["one", "two"]);
    }

    #[test]
    fn revoked_authorization_stops_publication() {
        let (_temporary, path) = destination();
        let offer = manifest(&[
            ("a", EntryKind::File, 0),
            ("b", EntryKind::File, 0),
            ("c", EntryKind::Directory, 0),
        ]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
        let mut calls = 0;
        let error = receiver
            .publish_entries(&[], || {
                calls += 1;
                if calls == 2 {
                    Err(io::Error::from(ErrorKind::PermissionDenied))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(
            receiver.outcomes(),
            vec![(0, PublishOutcome::Published { renamed: None })]
        );
        assert_eq!(receiver.pending(), vec![1, 2]);
        assert!(path.join("a").exists());
        assert!(!path.join("b").exists());
        // Izin dipulihkan: panggilan ulang hanya menyentuh sisanya.
        let results = receiver.publish_entries(&[], ok).unwrap();
        assert_eq!(results.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2]);
        assert_no_staging(&path);
        assert_eq!(names(&path), vec!["a", "b", "c"]);

        let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
        let mut calls = 0;
        let result = receiver.publish_entries(&[], || {
            calls += 1;
            if calls == 2 {
                Err(io::Error::from(ErrorKind::PermissionDenied))
            } else {
                Ok(())
            }
        });
        assert!(result.is_err());
        // a sudah ada (konflik di panggilan pertama), authorize ke-2 menolak b.
        receiver.cancel().unwrap();
        assert_no_staging(&path);
        assert_eq!(names(&path), vec!["a", "b", "c"]);
    }

    #[test]
    fn revoked_authorization_then_cancel_leaves_published_entry_only() {
        let (_temporary, path) = destination();
        let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
        let mut calls = 0;
        assert!(receiver
            .publish_entries(&[], || {
                calls += 1;
                if calls == 2 {
                    Err(io::Error::from(ErrorKind::PermissionDenied))
                } else {
                    Ok(())
                }
            })
            .is_err());
        assert_eq!(receiver.pending(), vec![1]);
        receiver.cancel().unwrap();
        assert_eq!(names(&path), vec!["a"]);
    }

    #[test]
    fn invalid_requests_are_rejected_without_effect() {
        let (_temporary, path) = destination();
        let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
        let mut authorized = 0;
        let mut count = || {
            authorized += 1;
            Ok(())
        };
        let kind = |result: io::Result<Vec<(u32, PublishOutcome)>>| result.unwrap_err().kind();
        assert_eq!(
            kind(receiver.publish_entries(
                &[(0, PublishAction::Skip), (99, PublishAction::Keep)],
                &mut count
            )),
            ErrorKind::InvalidInput
        );
        for bad in ["", ".", "..", "x/y", ".tetituts-1", "a:b", "con"] {
            assert_eq!(
                kind(receiver.publish_entries(
                    &[
                        (0, PublishAction::Skip),
                        (1, PublishAction::Rename(bad.into()))
                    ],
                    &mut count
                )),
                ErrorKind::InvalidInput,
                "{bad:?}"
            );
        }
        assert_eq!(authorized, 0);
        assert_eq!(receiver.pending(), vec![0, 1]);
        assert!(receiver.outcomes().is_empty());
        assert_eq!(names(&path).len(), 1); // hanya staging
                                           // Publish lama masih boleh karena tidak ada yang diterbitkan.
        receiver.publish("whole").unwrap();
        assert_eq!(
            receiver.publish_entries(&[], ok).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(names(&path), vec!["whole"]);

        // Belum lengkap atau sudah gagal: ditolak.
        let offer = manifest(&[("f", EntryKind::File, 4)]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b"data")], 4).unwrap();
        assert_eq!(
            receiver.publish_entries(&[], ok).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert!(receiver
            .write_chunk(receiver.position().unwrap(), b"fail")
            .is_err());
        assert_eq!(
            receiver.publish_entries(&[], ok).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(names(&path), vec!["whole"]);
    }

    #[test]
    fn actions_for_final_entries_are_ignored_and_rename_is_recorded() {
        let (_temporary, path) = destination();
        let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
        receiver
            .publish_entries(&[(0, PublishAction::Rename("a2".into()))], ok)
            .unwrap();
        let again = receiver
            .publish_entries(&[(0, PublishAction::Skip), (1, PublishAction::Skip)], ok)
            .unwrap();
        assert_eq!(again, vec![]);
        assert_eq!(names(&path), vec!["a2", "b"]);
        assert_eq!(
            receiver.outcomes()[0],
            (
                0,
                PublishOutcome::Published {
                    renamed: Some("a2".into())
                }
            )
        );
    }

    #[test]
    fn publishes_ten_thousand_top_level_entries_at_once() {
        let (_temporary, path) = destination();
        let entries: Vec<ManifestEntry> = (0..MAX_ENTRIES)
            .map(|index| ManifestEntry {
                path: format!("f{index:05}"),
                kind: EntryKind::File,
                size: 0,
            })
            .collect();
        let offer = validate(entries).unwrap();
        let mut receiver = Receiver::begin(&path, offer, vec![hash(b""); MAX_ENTRIES], 0).unwrap();
        let results = receiver.publish_entries(&[], ok).unwrap();
        assert_eq!(results.len(), MAX_ENTRIES);
        assert!(results
            .iter()
            .all(|(_, outcome)| *outcome == PublishOutcome::Published { renamed: None }));
        assert!(receiver.pending().is_empty());
        assert_eq!(fs::read_dir(&path).unwrap().count(), MAX_ENTRIES);
        assert_no_staging(&path);
    }

    #[test]
    fn prepares_receive_directories() {
        use std::os::unix::fs::PermissionsExt;
        let (_temporary, path) = destination();
        let set =
            |p: &Path, mode| fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let private = path.join("private");
        fs::create_dir(&private).unwrap();
        set(&private, 0o700);
        assert_eq!(prepare_receive_dir(&private).unwrap(), private);

        let shared = path.join("shared");
        fs::create_dir(&shared).unwrap();
        set(&shared, 0o775);
        let prepared = prepare_receive_dir(&shared).unwrap();
        assert_eq!(prepared, shared.join("Tetituts"));
        assert_eq!(mode(&prepared), 0o700);
        let offer = manifest(&[("hello", EntryKind::File, 0)]);
        let mut receiver = Receiver::begin(&prepared, offer, vec![hash(b"")], 0).unwrap();
        receiver.publish_entries(&[], ok).unwrap();
        assert!(prepared.join("hello").exists());
        assert_no_staging(&prepared);
        // Dipakai ulang; mode longgar milik sendiri diperketat.
        set(&prepared, 0o755);
        assert_eq!(prepare_receive_dir(&shared).unwrap(), prepared);
        assert_eq!(mode(&prepared), 0o700);
        // Jalur lewat symlink dikanonikalisasi.
        let link = path.join("link");
        symlink(&private, &link).unwrap();
        assert_eq!(prepare_receive_dir(&link).unwrap(), private);

        let trapped = path.join("trapped");
        fs::create_dir(&trapped).unwrap();
        set(&trapped, 0o775);
        symlink(&private, trapped.join("Tetituts")).unwrap();
        assert_eq!(
            prepare_receive_dir(&trapped).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        let filed = path.join("filed");
        fs::create_dir(&filed).unwrap();
        set(&filed, 0o775);
        fs::write(filed.join("Tetituts"), b"x").unwrap();
        assert!(prepare_receive_dir(&filed).is_err());
        assert!(prepare_receive_dir(&path.join("missing")).is_err());
        assert!(prepare_receive_dir(&filed.join("Tetituts")).is_err());
    }

    fn key(n: u8) -> [u8; 16] {
        [n; 16]
    }

    #[test]
    fn cache_open_clears_leftovers_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_temporary, path) = destination();
        let dir = path.join("cache");
        fs::create_dir_all(dir.join("old/sub")).unwrap();
        fs::write(dir.join("old/sub/file"), b"x").unwrap();
        fs::write(dir.join("loose"), b"x").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let cache = Cache::open(&dir, 100).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(cache.usage(), 0);
        // Direktori baru (dengan induk yang belum ada) dibuat 0700.
        let deep = path.join("x/y/cache2");
        Cache::open(&deep, 1).unwrap();
        assert_eq!(
            fs::metadata(&deep).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // Symlink ditolak.
        let outside = path.join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, path.join("cache-link")).unwrap();
        assert!(Cache::open(&path.join("cache-link"), 1).is_err());
    }

    #[test]
    fn cache_reserve_directory_works_as_receive_destination() {
        use std::os::unix::fs::PermissionsExt;
        let (_temporary, path) = destination();
        let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
        let now = Instant::now();
        let dir = cache.reserve(key(1), 10, now).unwrap();
        assert_eq!(dir, cache.path(key(1)).unwrap());
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            cache.reserve(key(1), 1, now).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        let offer = manifest(&[("clip.txt", EntryKind::File, 2)]);
        let mut receiver = Receiver::begin(&dir, offer, vec![hash(b"hi")], 2).unwrap();
        feed(&mut receiver, &[b"hi"]);
        receiver.publish_entries(&[], ok).unwrap();
        assert_eq!(fs::read(dir.join("clip.txt")).unwrap(), b"hi");
        assert_no_staging(&dir);
        cache.revoke(key(1)).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn cache_grace_period_and_age_limits() {
        let (_temporary, path) = destination();
        let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
        let t0 = Instant::now();
        let secs = Duration::from_secs;
        let dir = cache.reserve(key(1), 60, t0).unwrap();
        cache.release(key(1), t0 + secs(100));
        // Kuota tertekan: reserve 60 lagi hanya muat bila key(1) digusur.
        let blocked = cache.reserve(key(2), 60, t0 + secs(100) + secs(599));
        assert_eq!(blocked.unwrap_err().kind(), ErrorKind::QuotaExceeded);
        assert!(cache.contains(key(1)) && dir.exists());
        cache.sweep(t0 + secs(100) + secs(599)).unwrap();
        assert!(cache.contains(key(1)));
        // Tanpa tekanan kuota dan usia < 24 jam: tetap ada setelah tenggang.
        cache.sweep(t0 + secs(100) + secs(601)).unwrap();
        assert!(cache.contains(key(1)));
        // Kuota tertekan setelah tenggang: tergusur.
        cache
            .reserve(key(2), 60, t0 + secs(100) + secs(601))
            .unwrap();
        assert!(!cache.contains(key(1)) && !dir.exists());
        assert_eq!(cache.usage(), 60);

        // Usia > 24 jam: entri lepas yang tenggangnya lewat dihapus.
        cache.release(key(2), t0 + secs(1000));
        let created = t0 + secs(701);
        cache.sweep(created + CACHE_MAX_AGE).unwrap();
        assert!(cache.contains(key(2)));
        cache.sweep(created + CACHE_MAX_AGE + secs(1)).unwrap();
        assert!(!cache.contains(key(2)));

        // Batas mutlak juga untuk entri yang masih dirujuk.
        let held = cache.reserve(key(3), 10, t0).unwrap();
        cache.sweep(t0 + CACHE_MAX_AGE).unwrap();
        assert!(cache.contains(key(3)));
        cache.sweep(t0 + CACHE_MAX_AGE + secs(1)).unwrap();
        assert!(!cache.contains(key(3)) && !held.exists());
    }

    #[test]
    fn cache_quota_evicts_oldest_released_only() {
        let (_temporary, path) = destination();
        let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
        let t0 = Instant::now();
        let secs = Duration::from_secs;
        cache.reserve(key(1), 40, t0).unwrap();
        cache.reserve(key(2), 40, t0 + secs(1)).unwrap();
        assert_eq!(
            cache.reserve(key(9), 101, t0).unwrap_err().kind(),
            ErrorKind::QuotaExceeded
        );
        // Dirujuk atau belum lewat tenggang: tidak boleh digusur.
        assert_eq!(
            cache
                .reserve(key(3), 40, t0 + secs(5))
                .unwrap_err()
                .to_string(),
            "cache quota exceeded"
        );
        cache.release(key(2), t0 + secs(10));
        cache.release(key(1), t0 + secs(20));
        let later = t0 + secs(20) + CACHE_GRACE;
        // key(2) lewat tenggang paling dulu tetapi key(1) lebih tua: key(1) digusur dulu.
        cache.reserve(key(3), 40, later).unwrap();
        assert!(!cache.contains(key(1)));
        assert!(cache.contains(key(2)) && cache.contains(key(3)));
        assert_eq!(cache.usage(), 80);
        // Butuh 50: key(2) ikut digusur; key(3) masih dirujuk dan tetap.
        cache.reserve(key(4), 50, later).unwrap();
        assert!(!cache.contains(key(2)) && cache.contains(key(3)));
        assert_eq!(cache.usage(), 90);
        // Melebihi walau semua kandidat digusur: ditolak, entri dirujuk utuh.
        assert!(cache.reserve(key(5), 61, later).is_err());
        assert!(cache.contains(key(3)) && cache.contains(key(4)));
    }

    #[test]
    fn cache_revoke_and_retain() {
        let (_temporary, path) = destination();
        let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
        let t0 = Instant::now();
        let secs = Duration::from_secs;
        let dir = cache.reserve(key(1), 10, t0).unwrap();
        fs::write(dir.join("f"), b"x").unwrap();
        cache.release(key(1), t0);
        cache.revoke(key(1)).unwrap();
        assert!(!cache.contains(key(1)) && !dir.exists());
        assert_eq!(cache.usage(), 0);
        assert!(cache.path(key(1)).is_none());
        cache.revoke(key(1)).unwrap();

        // Retain membatalkan pelepasan: tidak digusur karena kuota.
        let dir = cache.reserve(key(2), 100, t0).unwrap();
        cache.release(key(2), t0);
        cache.retain(key(2));
        let later = t0 + secs(5000);
        assert!(cache.reserve(key(3), 1, later).is_err());
        assert!(cache.contains(key(2)) && dir.exists());
        // Lepas lagi: tenggang dihitung dari pelepasan baru.
        cache.release(key(2), later);
        assert!(cache.reserve(key(3), 1, later + secs(599)).is_err());
        cache.reserve(key(3), 1, later + secs(600)).unwrap();
        assert!(!cache.contains(key(2)));
    }
}
