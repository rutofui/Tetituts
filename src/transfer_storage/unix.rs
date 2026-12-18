//! Descriptor-relative staging and private directories on Linux and macOS.

use super::input;
use rustix::{
    fd::OwnedFd,
    fs::{
        fchmod, fstat, mkdirat, openat, renameat_with, statat, unlinkat, AtFlags, Dir, Mode,
        OFlags, RenameFlags, Stat, CWD,
    },
    io::Errno,
    process::geteuid,
};
use std::{
    fs::{self, File},
    io::{self, ErrorKind},
    path::{Component, Path},
};

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Milik pengguna saat ini dan tidak dapat ditulis pihak lain.
pub(super) fn is_safe_destination(path: &Path) -> io::Result<bool> {
    let fd = openat(CWD, path, DIRECTORY_FLAGS, Mode::empty())?;
    owner_only_writable(&fd)
}

fn owner_only_writable(fd: &OwnedFd) -> io::Result<bool> {
    let metadata = fstat(fd)?;
    Ok(metadata.st_uid == geteuid().as_raw() && metadata.st_mode & 0o022 == 0)
}

/// Membuat (bila belum ada) direktori bermode 0700 milik pengguna. Yang sudah
/// ada harus direktori sungguhan milik pengguna; modenya dipaksa ke 0700.
pub(super) fn ensure_private_dir(path: &Path) -> io::Result<()> {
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
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error),
    }
    let fd = openat(CWD, path, DIRECTORY_FLAGS, Mode::empty()).map_err(|error| {
        if error == Errno::LOOP {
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
    if !owner_only_writable(&directory)? {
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
    pub(super) name: String,
    pub(super) published: bool,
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

pub(super) fn rename_error(error: Errno) -> io::Error {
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
    pub(super) fn create_dir(&self, path: &str) -> io::Result<()> {
        with_parent(&self.directory, path, |parent, name| {
            mkdirat(parent, name, Mode::RWXU)?;
            Ok(())
        })
    }

    pub(super) fn create_file(&self, path: &str) -> io::Result<()> {
        open_file(
            &self.directory,
            path,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY,
        )
        .map(drop)
    }

    pub(super) fn open_for_write(&self, path: &str) -> io::Result<File> {
        let file = open_file(&self.directory, path, OFlags::WRONLY)?;
        #[cfg(target_os = "macos")]
        quarantine(&file);
        Ok(file)
    }

    pub(super) fn remove_entry(&self, name: &str) -> io::Result<()> {
        remove_entry(&self.directory, name)
    }

    pub(super) fn entry_mover() -> impl FnMut(&Self, &str, &str) -> io::Result<()> {
        |stage, name, target| {
            rename_exclusively(&stage.directory, name, &stage.destination, target)
                .map_err(rename_error)
        }
    }

    pub(super) fn keeps_staged(error: &io::Error) -> bool {
        matches!(
            error.kind(),
            ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty
        )
    }

    pub(super) fn identity(&self) -> io::Result<super::StageIdentity> {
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

    pub(super) fn clean(&mut self) -> io::Result<()> {
        if self.cleaned {
            return Ok(());
        }
        clear_directory(&self.directory)?;
        self.check_name()?;
        unlinkat(&self.destination, self.name.as_str(), AtFlags::REMOVEDIR)?;
        self.cleaned = true;
        Ok(())
    }

    pub(super) fn check_name(&self) -> io::Result<Stat> {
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

    pub(super) fn publish(&mut self, name: &str) -> io::Result<()> {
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
fn quarantine(file: &File) {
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
