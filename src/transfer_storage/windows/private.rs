//! Windows directory ownership and creation with a protected DACL.

use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
};

use std::os::windows::{
    ffi::OsStrExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_FILE_OBJECT,
        },
        GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
        TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::CreateDirectoryW,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};
struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: only buffers allocated by the security APIs use this owner.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid_text(sid: *mut std::ffi::c_void) -> io::Result<String> {
    if sid.is_null() {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let mut text = std::ptr::null_mut();
    // SAFETY: the caller retains the SID's buffer. On success Windows
    // returns a NUL terminated ASCII SID encoded as UTF-16.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _guard = Local(text.cast());
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, len,
        )))
    }
}

fn account() -> io::Result<String> {
    let mut raw = std::ptr::null_mut();
    let mut size = 0;
    // A TOKEN_USER plus the maximum supported SID fits in this aligned buffer.
    let mut words = [0usize; 64];
    // SAFETY: all out pointers are writable, and the token and caller-owned
    // buffer outlive the conversion of the SID embedded in TOKEN_USER.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(raw);
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            words.as_mut_ptr().cast(),
            std::mem::size_of_val(&words) as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        sid_text((*words.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

pub(super) fn check_owner(file: &fs::File) -> io::Result<()> {
    let mut sid = std::ptr::null_mut();
    let mut sd = std::ptr::null_mut();
    // SAFETY: the file owns a live handle. The descriptor owns the SID.
    let error = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let _descriptor = Local(sd);
    if sid_text(sid)? != account()? {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn create(path: &Path) -> io::Result<()> {
    let user = account()?;
    // Set the protected DACL during creation so even the first file is private.
    let acl: Vec<_> = format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)\0")
        .encode_utf16()
        .collect();
    let mut path: Vec<_> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(ErrorKind::InvalidInput.into());
    }
    path.push(0);
    let mut sd = std::ptr::null_mut();
    // SAFETY: the two UTF-16 strings are terminated. The descriptor is kept
    // alive until CreateDirectoryW returns, including on creation failure.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            1,
            &mut sd,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let _descriptor = Local(sd);
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        if CreateDirectoryW(path.as_ptr(), &attrs) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    match create(path) {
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
