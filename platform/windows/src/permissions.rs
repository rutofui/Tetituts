//! Status izin OS. Windows tidak punya TCC; satu-satunya pembatas relevan adalah UIPI
//! (tingkat integritas proses). Galat dispatch/hook per target tetap dilaporkan oleh `inject`/
//! `capture` (T-5); di sini hanya keadaan proses sendiri.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `permissions::Os::new() -> io::Result<Os>` (impl `OsPermissions`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Pemetaan (kecocokan-port.md 3.3, kolom win): `PostEvents`/`ListenEvents`/`Accessibility`/
//! `Pasteboard`/`LocalNetwork` = `NotApplicable`. Satu pengecualian yang jujur: proses ber-integritas
//! Rendah (sandbox) tidak bisa menyuntik/memasang hook ke jendela integritas Sedang ke atas (UIPI),
//! jadi `PostEvents`/`ListenEvents` = `Denied`. `Bluetooth` = `Unknown` (akses radio WinRT belum
//! tersedia di windows-sys). Integritas tak terbaca -> tetap `NotApplicable`.
//! `request` tidak punya dialog untuk dipicu: selalu `Unsupported`.
//!
//! Gerbang `lib.rs` agar tes murni jalan di host: `#[cfg(any(windows, test))] pub mod permissions;`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::io;
use tetituts::ports::{OsPermissions, PermKind, PermState, PermStatus};

// RID label wajib (`SECURITY_MANDATORY_*_RID`).
const RID_MEDIUM: u32 = 0x2000;

/// Status dari RID integritas proses sendiri (`None` = tak terbaca).
fn status_from_integrity(rid: Option<u32>) -> PermStatus {
    let mut s = PermStatus::uniform(PermState::NotApplicable);
    s.bluetooth = PermState::Unknown;
    if rid.is_some_and(|r| r < RID_MEDIUM) {
        s.post_events = PermState::Denied;
        s.listen_events = PermState::Denied;
    }
    s
}

pub struct Os {
    _private: (),
}

impl Os {
    pub fn new() -> io::Result<Os> {
        Ok(Os { _private: () })
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE};
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// RID integritas token proses (`None` bila tidak dapat dibaca).
    unsafe fn integrity_rid(proc: HANDLE) -> Option<u32> {
        let mut tok: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(proc, TOKEN_QUERY, &mut tok) == 0 {
            return None;
        }
        // u64 agar selaras 8 byte untuk TOKEN_MANDATORY_LABEL
        let mut buf = [0u64; 32];
        let mut len = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenIntegrityLevel,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(&buf) as u32,
            &mut len,
        );
        CloseHandle(tok);
        if ok == 0 || (len as usize) < std::mem::size_of::<TOKEN_MANDATORY_LABEL>() {
            return None;
        }
        let sid = (*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
        if sid.is_null() {
            return None;
        }
        let count_ptr = GetSidSubAuthorityCount(sid);
        if count_ptr.is_null() {
            return None;
        }
        let n = *count_ptr;
        if n == 0 {
            return None;
        }
        let sub_ptr = GetSidSubAuthority(sid, u32::from(n) - 1);
        if sub_ptr.is_null() {
            return None;
        }
        Some(*sub_ptr)
    }

    /// RID integritas token proses ini (sub-otoritas terakhir SID label).
    pub fn own_integrity_rid() -> Option<u32> {
        unsafe { integrity_rid(GetCurrentProcess()) }
    }

    /// Benar bila `pid` berjalan pada integritas lebih tinggi daripada proses ini (UIPI memblokir hook LL).
    pub fn is_pid_higher_integrity(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let target = integrity_rid(h);
            CloseHandle(h);
            let own = own_integrity_rid();
            matches!((own, target), (Some(o), Some(t)) if t > o)
        }
    }
}

impl OsPermissions for Os {
    fn status(&self) -> PermStatus {
        #[cfg(windows)]
        let rid = sys::own_integrity_rid();
        #[cfg(not(windows))]
        let rid = None;
        status_from_integrity(rid)
    }

    fn request(&self, _which: PermKind) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "permissions: tidak ada dialog izin di Windows",
        ))
    }
}

#[cfg(windows)]
pub(crate) fn is_pid_higher_integrity(pid: u32) -> bool {
    sys::is_pid_higher_integrity(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medium_and_above_or_unknown_are_not_applicable() {
        for rid in [Some(0x2000), Some(0x3000), Some(0x4000), None] {
            let s = status_from_integrity(rid);
            assert_eq!(s.post_events, PermState::NotApplicable, "{rid:?}");
            assert_eq!(s.listen_events, PermState::NotApplicable);
            assert_eq!(s.accessibility, PermState::NotApplicable);
            assert_eq!(s.local_network, PermState::NotApplicable);
            assert_eq!(s.pasteboard, PermState::NotApplicable);
            assert_eq!(s.bluetooth, PermState::Unknown);
        }
    }

    #[test]
    fn low_integrity_denies_injection_and_hooks() {
        for rid in [0x0000, 0x1000] {
            let s = status_from_integrity(Some(rid));
            assert_eq!(s.post_events, PermState::Denied);
            assert_eq!(s.listen_events, PermState::Denied);
            assert_eq!(s.accessibility, PermState::NotApplicable);
        }
    }

    #[test]
    fn request_is_unsupported() {
        let e = Os::new()
            .unwrap()
            .request(PermKind::PostEvents)
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
        assert_eq!(Os::new().unwrap().status().bluetooth, PermState::Unknown);
    }
}
