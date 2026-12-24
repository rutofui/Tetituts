//! Conservative, platform-independent validation for incoming file manifests.
//!
//! Paths use `/` separators and are interpreted as relative components only. This
//! module validates metadata; callers must still create files safely (for example,
//! with no-follow semantics) because validation does not eliminate filesystem races.
//! Unicode normalization and native filesystem alias rules are not normalized here;
//! T01 integration must use an exclusive, confined staging directory and reject any
//! destination-side collision discovered during creation.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

pub const MAX_ENTRIES: usize = 10_000;
pub const MAX_DEPTH: usize = 32;
pub const MAX_PATH_BYTES: usize = 4_096;
pub const MAX_TOTAL_PATH_BYTES: usize = 1 << 20;
pub const MAX_COMPONENT_BYTES: usize = 255;
pub const MAX_FILE_BYTES: u64 = 1 << 40; // 1 TiB
pub const MAX_TOTAL_BYTES: u64 = 1 << 42; // 4 TiB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    /// Relative path using `/`, with no leading or trailing separator.
    pub path: String,
    pub kind: EntryKind,
    /// Directories must have size zero. Empty files are represented with size zero.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedManifest {
    entries: Vec<ManifestEntry>,
    total_file_bytes: u64,
}

/// Top-level names in result-index order. An explicit directory takes its own
/// index even if a child appeared first. Implicit directories take their first
/// child's index. Both the manager and the receiver use this indexing.
pub(crate) fn top_level_entries<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<(u32, String)> {
    let mut by_name = HashMap::new();
    for (index, path) in paths.enumerate() {
        match path.split_once('/') {
            Some((first, _)) => {
                by_name.entry(first).or_insert(index as u32);
            }
            None => {
                by_name.insert(path, index as u32);
            }
        }
    }
    let mut tops: Vec<_> = by_name
        .into_iter()
        .map(|(name, index)| (index, name.to_owned()))
        .collect();
    tops.sort_unstable_by_key(|(index, _)| *index);
    tops
}

impl ValidatedManifest {
    pub fn entries(&self) -> &[ManifestEntry] {
        &self.entries
    }
    pub fn total_file_bytes(&self) -> u64 {
        self.total_file_bytes
    }
}

#[cfg(feature = "net")]
impl ValidatedManifest {
    /// Validate peer paths with the same rules used when opening the receiver.
    pub(crate) fn from_wire(entries: &[crate::proto::EntryWire]) -> Result<Self, ManifestError> {
        use crate::proto::EntryKindWire;
        validate(
            entries
                .iter()
                .map(|e| ManifestEntry {
                    path: e.path.clone(),
                    kind: match e.kind {
                        EntryKindWire::File => EntryKind::File,
                        EntryKindWire::Directory => EntryKind::Directory,
                    },
                    size: e.size,
                })
                .collect(),
        )
    }

    /// Preserve the entry order used by the file hashes and resume offsets.
    pub(crate) fn into_wire(self) -> Vec<crate::proto::EntryWire> {
        use crate::proto::{EntryKindWire, EntryWire};
        self.entries
            .into_iter()
            .map(|e| EntryWire {
                path: e.path,
                kind: match e.kind {
                    EntryKind::File => EntryKindWire::File,
                    EntryKind::Directory => EntryKindWire::Directory,
                },
                size: e.size,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    TooManyEntries,
    InvalidPath(String),
    TooDeep(String),
    PathTooLong,
    TotalPathBytesTooLarge,
    ComponentTooLong(String),
    InvalidName(String),
    ReservedName(String),
    Collision(String),
    FileAsParent(String),
    DirectoryHasSize(String),
    FileTooLarge(String),
    TotalTooLarge,
}

/// Validate the complete manifest before any destination filesystem operation.
pub fn validate(entries: Vec<ManifestEntry>) -> Result<ValidatedManifest, ManifestError> {
    if entries.len() > MAX_ENTRIES {
        return Err(ManifestError::TooManyEntries);
    }
    let mut folded_paths = HashMap::<String, EntryKind>::new();
    let mut prefix_spelling = HashMap::<String, String>::new();
    let mut parent_prefixes = HashSet::<String>::new();
    let mut total = 0u64;
    let mut path_bytes = 0usize;

    for entry in &entries {
        if entry.path.len() > MAX_PATH_BYTES {
            return Err(ManifestError::PathTooLong);
        }
        path_bytes = path_bytes
            .checked_add(entry.path.len())
            .ok_or(ManifestError::TotalPathBytesTooLarge)?;
        if path_bytes > MAX_TOTAL_PATH_BYTES {
            return Err(ManifestError::TotalPathBytesTooLarge);
        }
        let parts: Vec<&str> = entry.path.split('/').collect();
        if entry.path.is_empty()
            || entry.path.starts_with('/')
            || entry.path.ends_with('/')
            || entry.path.contains('\\')
            || entry.path.contains(':')
            || parts
                .iter()
                .any(|p| *p == "." || *p == ".." || p.is_empty())
        {
            return Err(ManifestError::InvalidPath(entry.path.clone()));
        }
        if parts.len() > MAX_DEPTH {
            return Err(ManifestError::TooDeep(entry.path.clone()));
        }
        let mut prefix = String::new();
        let mut folded_prefix = String::new();
        for (index, component) in parts.iter().enumerate() {
            if component.len() > MAX_COMPONENT_BYTES {
                return Err(ManifestError::ComponentTooLong(entry.path.clone()));
            }
            validate_component(component, &entry.path)?;
            if !prefix.is_empty() {
                prefix.push('/');
                folded_prefix.push('/');
            }
            prefix.push_str(component);
            folded_prefix.push_str(&component.to_lowercase());
            if let Some(existing) = prefix_spelling.get(&folded_prefix) {
                if existing != &prefix {
                    if index + 1 < parts.len()
                        && folded_paths.get(&folded_prefix) == Some(&EntryKind::File)
                    {
                        return Err(ManifestError::FileAsParent(prefix));
                    }
                    if index + 1 == parts.len()
                        && entry.kind == EntryKind::File
                        && parent_prefixes.contains(&folded_prefix)
                    {
                        return Err(ManifestError::FileAsParent(prefix));
                    }
                    return Err(ManifestError::Collision(entry.path.clone()));
                }
            } else {
                prefix_spelling.insert(folded_prefix.clone(), prefix.clone());
            }
            if index + 1 < parts.len() {
                parent_prefixes.insert(folded_prefix.clone());
            }
        }
        if entry.kind == EntryKind::Directory && entry.size != 0 {
            return Err(ManifestError::DirectoryHasSize(entry.path.clone()));
        }
        if entry.kind == EntryKind::File {
            if entry.size > MAX_FILE_BYTES {
                return Err(ManifestError::FileTooLarge(entry.path.clone()));
            }
            total = total
                .checked_add(entry.size)
                .ok_or(ManifestError::TotalTooLarge)?;
            if total > MAX_TOTAL_BYTES {
                return Err(ManifestError::TotalTooLarge);
            }
        }
        if folded_paths.contains_key(&folded_prefix) {
            return Err(ManifestError::Collision(entry.path.clone()));
        }
        folded_paths.insert(folded_prefix, entry.kind);
    }

    for entry in &entries {
        let mut parent = String::new();
        let parts: Vec<&str> = entry.path.split('/').collect();
        for component in &parts[..parts.len() - 1] {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(&component.to_lowercase());
            if folded_paths.get(&parent) == Some(&EntryKind::File) {
                return Err(ManifestError::FileAsParent(parent));
            }
        }
    }
    Ok(ValidatedManifest {
        entries,
        total_file_bytes: total,
    })
}

/// Bidirectional controls and line or paragraph separators can disguise a file extension. For
/// example, `a\u{202E}gpj.exe` can appear as `aexe.jpg`. Allow ZWJ and ZWNJ for emoji and scripts
/// that need them.
fn is_bidi_or_separator(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn validate_component(component: &str, path: &str) -> Result<(), ManifestError> {
    if component.is_empty()
        || component.ends_with('.')
        || component.ends_with(' ')
        || component
            .chars()
            .any(|c| c.is_control() || is_bidi_or_separator(c) || "<>\"|?*".contains(c))
    {
        return Err(ManifestError::InvalidName(path.to_owned()));
    }
    // Windows device names remain reserved with extensions and in any letter case.
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    let superscript_numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            n.chars().count() == 1 && n.chars().all(|c| matches!(c, '¹' | '²' | '³'))
        })
    };
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT")
        || superscript_numbered("COM")
        || superscript_numbered("LPT")
    {
        return Err(ManifestError::ReservedName(path.to_owned()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Build a manifest from local paths.
// ---------------------------------------------------------------------------

/// The source disappeared, became a symlink or changed size, modification time or file identity
/// since the scan. This is wrapped in an `io::Error` of kind `InvalidData`. Use
/// [`is_source_changed`] to recognize it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceChanged {
    pub path: PathBuf,
}

impl std::fmt::Display for SourceChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Source changed: {}", self.path.display())
    }
}

impl std::error::Error for SourceChanged {}

fn source_changed(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        SourceChanged {
            path: path.to_path_buf(),
        },
    )
}

/// True for an error from the source identity check ([`SourceChanged`]).
pub fn is_source_changed(err: &io::Error) -> bool {
    err.get_ref()
        .is_some_and(|inner| inner.downcast_ref::<SourceChanged>().is_some())
}

/// Regular file identity includes size, modification time and, on Unix, device and inode numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    size: u64,
    mtime: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    file_id: (u32, u32, u32),
}

impl Identity {
    fn of(md: &fs::Metadata, _file: &File) -> io::Result<Self> {
        #[cfg(windows)]
        let file_id = {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
                FILE_ATTRIBUTE_REPARSE_POINT,
            };
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the borrowed file owns the handle and info is writable.
            if unsafe { GetFileInformationByHandle(_file.as_raw_handle(), &mut info) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(invalid_input("Cannot send a reparse point".into()));
            }
            (
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            )
        };
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Identity {
            #[cfg(windows)]
            file_id,
            size: md.len(),
            mtime: md.modified().ok(),
            #[cfg(unix)]
            dev: md.dev(),
            #[cfg(unix)]
            ino: md.ino(),
        })
    }
}

/// Initial scan metadata before opening the file for hashing.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScannedMeta {
    size: u64,
    mtime: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl ScannedMeta {
    fn of(md: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            size: md.len(),
            mtime: md.modified().ok(),
            #[cfg(unix)]
            dev: md.dev(),
            #[cfg(unix)]
            ino: md.ino(),
        }
    }

    fn matches(&self, identity: &Identity) -> bool {
        #[cfg(unix)]
        let same_node = self.dev == identity.dev && self.ino == identity.ino;
        #[cfg(not(unix))]
        let same_node = true;
        same_node && self.size == identity.size && self.mtime == identity.mtime
    }
}

#[derive(Debug)]
struct ScannedItem {
    path: PathBuf,
    /// `None` for directories.
    meta: Option<ScannedMeta>,
}

#[derive(Debug)]
struct SourceItem {
    path: PathBuf,
    /// `None` for directories.
    identity: Option<Identity>,
}

/// Map manifest indices to absolute paths and file identities from the scan. [`SourceSet::open`]
/// opens one file at a time. This map retains no handles.
#[derive(Debug)]
pub struct SourceSet {
    items: Vec<SourceItem>,
    skipped: Vec<PathBuf>,
}

impl SourceSet {
    /// Entry count, equal to `ValidatedManifest::entries().len()`.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Absolute path for entry `index` or `None` if out of range.
    pub fn path(&self, index: usize) -> Option<&Path> {
        self.items.get(index).map(|item| item.path.as_path())
    }

    /// Symlinks and special files skipped during the scan.
    pub fn skipped(&self) -> &[PathBuf] {
        &self.skipped
    }

    /// Open file `index` without following links, verify its identity through handle metadata and
    /// return the handle at the start of the file. Directories and unknown indices yield
    /// `InvalidInput`. Missing files, links and identity mismatches yield [`SourceChanged`].
    pub fn open(&self, index: usize) -> io::Result<File> {
        let item = self
            .items
            .get(index)
            .ok_or_else(|| invalid_input(format!("Unknown source index {index}")))?;
        let expected = item.identity.as_ref().ok_or_else(|| {
            invalid_input(format!(
                "Source index {index} is a folder: {}",
                item.path.display()
            ))
        })?;
        open_checked(&item.path, expected)
    }
}

fn invalid_input(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

fn invalid_data(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// On Unix, O_NOFOLLOW rejects links. O_NONBLOCK prevents a substituted FIFO from blocking open
/// and has no effect on regular files.
fn open_nofollow(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.custom_flags(flags.bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

fn open_checked(path: &Path, expected: &Identity) -> io::Result<File> {
    #[cfg(not(unix))]
    {
        // Without O_NOFOLLOW, check path metadata for links before opening.
        match fs::symlink_metadata(path) {
            Ok(md) if md.file_type().is_symlink() => return Err(source_changed(path)),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(source_changed(path)),
            Err(e) => return Err(e),
        }
    }
    let file = match open_nofollow(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(source_changed(path)),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) => {
            return Err(source_changed(path))
        }
        Err(e) => return Err(e),
    };
    let md = file.metadata()?;
    if !md.is_file() || &Identity::of(&md, &file)? != expected {
        return Err(source_changed(path));
    }
    Ok(file)
}

/// Limits enforced during traversal.
struct Walker<'a> {
    check: &'a mut dyn FnMut(u32, u64) -> io::Result<()>,
    entries: Vec<ManifestEntry>,
    items: Vec<ScannedItem>,
    skipped: Vec<PathBuf>,
    path_bytes: usize,
}

impl Walker<'_> {
    fn push(
        &mut self,
        rel: &str,
        depth: usize,
        kind: EntryKind,
        size: u64,
        abs: PathBuf,
        meta: Option<ScannedMeta>,
    ) -> io::Result<()> {
        if self.entries.len() >= MAX_ENTRIES {
            return Err(invalid_input(format!(
                "Too many entries in {} (limit: {MAX_ENTRIES})",
                abs.display()
            )));
        }
        if depth > MAX_DEPTH {
            return Err(invalid_input(format!(
                "Path depth exceeds {MAX_DEPTH}: {}",
                abs.display()
            )));
        }
        if rel.len() > MAX_PATH_BYTES {
            return Err(invalid_input(format!(
                "The path exceeds {MAX_PATH_BYTES} bytes: {}",
                abs.display()
            )));
        }
        self.path_bytes += rel.len();
        if self.path_bytes > MAX_TOTAL_PATH_BYTES {
            return Err(invalid_input(format!(
                "The combined path length exceeds {MAX_TOTAL_PATH_BYTES} bytes in {}",
                abs.display()
            )));
        }
        self.entries.push(ManifestEntry {
            path: rel.to_owned(),
            kind,
            size,
        });
        self.items.push(ScannedItem { path: abs, meta });
        Ok(())
    }

    /// Process one path without following links. `rel` is the manifest path.
    fn visit(&mut self, abs: PathBuf, rel: String, depth: usize) -> io::Result<()> {
        (self.check)(0, 0)?;
        let md = fs::symlink_metadata(&abs)?;
        (self.check)(u32::from(depth == 1), 0)?;
        let ft = md.file_type();
        if ft.is_file() {
            self.push(
                &rel,
                depth,
                EntryKind::File,
                md.len(),
                abs,
                Some(ScannedMeta::of(&md)),
            )
        } else if ft.is_dir() {
            self.push(&rel, depth, EntryKind::Directory, 0, abs.clone(), None)?;
            let mut names = Vec::new();
            let mut children = fs::read_dir(&abs)?;
            loop {
                (self.check)(0, 0)?;
                let Some(child) = children.next() else { break };
                let child = child?;
                (self.check)(1, 0)?;
                if names.len() >= MAX_ENTRIES {
                    return Err(invalid_input(format!(
                        "Too many entries in {} (limit: {MAX_ENTRIES})",
                        abs.display()
                    )));
                }
                names.push(child.file_name());
            }
            names.sort_by_cached_key(|n| os_bytes(n));
            for name in names {
                let Some(text) = name.to_str() else {
                    return Err(invalid_data(format!(
                        "Name is not valid UTF-8 in {}",
                        abs.join(&name).display()
                    )));
                };
                if text.len() > MAX_COMPONENT_BYTES {
                    return Err(invalid_input(format!(
                        "Path component exceeds {MAX_COMPONENT_BYTES} bytes: {}",
                        abs.join(&name).display()
                    )));
                }
                let child_rel = format!("{rel}/{text}");
                self.visit(abs.join(&name), child_rel, depth + 1)?;
            }
            Ok(())
        } else {
            // Symlinks and special files such as FIFOs, sockets and devices.
            if self.skipped.len() >= MAX_ENTRIES {
                return Err(invalid_input("Too many skipped files".into()));
            }
            self.skipped.push(abs);
            Ok(())
        }
    }
}

#[cfg(unix)]
fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    s.to_string_lossy().into_owned().into_bytes()
}

/// Build a manifest and per-file SHA-256 digests from local paths.
///
/// Each input becomes a top-level entry named after its basename. Invalid UTF-8 yields
/// `InvalidData`. Missing or duplicate basenames yield `InvalidInput`. Walk directories
/// recursively in bytewise name order, parents first. Record skipped symlinks (including top-level
/// links) and special files in [`SourceSet::skipped`]. Enforce entry, depth, path length,
/// aggregate path and component limits during traversal, then run [`validate`] before reading
/// files. Limit failures yield `InvalidInput`. As required by `Receiver::begin`, `hashes` holds
/// one digest per `EntryKind::File` in manifest order, including empty files and excluding
/// directories. Stream one file at a time through a 64 KiB buffer. Report [`SourceChanged`] if
/// size, mtime or device/inode changes between the scan and either side of hashing, or if the byte
/// count differs from the size. `SourceSet::open(i)` uses the same scanned identity.
pub fn build_manifest(
    paths: &[PathBuf],
) -> io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)> {
    build_manifest_checked(paths, &mut |_, _| Ok(()), None, |_| Ok(()))
}

pub(crate) fn build_manifest_checked(
    paths: &[PathBuf],
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
    normalize: Option<fn(&str) -> String>,
    check_manifest: impl FnOnce(&ValidatedManifest) -> io::Result<()>,
) -> io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)> {
    let mut walker = Walker {
        check,
        entries: Vec::new(),
        items: Vec::new(),
        skipped: Vec::new(),
        path_bytes: 0,
    };
    let mut seen = HashSet::<String>::new();
    for input in paths {
        (walker.check)(0, 0)?;
        let abs = std::path::absolute(input)?;
        let name = match abs.file_name() {
            Some(name) => name,
            None => {
                return Err(invalid_input(format!(
                    "Path has no file name: {}",
                    input.display()
                )))
            }
        };
        let Some(text) = name.to_str() else {
            return Err(invalid_data(format!(
                "Name is not valid UTF-8: {}",
                input.display()
            )));
        };
        if !seen.insert(text.to_owned()) {
            return Err(invalid_input(format!(
                "basename ganda {text:?}: {}",
                input.display()
            )));
        }
        if text.len() > MAX_COMPONENT_BYTES {
            return Err(invalid_input(format!(
                "Path component exceeds {MAX_COMPONENT_BYTES} bytes: {}",
                input.display()
            )));
        }
        walker.visit(abs.clone(), text.to_owned(), 1)?;
    }
    let Walker {
        mut entries,
        items: scanned,
        skipped,
        ..
    } = walker;
    // Only the outgoing manifest uses normalized names. Paths retained
    // for opening local files must keep their exact filesystem spelling.
    if let Some(normalize) = normalize {
        for entry in &mut entries {
            if !entry.path.is_ascii() {
                entry.path = normalize(&entry.path);
            }
        }
    }
    let manifest =
        validate(entries).map_err(|e| invalid_input(format!("Invalid manifest: {e:?}")))?;

    check_manifest(&manifest)?;
    let mut items = Vec::with_capacity(scanned.len());
    let mut hashes = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    for (entry, scanned_item) in manifest.entries().iter().zip(scanned) {
        if entry.kind != EntryKind::File {
            items.push(SourceItem {
                path: scanned_item.path,
                identity: None,
            });
            continue;
        }
        let expected = scanned_item
            .meta
            .as_ref()
            .ok_or_else(|| invalid_input("The entry is not a file".to_owned()))?;
        let (digest, identity) =
            hash_scanned_source(&scanned_item.path, expected, &mut buffer, check)?;
        hashes.push(digest);
        items.push(SourceItem {
            path: scanned_item.path,
            identity: Some(identity),
        });
    }
    let set = SourceSet { items, skipped };
    Ok((manifest, hashes, set))
}

fn open_scanned(path: &Path, expected: &ScannedMeta) -> io::Result<(File, Identity)> {
    #[cfg(not(unix))]
    {
        match fs::symlink_metadata(path) {
            Ok(md) if md.file_type().is_symlink() => return Err(source_changed(path)),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(source_changed(path)),
            Err(e) => return Err(e),
        }
    }
    let file = match open_nofollow(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(source_changed(path)),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) => {
            return Err(source_changed(path))
        }
        Err(e) => return Err(e),
    };
    let md = file.metadata()?;
    if !md.is_file() {
        return Err(source_changed(path));
    }
    let identity = Identity::of(&md, &file)?;
    if !expected.matches(&identity) {
        return Err(source_changed(path));
    }
    Ok((file, identity))
}

fn hash_scanned_source(
    path: &Path,
    expected: &ScannedMeta,
    buffer: &mut [u8],
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
) -> io::Result<([u8; 32], Identity)> {
    check(0, 0)?;
    let (mut file, identity) = open_scanned(path, expected)?;
    let digest = hash_blocks(&mut file, identity.size, path, buffer, check)?;
    check(0, 0)?;
    if Identity::of(&file.metadata()?, &file)? != identity {
        return Err(source_changed(path));
    }
    Ok((digest, identity))
}

#[cfg(test)]
fn hash_source(
    set: &SourceSet,
    index: usize,
    buffer: &mut [u8],
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
) -> io::Result<[u8; 32]> {
    let item = &set.items[index];
    let expected = item
        .identity
        .as_ref()
        .ok_or_else(|| invalid_input("The entry is not a file".to_owned()))?;
    check(0, 0)?;
    let mut file = open_checked(&item.path, expected)?;
    let digest = hash_blocks(&mut file, expected.size, &item.path, buffer, check)?;
    check(0, 0)?;
    if &Identity::of(&file.metadata()?, &file)? != expected {
        return Err(source_changed(&item.path));
    }
    Ok(digest)
}

fn hash_blocks(
    reader: &mut impl io::Read,
    size: u64,
    path: &Path,
    buffer: &mut [u8],
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    loop {
        check(0, 0)?;
        let n = match reader.read(buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        check(0, n as u64)?;
        total += n as u64;
        if total > size {
            return Err(source_changed(path));
        }
        hasher.update(&buffer[..n]);
    }
    if total != size {
        return Err(source_changed(path));
    }
    Ok(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(path: &str, size: u64) -> ManifestEntry {
        ManifestEntry {
            path: path.into(),
            kind: EntryKind::File,
            size,
        }
    }
    fn dir(path: &str) -> ManifestEntry {
        ManifestEntry {
            path: path.into(),
            kind: EntryKind::Directory,
            size: 0,
        }
    }

    #[test]
    fn ws4_k2_cancel_after_first_hash_block() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        struct Blocked<'a> {
            started: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
            reads: &'a mut usize,
            interrupt: bool,
        }
        impl io::Read for Blocked<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                *self.reads += 1;
                assert_eq!(*self.reads, 1, "cancelled worker issued another read");
                self.started.send(()).unwrap();
                self.release.recv().unwrap();
                if self.interrupt {
                    Err(io::ErrorKind::Interrupted.into())
                } else {
                    Ok(buf.len())
                }
            }
        }
        for interrupt in [false, true] {
            let (started, wait) = mpsc::channel();
            let (release, blocked) = mpsc::channel();
            let cancel = AtomicBool::new(false);
            let mut reads = 0;
            std::thread::scope(|scope| {
                let flag = &cancel;
                let mut reader = Blocked {
                    started,
                    release: blocked,
                    reads: &mut reads,
                    interrupt,
                };
                let worker = scope.spawn(move || {
                    hash_blocks(
                        &mut reader,
                        100,
                        Path::new("source"),
                        &mut [0; 10],
                        &mut |_, _| {
                            if flag.load(Ordering::Acquire) {
                                Err(io::ErrorKind::Interrupted.into())
                            } else {
                                Ok(())
                            }
                        },
                    )
                });
                wait.recv().unwrap();
                cancel.store(true, Ordering::Release);
                release.send(()).unwrap();
                assert_eq!(
                    worker.join().unwrap().unwrap_err().kind(),
                    io::ErrorKind::Interrupted
                );
            });
            assert_eq!(reads, 1);
        }
    }
    #[test]
    fn accepts_empty_nested_unicode_and_explicit_directories() {
        let m = validate(vec![
            dir("photos"),
            dir("photos/日本語"),
            file("photos/日本語/猫.txt", 0),
            file("photos/keluarga\u{1F468}\u{200D}\u{1F469}.png", 0),
        ])
        .unwrap();
        assert_eq!(m.total_file_bytes(), 0);
        assert_eq!(m.entries().len(), 4);
    }

    #[test]
    fn rejects_traversal_absolute_and_bad_components() {
        for path in [
            "../x",
            "a/../../x",
            "/root",
            "C:/x",
            "a\\b",
            "a//b",
            "a/.",
            "a/..",
            "a.",
            "a ",
            "bad?name",
            // Bidirectional controls and line breaks can disguise extensions.
            "foto\u{202E}gpj.exe",
            "a\u{2066}b\u{2069}",
            "a\u{200F}b",
            "baris\u{2028}dua",
            "d\u{061C}/x",
        ] {
            assert!(
                matches!(
                    validate(vec![file(path, 0)]),
                    Err(ManifestError::InvalidPath(_) | ManifestError::InvalidName(_))
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn rejects_windows_reserved_names_and_collisions() {
        for path in [
            "CON",
            "nul.txt",
            "COM1.log",
            "LPT9",
            "COM¹",
            "LPT².txt",
            "COM³",
        ] {
            assert!(matches!(
                validate(vec![file(path, 0)]),
                Err(ManifestError::ReservedName(_))
            ));
        }
        for path in ["COM10", "com2024.txt", "LPT100.log", "COM¹²"] {
            assert!(validate(vec![file(path, 0)]).is_ok(), "{path}");
        }
        assert!(matches!(
            validate(vec![file("Readme", 0), file("README", 0)]),
            Err(ManifestError::Collision(_))
        ));
        assert!(matches!(
            validate(vec![file("node", 0), file("node/child", 0)]),
            Err(ManifestError::FileAsParent(_))
        ));
        assert!(matches!(
            validate(vec![file("Node", 0), file("node/child", 0)]),
            Err(ManifestError::FileAsParent(_))
        ));
        assert!(matches!(
            validate(vec![file("node/child", 0), file("Node", 0)]),
            Err(ManifestError::FileAsParent(_))
        ));
        assert!(matches!(
            validate(vec![file("Foo/a", 0), file("foo/b", 0)]),
            Err(ManifestError::Collision(_))
        ));
        assert!(validate(vec![file("Foo/a", 0), file("Foo/b", 0)]).is_ok());
        assert!(matches!(
            validate(vec![file("x", 0), dir("x")]),
            Err(ManifestError::Collision(_))
        ));
    }

    #[test]
    fn enforces_count_depth_and_size_boundaries() {
        assert!(validate(vec![file("x", MAX_FILE_BYTES)]).is_ok());
        assert!(matches!(
            validate(vec![file("x", MAX_FILE_BYTES + 1)]),
            Err(ManifestError::FileTooLarge(_))
        ));
        let at_total = (0..4)
            .map(|i| file(&format!("f{i}"), MAX_FILE_BYTES))
            .collect();
        assert!(validate(at_total).is_ok());
        let over_total = (0..4)
            .map(|i| file(&format!("f{i}"), MAX_FILE_BYTES))
            .chain([file("extra", 1)])
            .collect();
        assert!(matches!(
            validate(over_total),
            Err(ManifestError::TotalTooLarge)
        ));
        let deep = (0..MAX_DEPTH).map(|_| "d").collect::<Vec<_>>().join("/");
        assert!(validate(vec![file(&deep, 0)]).is_ok());
        let too_deep = format!("{deep}/x");
        assert!(matches!(
            validate(vec![file(&too_deep, 0)]),
            Err(ManifestError::TooDeep(_))
        ));
        assert!(matches!(
            validate(vec![file(&"x".repeat(MAX_COMPONENT_BYTES + 1), 0)]),
            Err(ManifestError::ComponentTooLong(_))
        ));
        assert!(matches!(
            validate(vec![file(
                &format!("{}/x", "x".repeat(MAX_PATH_BYTES - 1)),
                0
            )]),
            Err(ManifestError::PathTooLong)
        ));
        let long_tail = (0..15)
            .map(|_| "x".repeat(MAX_COMPONENT_BYTES))
            .collect::<Vec<_>>()
            .join("/");
        let paths = (0..280)
            .map(|i| file(&format!("f{i}/{long_tail}"), 0))
            .collect();
        assert!(matches!(
            validate(paths),
            Err(ManifestError::TotalPathBytesTooLarge)
        ));
        let many = (0..=MAX_ENTRIES)
            .map(|i| file(&format!("f{i}"), 0))
            .collect();
        assert_eq!(validate(many), Err(ManifestError::TooManyEntries));
    }

    // ---- Building a manifest from local files ----

    use crate::testkit::ws15::{make_tree, sample_tree, TreeItem, EMOJI_NAME, NFC_NAME, NFD_NAME};

    fn sha(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    fn names(m: &ValidatedManifest) -> Vec<(&str, EntryKind)> {
        m.entries()
            .iter()
            .map(|e| (e.path.as_str(), e.kind))
            .collect()
    }

    #[test]
    fn build_empty_file_and_nested_tree_with_hashes_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("proyek");
        fs::create_dir(&root).unwrap();
        make_tree(
            &root,
            &[
                TreeItem::file("kosong", b""),
                TreeItem::file("a/b/c/dalam.txt", b"dalam"),
                TreeItem::dir("a/b/kosong"),
                TreeItem::file("z.txt", b"zzz"),
            ],
        )
        .unwrap();
        let (m, hashes, set) = build_manifest(std::slice::from_ref(&root)).unwrap();
        assert_eq!(
            names(&m),
            vec![
                ("proyek", EntryKind::Directory),
                ("proyek/a", EntryKind::Directory),
                ("proyek/a/b", EntryKind::Directory),
                ("proyek/a/b/c", EntryKind::Directory),
                ("proyek/a/b/c/dalam.txt", EntryKind::File),
                ("proyek/a/b/kosong", EntryKind::Directory),
                ("proyek/kosong", EntryKind::File),
                ("proyek/z.txt", EntryKind::File),
            ]
        );
        assert_eq!(m.total_file_bytes(), 8);
        // Count one digest per file, excluding directories.
        assert_eq!(hashes, vec![sha(b"dalam"), sha(b""), sha(b"zzz")]);
        assert_eq!(set.len(), m.entries().len());
        assert_eq!(
            set.path(0),
            Some(std::path::absolute(&root).unwrap().as_path())
        );
        assert!(set.path(99).is_none());
        assert!(set.skipped().is_empty());
        assert!(set.open(0).is_err()); // Directory
        assert_eq!(
            set.open(99).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let mut content = String::new();
        std::io::Read::read_to_string(&mut set.open(4).unwrap(), &mut content).unwrap();
        assert_eq!(content, "dalam");
    }

    #[test]
    fn build_single_empty_file_top_level() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("kosong.bin");
        fs::write(&f, b"").unwrap();
        let (m, hashes, _) = build_manifest(&[f]).unwrap();
        assert_eq!(names(&m), vec![("kosong.bin", EntryKind::File)]);
        assert_eq!(hashes, vec![sha(b"")]);
    }

    #[test]
    fn build_unicode_names_and_order_is_deterministic() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("u");
        fs::create_dir(&root).unwrap();
        sample_tree(&root).unwrap();
        let (m1, h1, _) = build_manifest(std::slice::from_ref(&root)).unwrap();
        let (m2, h2, _) = build_manifest(std::slice::from_ref(&root)).unwrap();
        assert_eq!(m1, m2);
        assert_eq!(h1, h2);
        let paths: Vec<&str> = m1.entries().iter().map(|e| e.path.as_str()).collect();
        for expected in [
            format!("u/nfc/{NFC_NAME}"),
            format!("u/nfd/{NFD_NAME}"),
            format!("u/emoji/{EMOJI_NAME}"),
        ] {
            assert!(
                paths.contains(&expected.as_str()),
                "{expected} di {paths:?}"
            );
        }
        // Bytewise sibling order is a < emoji < isi.txt < kosong.bin < nfc < nfd.
        let top: Vec<&str> = paths
            .iter()
            .copied()
            .filter(|p| p.matches('/').count() == 1)
            .collect();
        let mut sorted = top.clone();
        sorted.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        assert_eq!(top, sorted);
        // Parents always precede their contents.
        for (i, p) in paths.iter().enumerate() {
            if let Some((parent, _)) = p.rsplit_once('/') {
                assert!(paths[..i].contains(&parent), "{parent} sebelum {p}");
            }
        }
    }

    #[test]
    fn build_hash_is_sha256_of_content_across_buffer_sizes() {
        let tmp = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let f = tmp.path().join("besar.bin");
        fs::write(&f, &big).unwrap();
        let (m, hashes, _) = build_manifest(&[f]).unwrap();
        assert_eq!(m.entries()[0].size, 200_000);
        assert_eq!(hashes, vec![sha(&big)]);
    }

    #[cfg(unix)]
    #[test]
    fn build_skips_symlinks_inside_and_at_top_level() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir(&root).unwrap();
        make_tree(
            &root,
            &[
                TreeItem::file("nyata.txt", b"x"),
                TreeItem::symlink("tautan", "nyata.txt"),
                TreeItem::symlink("tautan-dir", "."),
            ],
        )
        .unwrap();
        let top_link = tmp.path().join("atas");
        std::os::unix::fs::symlink(&root, &top_link).unwrap();
        let (m, hashes, set) = build_manifest(&[root.clone(), top_link.clone()]).unwrap();
        assert_eq!(
            names(&m),
            vec![
                ("r", EntryKind::Directory),
                ("r/nyata.txt", EntryKind::File)
            ]
        );
        assert_eq!(hashes, vec![sha(b"x")]);
        let abs_root = std::path::absolute(&root).unwrap();
        assert_eq!(
            set.skipped(),
            &[
                abs_root.join("tautan"),
                abs_root.join("tautan-dir"),
                std::path::absolute(&top_link).unwrap()
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn build_skips_fifo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir(&root).unwrap();
        let fifo = root.join("pipa");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        let (m, hashes, set) = build_manifest(&[root]).unwrap();
        assert_eq!(names(&m), vec![("r", EntryKind::Directory)]);
        assert!(hashes.is_empty());
        assert_eq!(set.skipped().len(), 1);
    }

    #[test]
    fn build_rejects_duplicate_basename() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("p")).unwrap();
        fs::create_dir(tmp.path().join("q")).unwrap();
        fs::write(tmp.path().join("p/x"), b"1").unwrap();
        fs::write(tmp.path().join("q/x"), b"2").unwrap();
        let err = build_manifest(&[tmp.path().join("p/x"), tmp.path().join("q/x")]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn build_rejects_non_utf8_name_naming_the_path() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().unwrap();
        let bad = tmp.path().join(std::ffi::OsStr::from_bytes(b"bad\xff.txt"));
        if fs::write(&bad, b"x").is_err() {
            return; // APFS rejects non-UTF-8 names, so this test needs a different filesystem.
        }
        let err = build_manifest(&[bad]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("bad"), "{err}");
        // Check nested names as well.
        let dir = tmp.path().join("d");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(std::ffi::OsStr::from_bytes(b"x\xfe")), b"x").unwrap();
        let err = build_manifest(&[dir]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    fn unreadable_first_file(root: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let f = root.join("000-tak-terbaca");
        fs::write(&f, b"rahasia").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o000)).unwrap();
    }

    #[cfg(unix)]
    fn cannot_read(root: &Path) -> bool {
        fs::File::open(root.join("000-tak-terbaca")).is_ok() // For example, when running as root
    }

    #[cfg(unix)]
    #[test]
    fn limits_depth_checked_before_hashing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir(&root).unwrap();
        unreadable_first_file(&root);
        let mut deep = root.clone();
        for _ in 0..MAX_DEPTH {
            deep.push("d");
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("f"), b"x").unwrap();
        // "r" (1) + MAX_DEPTH directories + "f" exceeds MAX_DEPTH.
        let err = build_manifest(std::slice::from_ref(&root)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{err}");
        assert!(err.to_string().contains("depth"), "{err}");
        assert!(!cannot_read(&root) || err.kind() != io::ErrorKind::PermissionDenied);
    }

    #[cfg(unix)]
    #[test]
    fn limits_entry_count_checked_before_hashing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir(&root).unwrap();
        unreadable_first_file(&root);
        for i in 0..MAX_ENTRIES {
            fs::write(root.join(format!("f{i:05}")), b"").unwrap();
        }
        // 1 (r) + 1 (000) + MAX_ENTRIES > MAX_ENTRIES.
        let err = build_manifest(std::slice::from_ref(&root)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{err}");
        assert!(err.to_string().contains("Too many entries"), "{err}");
        // With no unreadable files, the exact limit succeeds.
        use std::os::unix::fs::PermissionsExt;
        let bad = root.join("000-tak-terbaca");
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(&bad).unwrap();
        fs::remove_file(root.join("f00000")).unwrap();
        let (m, hashes, _) = build_manifest(&[root]).unwrap();
        assert_eq!(m.entries().len(), MAX_ENTRIES);
        assert_eq!(hashes.len(), MAX_ENTRIES - 1);
    }

    #[test]
    fn limits_component_and_path_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        // Common filesystems allow 255-byte components. Reject 256 bytes before opening.
        let ok = tmp.path().join("x".repeat(MAX_COMPONENT_BYTES));
        if fs::write(&ok, b"1").is_ok() {
            assert!(build_manifest(&[ok]).is_ok());
        }
        let long = tmp.path().join("y".repeat(MAX_COMPONENT_BYTES + 1));
        let err = build_manifest(&[long]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn invalid_names_surface_as_invalid_input() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("CON");
        fs::write(&f, b"x").unwrap();
        let err = build_manifest(&[f]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    fn one_file(content: &[u8]) -> (tempfile::TempDir, PathBuf, SourceSet) {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("sumber.bin");
        fs::write(&f, content).unwrap();
        let (_, _, set) = build_manifest(std::slice::from_ref(&f)).unwrap();
        (tmp, f, set)
    }

    #[test]
    fn source_open_ok_returns_handle_at_start() {
        let (_tmp, _f, set) = one_file(b"abc");
        let mut s = String::new();
        std::io::Read::read_to_string(&mut set.open(0).unwrap(), &mut s).unwrap();
        assert_eq!(s, "abc");
        // Repeated opens are allowed.
        assert!(set.open(0).is_ok());
    }

    #[test]
    fn source_changed_when_size_differs() {
        let (_tmp, f, set) = one_file(b"abc");
        fs::write(&f, b"abcdef").unwrap();
        let err = set.open(0).unwrap_err();
        assert!(is_source_changed(&err), "{err}");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!is_source_changed(&io::Error::other("lain")));
    }

    #[test]
    fn source_changed_when_mtime_differs() {
        let (_tmp, f, set) = one_file(b"abc");
        let file = fs::OpenOptions::new().write(true).open(&f).unwrap();
        let old = file.metadata().unwrap().modified().unwrap();
        file.set_modified(old + std::time::Duration::from_secs(10))
            .unwrap();
        assert!(is_source_changed(&set.open(0).unwrap_err()));
    }

    #[test]
    fn source_changed_when_file_removed() {
        let (_tmp, f, set) = one_file(b"abc");
        fs::remove_file(&f).unwrap();
        assert!(is_source_changed(&set.open(0).unwrap_err()));
    }

    #[cfg(unix)]
    #[test]
    fn source_changed_when_replaced_with_same_size_and_content() {
        let (tmp, f, set) = one_file(b"abc");
        let old = fs::metadata(&f).unwrap().modified().unwrap();
        // Create the replacement while the old file still exists to guarantee a distinct inode.
        let replacement = tmp.path().join("ganti.tmp");
        fs::write(&replacement, b"abc").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(old)
            .unwrap();
        fs::rename(&replacement, &f).unwrap();
        // Same size, contents and mtime. Only the inode differs.
        assert!(is_source_changed(&set.open(0).unwrap_err()));
    }

    #[cfg(unix)]
    #[test]
    fn source_replaced_by_symlink_is_not_followed() {
        let (tmp, f, set) = one_file(b"abc");
        let other = tmp.path().join("lain.bin");
        fs::write(&other, b"abc").unwrap();
        fs::remove_file(&f).unwrap();
        std::os::unix::fs::symlink(&other, &f).unwrap();
        let err = set.open(0).unwrap_err();
        assert!(is_source_changed(&err), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn build_fails_when_source_replaced_by_symlink_after_scan() {
        // Hashing also uses open_checked. Exercise it through SourceSet.
        let (tmp, f, set) = one_file(b"abc");
        fs::remove_file(&f).unwrap();
        std::os::unix::fs::symlink(tmp.path(), &f).unwrap();
        let mut buffer = vec![0u8; 16];
        let err = hash_source(&set, 0, &mut buffer, &mut |_, _| Ok(())).unwrap_err();
        assert!(is_source_changed(&err));
    }

    #[test]
    fn hash_detects_growth_between_scan_and_read() {
        let (_tmp, f, set) = one_file(b"abc");
        fs::write(&f, b"abcd").unwrap();
        let mut buffer = vec![0u8; 16];
        assert!(is_source_changed(
            &hash_source(&set, 0, &mut buffer, &mut |_, _| Ok(())).unwrap_err()
        ));
    }

    #[cfg(unix)]
    #[test]
    fn build_5000_small_files_under_low_nofile_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("banyak");
        fs::create_dir(&root).unwrap();
        for i in 0..5_000u32 {
            fs::write(root.join(format!("f{i:04}")), i.to_string()).unwrap();
        }
        let (m, hashes, set) = crate::testkit::ws15::with_nofile_limit(64, || {
            build_manifest(std::slice::from_ref(&root))
        })
        .unwrap()
        .unwrap();
        assert_eq!(m.entries().len(), 5_001);
        assert_eq!(hashes.len(), 5_000);
        for (n, hash) in hashes.iter().enumerate() {
            assert_eq!(*hash, sha(n.to_string().as_bytes()), "berkas {n}");
        }
        assert_eq!(set.len(), 5_001);
    }

    #[cfg(unix)]
    #[test]
    fn nofile_limit_is_restored_even_on_panic() {
        use rustix::process::{getrlimit, Resource};
        let before = getrlimit(Resource::Nofile);
        let result = std::panic::catch_unwind(|| {
            let _ = crate::testkit::ws15::with_nofile_limit(64, || {
                assert_eq!(getrlimit(Resource::Nofile).current, Some(64));
                panic!("sengaja");
            });
        });
        assert!(result.is_err());
        assert_eq!(getrlimit(Resource::Nofile), before);
    }
}
