//! Windows process ownership for the verified, current-user installer.

use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::{size_of, size_of_val};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{from_ref, null, null_mut};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_SUCCESS,
    FILETIME, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
    GetProcessId, GetProcessTimes, InitializeProcThreadAttributeList, OpenProcess,
    QueryFullProcessImageNameW, ResumeThread, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    STARTUPINFOEXW,
};

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Embedded NUL in Windows path or arguments",
        ));
    }
    units.push(0);
    Ok(units)
}

pub(super) fn replace(source: &Path, destination: &Path) -> io::Result<()> {
    let source = wide(source.as_os_str())?;
    let destination = wide(destination.as_os_str())?;
    // Both paths are terminated and remain live for the move.
    check(unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    })
}

pub(super) fn registration_matches(install_dir: &Path, version: &str) -> io::Result<bool> {
    let key = wide(OsStr::new(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Tetituts",
    ))?;
    for (name, expected) in [
        ("DisplayVersion", OsString::from(version)),
        ("MainBinaryName", OsString::from("tetituts-desktop.exe")),
        ("InstallLocation", quoted(install_dir)),
        (
            "UninstallString",
            quoted(&install_dir.join("uninstall.exe")),
        ),
    ] {
        let name = wide(OsStr::new(name))?;
        let mut value = vec![0u16; 32_768];
        let mut bytes = size_of_val(value.as_slice()) as u32;
        // RegGetValueW includes the string terminator in the number of bytes returned.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                value.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => return Ok(false),
            ERROR_SUCCESS => {}
            error => return Err(io::Error::from_raw_os_error(error as i32)),
        }
        value.truncate(bytes as usize / size_of::<u16>());
        if value != wide(&expected)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn quoted(path: &Path) -> OsString {
    let mut value = OsString::from("\"");
    value.push(path);
    value.push("\"");
    value
}

fn exited(handle: HANDLE, timeout: Duration) -> io::Result<bool> {
    let start = Instant::now();
    loop {
        // INFINITE is a sentinel. Round positive sub-millisecond waits up.
        let remaining = timeout.saturating_sub(start.elapsed());
        let millis = remaining
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(u32::MAX - 1)) as u32;
        match unsafe { WaitForSingleObject(handle, millis) } {
            WAIT_OBJECT_0 => return Ok(true),
            WAIT_TIMEOUT if start.elapsed() >= timeout => return Ok(false),
            WAIT_TIMEOUT => continue,
            WAIT_FAILED => return Err(io::Error::last_os_error()),
            _ => return Err(io::Error::other("Unexpected process wait result")),
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct Identity {
    pub(super) pid: u32,
    created: u64,
    pub(super) image: PathBuf,
}

impl Identity {
    pub(super) fn current() -> io::Result<Self> {
        // GetCurrentProcess returns a borrowed pseudo-handle.
        Self::from_handle(unsafe { GetCurrentProcess() })
    }

    pub(super) fn child(child: &std::process::Child) -> io::Result<Self> {
        Self::from_handle(child.as_raw_handle())
    }

    fn from_handle(handle: HANDLE) -> io::Result<Self> {
        let pid = unsafe { GetProcessId(handle) };
        if pid == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut created = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        check(unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) })?;
        let created = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
        let mut name = vec![0u16; 32_768];
        let mut length = name.len() as u32;
        check(unsafe { QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut length) })?;
        let image = PathBuf::from(OsString::from_wide(&name[..length as usize]));
        Ok(Self {
            pid,
            created,
            image,
        })
    }

    pub(super) fn alive(&self) -> io::Result<bool> {
        Ok(!self.wait(Duration::ZERO)?)
    }

    pub(super) fn wait(&self, timeout: Duration) -> io::Result<bool> {
        if self.pid == 0 || self.created == 0 || !self.image.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid Windows process identity",
            ));
        }
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                self.pid,
            )
        };
        if raw.is_null() {
            let err = io::Error::last_os_error();
            // A PID with no associated process gives ERROR_INVALID_PARAMETER.
            if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                return Ok(true);
            }
            return Err(err);
        }
        // This handle continues to name this process even if its PID is recycled.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let raw = handle.as_raw_handle();
        if exited(raw, Duration::ZERO)? {
            return Ok(true);
        }
        let observed = match Self::from_handle(raw) {
            Ok(id) => id,
            Err(_) if exited(raw, Duration::ZERO)? => return Ok(true),
            Err(err) => return Err(err),
        };
        if observed.created != self.created {
            return Ok(true);
        }
        if observed.pid != self.pid || observed.image != self.image {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Windows process image does not match its recorded identity",
            ));
        }
        exited(raw, timeout)
    }
}

// The Win32 attribute list needs aligned storage and must be deleted before it is freed.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || bytes == 0 {
            return Err(err);
        }
        let mut words = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        check(unsafe {
            InitializeProcThreadAttributeList(words.as_mut_ptr().cast(), 1, 0, &mut bytes)
        })?;
        Ok(Self(words))
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

pub(super) struct Installer {
    // Closing the last job handle terminates unfinished members, including the suspended child.
    _job: OwnedHandle,
    process: OwnedHandle,
    thread: OwnedHandle,
}

impl Installer {
    pub(super) fn suspended(path: &Path, args: &OsStr) -> io::Result<Self> {
        if !path.is_absolute() || path.as_os_str().encode_wide().any(|c| c == u16::from(b'"')) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an absolute installer path",
            ));
        }
        let executable = wide(path.as_os_str())?;
        let mut cmd = OsString::from("\"");
        cmd.push(path);
        cmd.push("\" ");
        cmd.push(args);
        let mut command = wide(&cmd)?;

        let raw = unsafe { CreateJobObjectW(null(), null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )
        })?;

        // Windows requires the attribute value to outlive the attribute list.
        let job_handle = job.as_raw_handle();
        let mut attributes = Attributes::new()?;
        let list = attributes.0.as_mut_ptr().cast();
        check(unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                from_ref(&job_handle).cast(),
                size_of_val(&job_handle),
                null_mut(),
                null(),
            )
        })?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of_val(&startup) as u32;
        startup.lpAttributeList = list;
        let mut child = PROCESS_INFORMATION::default();
        // Job membership and suspension both take effect at creation. No handles are inherited.
        check(unsafe {
            CreateProcessW(
                executable.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW | CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
                null(),
                null(),
                &startup.StartupInfo,
                &mut child,
            )
        })?;
        Ok(Self {
            _job: job,
            // CreateProcessW returns ownership of both handles on success.
            process: unsafe { OwnedHandle::from_raw_handle(child.hProcess) },
            thread: unsafe { OwnedHandle::from_raw_handle(child.hThread) },
        })
    }

    pub(super) fn identity(&self) -> io::Result<Identity> {
        Identity::from_handle(self.process.as_raw_handle())
    }

    pub(super) fn run(self, timeout: Duration) -> io::Result<u32> {
        let before = unsafe { ResumeThread(self.thread.as_raw_handle()) };
        if before == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        if before != 1 {
            return Err(io::Error::other("Unexpected installer suspension count"));
        }
        if !exited(self.process.as_raw_handle(), timeout)? {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Windows installer timed out",
            ));
        }
        let mut code = 0;
        check(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) })?;
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_identity_rejects_wrong_image_and_distinguishes_pid_reuse() {
        let mut identity = Identity::current().unwrap();
        assert_eq!(identity.pid, std::process::id());
        assert!(identity.alive().unwrap());
        identity.image.set_extension("different");
        assert!(identity.alive().is_err());
        identity.created += 1;
        assert!(identity.wait(Duration::ZERO).unwrap());
    }

    #[test]
    fn suspended_job_child_returns_its_exit_code_and_dies_if_abandoned() {
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let launch = || {
            Installer::suspended(
                &shell,
                OsStr::new(r#"-NoLogo -NoProfile -NonInteractive -Command "exit 37""#),
            )
            .unwrap()
        };
        let child = launch();
        let id = child.identity().unwrap();
        assert!(!id.wait(Duration::from_millis(20)).unwrap());
        assert_eq!(child.run(Duration::from_secs(15)).unwrap(), 37);
        assert!(id.wait(Duration::from_secs(5)).unwrap());

        let abandoned = launch();
        let id = abandoned.identity().unwrap();
        drop(abandoned);
        assert!(id.wait(Duration::from_secs(5)).unwrap());
    }
}
