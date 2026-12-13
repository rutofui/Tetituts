//! Per-profile staging receipts, crash recovery and cleanup of sealed batches.

use crate::engine::api::HookCtx;
use crate::proto::DeviceId;
use crate::transfer_storage::StageIdentity;
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Active books belong to this profile. Only immutable, previously sealed paths
/// are handed to recovery workers. Revisiting a destination keeps its active book.
#[derive(Default)]
pub(super) struct Ledger {
    books: PathBuf,
    opened: Mutex<std::collections::HashSet<PathBuf>>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn nonce() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| io::Error::other("could not generate a ledger name"))?;
    Ok(hex(&bytes))
}

pub(super) fn valid_rel(rel: &str) -> bool {
    rel.strip_prefix("Tetituts/")
        .unwrap_or(rel)
        .strip_prefix(".tetituts-s2-")
        .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Windows commits the directory operation with MOVEFILE_WRITE_THROUGH.
fn move_book(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    #[cfg(windows)]
    return crate::transfer_storage::move_durable(from, to, replace);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        if replace {
            std::fs::rename(from, to)?;
        } else {
            renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
        }
        sync_parent(to)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (from, to, replace);
        Err(io::ErrorKind::Unsupported.into())
    }
}

const MAX_BOOK_BYTES: u64 = 1024 * 1024;
const BOOK_HEADER: &str = "tetituts-staging-v2";

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct BookEntry {
    pub(super) rel: String,
    identity: StageIdentity,
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

pub(super) fn read_book(path: &Path) -> io::Result<Vec<BookEntry>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let m = file.metadata()?;
    if is_link(&m) || !m.is_file() || m.len() > MAX_BOOK_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    file.take(MAX_BOOK_BYTES + 1).read_to_string(&mut text)?;
    let (version, body) = text.split_once('\n').ok_or(io::ErrorKind::InvalidData)?;
    let key = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidData)?;
    if version != format!("{BOOK_HEADER} {key}") || text.len() as u64 > MAX_BOOK_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let entries: Vec<BookEntry> = serde_json::from_str(body)?;
    if !entries.iter().all(|e| valid_rel(&e.rel)) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(entries)
}

fn write_book(path: &Path, entries: &[BookEntry]) -> io::Result<()> {
    use std::io::Write;
    let key = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidData)?;
    let text = format!("{BOOK_HEADER} {key}\n{}", serde_json::to_string(entries)?);
    if text.len() as u64 > MAX_BOOK_BYTES {
        return Err(io::ErrorKind::StorageFull.into());
    }
    let tmp = path.with_extension(format!("tmp-{}", nonce()?));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        move_book(&tmp, path, true)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

impl Ledger {
    pub(super) fn for_cache(cache: &Path) -> Self {
        let books = if cache.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            cache.join("staging-ledger-v2")
        };
        Self {
            books,
            ..Self::default()
        }
    }

    fn quarantine_legacy(&self) -> io::Result<()> {
        if self.books.as_os_str().is_empty() {
            return Ok(());
        }
        let legacy = self.books.with_file_name("staging-ledger");
        match std::fs::symlink_metadata(&legacy) {
            Ok(_) => move_book(
                &legacy,
                &legacy.with_extension(format!("quarantine-{}", nonce()?)),
                false,
            )?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub(super) fn path(&self, dir: &Path, me: DeviceId) -> PathBuf {
        let h = Sha256::digest(dir.as_os_str().as_encoded_bytes());
        self.books.join(format!("{}-{}", hex(&h[..16]), hex(&me)))
    }

    /// dir is canonical. Seal before admission, including pending generations
    /// left by a crash during an earlier sweep. No directory payload is examined.
    pub(super) fn open(&self, dir: &Path, me: DeviceId) -> io::Result<Vec<PathBuf>> {
        if self.books.as_os_str().is_empty() {
            return Ok(Vec::new());
        }
        let path = self.path(dir, me);
        let mut opened = self.opened.lock().unwrap_or_else(|e| e.into_inner());
        if opened.contains(&path) {
            return Ok(Vec::new());
        }
        self.quarantine_legacy()?;
        match std::fs::symlink_metadata(&self.books) {
            Ok(m) if m.is_dir() && !is_link(&m) => (),
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                opened.insert(path);
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        }
        match std::fs::symlink_metadata(&path) {
            Ok(_) => move_book(
                &path,
                &path.with_extension(format!("batch-{}", nonce()?)),
                false,
            )?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut batches = Vec::new();
        for entry in std::fs::read_dir(&self.books)? {
            let candidate = entry?.path();
            if candidate.file_stem() == path.file_name()
                && candidate
                    .extension()
                    .and_then(|x| x.to_str())
                    .and_then(|x| x.strip_prefix("batch-"))
                    .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                batches.push(candidate);
            }
        }
        opened.insert(path);
        Ok(batches)
    }

    pub(super) fn note(
        &self,
        dir: &Path,
        me: DeviceId,
        dest: &Path,
        name: &str,
        identity: StageIdentity,
    ) -> io::Result<()> {
        if self.books.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file reception requires a profile cache directory",
            ));
        }
        let rel = if dest == dir {
            name.to_owned()
        } else if dest == dir.join("Tetituts") {
            format!("Tetituts/{name}")
        } else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if !valid_rel(&rel) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = self.path(dir, me);
        let opened = self.opened.lock().unwrap_or_else(|e| e.into_inner());
        if !opened.contains(&path) {
            return Err(io::Error::other("receive folder is not initialized"));
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.books)?;
        let meta = std::fs::symlink_metadata(&self.books)?;
        if is_link(&meta) || !meta.is_dir() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        sync_parent(&self.books)?;
        let mut entries = match read_book(&path) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        entries.retain(|r| r.rel != rel && !matches!(std::fs::symlink_metadata(dir.join(&r.rel)), Err(e) if e.kind() == io::ErrorKind::NotFound));
        entries.push(BookEntry { rel, identity });
        write_book(&path, &entries)
    }

    pub(super) fn activate(
        &self,
        requested: &Path,
        me: DeviceId,
    ) -> io::Result<(PathBuf, Vec<PathBuf>)> {
        let dir = requested.canonicalize().inspect_err(|_| {
            // Rollback must also be safe when the configured volume is offline.
            let _ = self.quarantine_legacy();
        })?;
        let batches = self.open(&dir, me)?;
        Ok((dir, batches))
    }
}

pub(super) fn schedule_sweep(cx: &mut HookCtx<'_>, dir: PathBuf, batches: Vec<PathBuf>) {
    if !batches.is_empty() {
        cx.spawn(
            "xfer-sweep-staging",
            Box::new(move |_| {
                for batch in batches {
                    let _ = sweep_batch(&dir, &batch);
                }
            }),
        );
    }
}

pub(super) fn sweep_batch(dir: &Path, batch: &Path) -> io::Result<usize> {
    let entries = read_book(batch)?;
    let mut keep = Vec::new();
    let mut removed = 0;
    for entry in entries {
        let sub = dir.join("Tetituts");
        let (parent, name) = match entry.rel.strip_prefix("Tetituts/") {
            Some(name) => (sub.as_path(), name),
            None => (dir, entry.rel.as_str()),
        };
        match crate::transfer_storage::remove_recorded_stage(parent, name, entry.identity) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => keep.push(entry),
        }
    }
    if keep.is_empty() {
        std::fs::remove_file(batch)?;
        sync_parent(batch)?;
    } else {
        write_book(batch, &keep)?;
    }
    Ok(removed)
}
