//! Reserve cursor changes across profiles on the same Windows session.
//!
//! A named handle disappears with the process. A single string atom survives
//! termination until we remove it, so another instance can distinguish an
//! interrupted change from a running controller or a clean desktop. No file
//! I/O, clipboard contents, or device identifiers are involved.
//! https://learn.microsoft.com/windows/win32/dataxchg/about-atom-tables

use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::null;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::DataExchange::{GlobalAddAtomW, GlobalDeleteAtom, GlobalFindAtomW};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::CreateMutexW;

pub(super) struct Reservation {
    _handle: OwnedHandle,
    name: Vec<u16>,
}

impl Reservation {
    pub(super) fn acquire() -> io::Result<Self> {
        let mut session = 0;
        // SAFETY: the output pointer is valid for the duration of the call.
        if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Self::named(&format!("Tetituts.SystemCursor.v1.{session}"))
    }

    pub(super) fn named(name: &str) -> io::Result<Self> {
        let gate: Vec<_> = format!(r"Local\{name}").encode_utf16().chain([0]).collect();
        // SAFETY: the name is NUL terminated. No thread owns this mutex.
        // Exclusive creation gives us the reservation without blocking the hook.
        let raw = unsafe { CreateMutexW(null(), 0, gate.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        // SAFETY: CreateMutexW returns one owned handle even when it already exists.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if exists {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(Self {
            _handle: handle,
            name: name.encode_utf16().chain([0]).collect(),
        })
    }

    fn marker(&self) -> u16 {
        // SAFETY: name is a NUL-terminated session-specific string.
        unsafe { GlobalFindAtomW(self.name.as_ptr()) }
    }

    pub(super) fn mark(&self) -> io::Result<()> {
        // Adopt a previous interruption without increasing the reference count.
        if self.marker() == 0 && unsafe { GlobalAddAtomW(self.name.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn restore(&self, active: bool, reload: impl FnOnce() -> bool) -> bool {
        let marker = self.marker();
        if !active && marker == 0 {
            return true;
        }
        if !reload() {
            return false;
        }
        if marker != 0 && self.marker() == marker {
            // SAFETY: drop the reference created by mark only after a successful reload.
            unsafe { GlobalDeleteAtom(marker) };
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Use a private key and a fake reload. Never change the user's cursors.
    #[test]
    fn interrupted_changes_are_retried_until_success_without_disturbing_other_profiles() {
        let name = format!("Tetituts.CursorTest.{}", std::process::id());
        let owner = Reservation::named(&name).unwrap();
        assert!(owner.restore(false, || panic!("clean startup must not reset the cursor")));
        owner.mark().unwrap();
        assert!(
            matches!(Reservation::named(&name), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
        );
        let marker = owner.marker();
        assert_ne!(marker, 0);
        drop(owner); // the previous process exited without restoring the cursor
        let successor = Reservation::named(&name).unwrap();
        assert_eq!(successor.marker(), marker);
        assert!(!successor.restore(false, || false));
        assert_eq!(successor.marker(), marker);
        successor.mark().unwrap();
        assert!(successor.restore(false, || true));
        assert_eq!(successor.marker(), 0);
        assert!(successor.restore(false, || panic!("already restored")));
    }
}
