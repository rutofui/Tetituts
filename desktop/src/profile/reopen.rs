//! One local signal per locked profile. It can only raise the existing
//! window. It carries no CLI arguments, paths, settings or control requests.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{Builder, JoinHandle};

pub(super) struct Listener {
    stop: Arc<AtomicBool>,
    wake: local::Sender,
    worker: Option<JoinHandle<()>>,
}

impl Listener {
    pub(super) fn start(directory: &Path, show: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (wake, inbox) = local::listen(directory)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = Builder::new()
            .name("profile-reopen".into())
            .spawn(move || {
                while let Ok(requested) = inbox.wait() {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    if requested {
                        show();
                    }
                }
            })?;
        Ok(Self {
            stop,
            wake,
            worker: Some(worker),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // No polling or timeout on the idle path. Wake the owner before the
        // profile lock is released so it can't consume another launch.
        let _ = self.wake.signal();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn request(directory: &Path) -> io::Result<()> {
    local::connect(directory)?.signal()
}

#[cfg(windows)]
mod local {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
    };

    pub(super) struct Sender(Arc<OwnedHandle>);

    fn name(directory: &Path) -> io::Result<Vec<u16>> {
        let path = directory.canonicalize()?;
        let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
        Ok(format!(r"Local\Tetituts.Reopen.{key:x}")
            .encode_utf16()
            .chain([0])
            .collect())
    }

    pub(super) fn listen(directory: &Path) -> io::Result<(Sender, Sender)> {
        let name = name(directory)?;
        // SAFETY: allow the default DACL, no inheritance, auto-reset, valid UTF-16 name.
        let raw = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        // SAFETY: CreateEventW supplied one owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        if exists {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let event = Arc::new(event);
        Ok((Sender(event.clone()), Sender(event)))
    }

    pub(super) fn connect(directory: &Path) -> io::Result<Sender> {
        let name = name(directory)?;
        // SAFETY: NUL-terminated name. Request only the right to signal.
        let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenEventW returned one owned handle.
        Ok(Sender(Arc::new(unsafe {
            OwnedHandle::from_raw_handle(raw)
        })))
    }

    impl Sender {
        pub(super) fn signal(&self) -> io::Result<()> {
            // SAFETY: the event handle is live for the call.
            if unsafe { SetEvent(self.0.as_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub(super) fn wait(&self) -> io::Result<bool> {
            // SAFETY: the worker holds a strong reference throughout the wait.
            if unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            Ok(true)
        }
    }
}

#[cfg(unix)]
mod local {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::os::unix::net::UnixDatagram;
    use std::path::PathBuf;

    const SOCKET: &str = "reopen.sock";

    pub(super) struct Sender(UnixDatagram);
    pub(super) struct Inbox {
        socket: UnixDatagram,
        path: PathBuf,
        identity: (u64, u64),
    }

    fn identity(path: &Path) -> io::Result<(u64, u64)> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_socket() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok((meta.dev(), meta.ino()))
    }

    // sockaddr_un.sun_path is limited to 104 bytes on macOS and 108 on Linux.
    // Resolve long paths through a short, private alias for the duration of
    // bind/connect only. The socket still lives inside the locked profile.
    // Never change the working directory of this multithreaded process.
    fn at_socket<T>(path: &Path, operation: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
        use std::os::unix::fs::{symlink, PermissionsExt};
        if path.as_os_str().len() < 104 {
            return operation(path);
        }
        let alias = tempfile::Builder::new()
            .prefix("tetituts-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let short = alias.path().join("profile");
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        symlink(std::path::absolute(parent)?, &short)?;
        operation(&short.join(SOCKET))
    }

    pub(super) fn listen(directory: &Path) -> io::Result<(Sender, Inbox)> {
        let path = directory.join(SOCKET);
        // Only the lock holder reaches this code. A forced exit can leave the
        // socket behind. Never replace a regular file or follow a symlink.
        match identity(&path) {
            Ok(_) => fs::remove_file(&path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let socket = at_socket(&path, |p| UnixDatagram::bind(p))?;
        let inbox = Inbox {
            socket,
            identity: identity(&path)?,
            path,
        };
        Ok((connect(directory)?, inbox))
    }

    pub(super) fn connect(directory: &Path) -> io::Result<Sender> {
        let path = directory.join(SOCKET);
        identity(&path)?;
        let sender = UnixDatagram::unbound()?;
        sender.set_nonblocking(true)?;
        at_socket(&path, |p| sender.connect(p))?;
        Ok(Sender(sender))
    }

    impl Sender {
        pub(super) fn signal(&self) -> io::Result<()> {
            loop {
                match self.0.send(&[1]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => return result.map(|_| ()),
                }
            }
        }
    }

    impl Inbox {
        pub(super) fn wait(&self) -> io::Result<bool> {
            let mut payload = [0; 2];
            loop {
                match self.socket.recv(&mut payload) {
                    // Recheck shutdown even when a full inbox consists of invalid data.
                    Ok(n) => return Ok(n == 1 && payload[0] == 1),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                    Err(e) => return Err(e),
                }
            }
        }
    }

    impl Drop for Inbox {
        fn drop(&mut self) {
            if identity(&self.path).ok() == Some(self.identity) {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}
