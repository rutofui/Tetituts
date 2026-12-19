//! Windows staging pins directory handles while files are verified and published.

mod private;
pub(super) use private::ensure_private_dir;

use super::input;
use super::windows_support::{
    join_manifest, keeps_staged_code, retry_transient, wide_path, MOVE_RETRY_BUDGET_MS,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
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

// Remaining limitations awaiting physical Windows validation (GF-WIN.9). Windows lacks `openat`,
// so named operations use full paths. To reduce races, hold destination and staging directory
// handles without `FILE_SHARE_DELETE` throughout the transaction to prevent rename or removal of
// these directories and their parents. Check the destination and each path component for
// FILE_ATTRIBUTE_REPARSE_POINT after pinning. Staging subdirectories remain unlocked. As on Unix,
// this module trusts local processes with the same privileges. Whole-tree `publish` briefly
// releases the staging handle. Destination ACLs are neither checked nor tightened (see
// `private::ensure_private_dir`).

/// Move without overwriting or copying across volumes. Omit `MOVEFILE_REPLACE_EXISTING` and
/// `MOVEFILE_COPY_ALLOWED`.
fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    // Check first because moving a directory onto an existing name can return other errors.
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
    // SAFETY: Both buffers are NUL-terminated and live for the call.
    let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Pin the directory without following reparse points or sharing deletion and rename rights.
/// Inspect attributes through the handle.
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

/// Reject reparse points in the path or any component except the drive prefix and root.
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

/// Delete one entry without following reparse points. Remove the link and leave its target intact.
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

#[cfg(feature = "net")]
pub(crate) fn receive_volume(path: &Path) -> io::Result<u64> {
    Ok(file_id(&pin_directory(path)?)?[0])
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
    // Hold these handles to prevent destination or staging renames and deletions.
    _destination_pin: File,
    dir: PathBuf,
    pin: Option<File>,
    pub(super) name: String,
    pub(super) published: bool,
    cleaned: bool,
}

impl Stage {
    pub(super) fn create_dir(&self, path: &str) -> io::Result<()> {
        fs::create_dir(join_manifest(&self.dir, path))
    }

    pub(super) fn create_file(&self, path: &str) -> io::Result<()> {
        use std::io::Write;
        let target = join_manifest(&self.dir, path);
        let _pin = open_file(&target, true)?;
        let mut zone = target.into_os_string();
        zone.push(":Zone.Identifier");
        // Mark before publication, including empty files. Never silently
        // publish an unmarked file if the volume cannot store the stream.
        let mut ads = OpenOptions::new()
            .create_new(true)
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(zone)?;
        ads.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
        ads.flush()
    }

    pub(super) fn open_for_write(&self, path: &str) -> io::Result<File> {
        open_file(&join_manifest(&self.dir, path), false)
    }

    pub(super) fn remove_entry(&self, name: &str) -> io::Result<()> {
        remove_entry(&self.dir.join(name))
    }

    pub(super) fn entry_mover() -> impl FnMut(&Self, &str, &str) -> io::Result<()> {
        // All entries in one publish call share a single retry budget.
        let mut retry_budget = MOVE_RETRY_BUDGET_MS;
        move |stage, name, target| {
            let source = stage.dir.join(name);
            if fs::symlink_metadata(&source)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true)
            {
                return Err(io::Error::other("missing or linked staging entry"));
            }
            let destination = stage.destination.join(target);
            retry_transient(&mut retry_budget, || move_no_replace(&source, &destination))
        }
    }

    // A persistent sharing violation or access denial is also retryable (GF-WIN.9).
    pub(super) fn keeps_staged(error: &io::Error) -> bool {
        error.kind() == ErrorKind::AlreadyExists
            || error.raw_os_error().is_some_and(keeps_staged_code)
    }

    pub(super) fn identity(&self) -> io::Result<super::StageIdentity> {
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
        // After pinning, parent components cannot be replaced.
        reject_reparse_components(destination)?;

        let dir = destination.join(&name);
        private::create(&dir)?;
        let pin = match pin_directory(&dir).and_then(|pin| {
            private::check_owner(&pin)?;
            Ok(pin)
        }) {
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

    pub(super) fn clean(&mut self) -> io::Result<()> {
        if self.cleaned {
            return Ok(());
        }
        self.pin = None;
        let mut budget = MOVE_RETRY_BUDGET_MS;
        retry_transient(&mut budget, || remove_entry(&self.dir))?;
        self.cleaned = true;
        Ok(())
    }

    pub(super) fn check_name(&self) -> io::Result<()> {
        if self.pin.is_none() {
            return Err(io::Error::other("staging directory is no longer pinned"));
        }
        Ok(())
    }

    pub(super) fn publish(&mut self, name: &str) -> io::Result<()> {
        self.check_name()?;
        if name.eq_ignore_ascii_case(&self.name) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        // Release the directory handle before moving it or the move will fail.
        self.pin = None;
        let mut budget = MOVE_RETRY_BUDGET_MS;
        let destination = self.destination.join(name);
        let result = retry_transient(&mut budget, || move_no_replace(&self.dir, &destination));
        match result {
            Ok(()) => {
                self.published = true;
                Ok(())
            }
            Err(error) => {
                // An occupied name leaves the transfer available for a different name.
                self.pin = pin_directory(&self.dir).ok();
                Err(error)
            }
        }
    }
}

/// Open the staged file without following reparse points and verify the handle.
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
