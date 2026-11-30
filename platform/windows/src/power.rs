//! Penjaga aktivitas (power request).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `power::Guard::new(opts: &AdapterOpts) -> io::Result<Guard>` (impl `PowerHint`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! Keputusan (kecocokan-port.md 3.3, kolom win): `PowerCreateRequest` + `PowerSetRequest(
//! PowerRequestSystemRequired)`, berbasis handle sehingga bebas utas (`SetThreadExecutionState`
//! terikat utas dan `Drop` bisa berjalan di utas lain). Layar tidak ditahan (setara mac:
//! `PreventUserIdleSystemSleep`). Drop = `PowerClearRequest` + `CloseHandle`. Bila pembuatan gagal,
//! penjaga kosong (tanpa efek) dikembalikan: petunjuk daya tidak boleh menggagalkan kontrol.
//! K70-69: `Guard::new` mematikan throttling daya proses (EcoQoS, `ProcessPowerThrottling`
//! dengan `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` dan `StateMask = 0`) sekali per pembuatan
//! agar timer jendela tersembunyi tidak ditunda. Dipilih di `new` (bukan saat hold) karena
//! efeknya level proses dan idempoten. Kegagalan (Windows lama) diabaikan.
//!
//! Gerbang `lib.rs` agar tes murni jalan di host: `#[cfg(any(windows, test))] pub mod power;`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use crate::AdapterOpts;
use std::io;
use tetituts::ports::PowerHint;

/// Alasan yang tampil di `powercfg /requests`: "tetituts[ profil]: alasan", UTF-16 ber-NUL,
/// dipotong ke `MAX_REASON` unit agar tetap wajar.
const MAX_REASON: usize = 256;

fn reason_text(profile: &str, reason: &str) -> Vec<u16> {
    let head = if profile.is_empty() {
        "tetituts".to_string()
    } else {
        format!("tetituts[{profile}]")
    };
    let mut v: Vec<u16> = format!("{head}: {reason}")
        .encode_utf16()
        .take(MAX_REASON)
        .collect();
    // jangan putus di tengah pasangan surrogate
    if v.last().is_some_and(|c| (0xD800..0xDC00).contains(c)) {
        v.pop();
    }
    v.push(0);
    v
}

pub struct Guard {
    profile: String,
}

impl Guard {
    pub fn new(opts: &AdapterOpts) -> io::Result<Guard> {
        #[cfg(windows)]
        sys::disable_power_throttling();
        Ok(Guard {
            profile: opts.profile.clone(),
        })
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, REASON_CONTEXT,
        REASON_CONTEXT_0,
    };

    /// Matikan EcoQoS untuk proses ini; hasil diabaikan (tidak didukung di Windows lama).
    pub fn disable_power_throttling() {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
        }
    }

    /// Handle power request; dilepas saat di-drop (di utas mana pun).
    pub struct Hold(HANDLE);

    // HANDLE kernel boleh dipakai/ditutup dari utas lain.
    unsafe impl Send for Hold {}

    impl Hold {
        pub fn acquire(reason: &mut [u16]) -> Option<Hold> {
            unsafe {
                let ctx = REASON_CONTEXT {
                    Version: 0, // POWER_REQUEST_CONTEXT_VERSION
                    Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                    Reason: REASON_CONTEXT_0 {
                        SimpleReasonString: reason.as_mut_ptr(),
                    },
                };
                let h = PowerCreateRequest(&ctx);
                if h.is_null() || h == INVALID_HANDLE_VALUE {
                    return None;
                }
                if PowerSetRequest(h, PowerRequestSystemRequired) == 0 {
                    CloseHandle(h);
                    return None;
                }
                Some(Hold(h))
            }
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            unsafe {
                PowerClearRequest(self.0, PowerRequestSystemRequired);
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
impl PowerHint for Guard {
    fn hold_active(&self, reason: &str) -> Box<dyn Send> {
        let mut text = reason_text(&self.profile, reason);
        match sys::Hold::acquire(&mut text) {
            Some(h) => Box::new(h),
            None => Box::new(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[u16]) -> String {
        String::from_utf16(&v[..v.len() - 1]).unwrap()
    }

    #[test]
    fn reason_formats_and_terminates() {
        let v = reason_text("", "kontrol aktif");
        assert_eq!(*v.last().unwrap(), 0);
        assert_eq!(s(&v), "tetituts: kontrol aktif");
        assert_eq!(s(&reason_text("kantor", "x")), "tetituts[kantor]: x");
    }

    #[test]
    fn reason_is_truncated_without_splitting_surrogates() {
        let long = "a".repeat(MAX_REASON - 12) + "😀😀😀😀";
        let v = reason_text("", &long);
        assert!(v.len() <= MAX_REASON + 1);
        assert!(String::from_utf16(&v[..v.len() - 1]).is_ok());
    }

    #[test]
    fn guard_new_keeps_profile() {
        assert_eq!(Guard::new(&AdapterOpts::new("p")).unwrap().profile, "p");
    }
}
