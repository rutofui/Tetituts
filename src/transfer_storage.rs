//! Receive a verified transfer in a fresh staging directory on its destination volume.
//!
//! [`Receiver::publish`] saves a whole manifest under one local folder name.
//! [`Receiver::publish_entries`] saves individual top-level entries and leaves
//! conflicts in staging. Both require a volume that supports no-replace renames.
//!
//! Use a trusted, user-owned destination with no symlink components or write
//! access for other users (including through ACLs). Linux and macOS use directory
//! descriptors. Windows pins directories during receipt and checks for reparse
//! points. Local processes running as the same user are trusted.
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
    io,
    path::{Path, PathBuf},
};

mod cache;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod receiver;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_support;

pub use cache::{Cache, CACHE_GRACE, CACHE_MAX_AGE};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub use receiver::Receiver;
#[cfg(all(feature = "net", any(target_os = "macos", target_os = "linux")))]
pub(crate) use unix::remove_recorded_stage;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix::{ensure_private_dir, Stage};
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use unsupported::ensure_private_dir;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub use unsupported::Receiver;
#[cfg(windows)]
pub use windows::move_durable;
#[cfg(windows)]
use windows::{ensure_private_dir, Stage};
#[cfg(all(windows, feature = "net"))]
pub(crate) use windows::{receive_volume, remove_recorded_stage};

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

fn reserved_publish_name(name: &str) -> bool {
    const PREFIX: &str = ".tetituts-";
    name.get(..PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
}

/// Nama terbitan (`PublishAction::Rename`) yang sah: satu komponen menurut aturan
/// manifest, bukan `.`/`..`, dan bukan awalan cadangan `.tetituts-`. Murni (semua
/// platform), dipakai `Receiver::publish_entries` dan `TransferMgr::resolve`.
pub fn validate_publish_name(name: &str) -> io::Result<()> {
    use crate::transfer_manifest::{validate, EntryKind, ManifestEntry};
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid publication name");
    if name.contains('/') || matches!(name, "." | "..") || reserved_publish_name(name) {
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
        if unix::is_safe_destination(&canonical)? {
            return Ok(canonical);
        }
        let sub = canonical.join("Tetituts");
        ensure_private_dir(&sub)?;
        sub.canonicalize()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Ok(canonical)
    }
}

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

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl Drop for Stage {
    fn drop(&mut self) {
        if !self.published {
            let _ = self.clean();
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(all(unix, feature = "net"))]
pub(crate) fn receive_volume(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata(path)?.dev())
}

#[cfg(all(not(any(unix, windows)), feature = "net"))]
pub(crate) fn receive_volume(_: &Path) -> io::Result<u64> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(all(
    feature = "net",
    not(any(target_os = "linux", target_os = "macos", windows))
))]
pub(crate) fn remove_recorded_stage(_: &Path, _: &str, _: StageIdentity) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests;
