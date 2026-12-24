//! Open the official release page only after a manual request in Settings.

const RELEASES: &str = "https://github.com/rutofui/Tetituts/releases/latest";

pub(super) fn page(identifier: &str, manual: bool) -> Option<&'static str> {
    (manual && identifier == crate::APP_ID).then_some(RELEASES)
}

#[cfg(target_os = "linux")]
pub(super) fn open() -> bool {
    gtk::gio::AppInfo::launch_default_for_uri(RELEASES, None::<&gtk::gio::AppLaunchContext>).is_ok()
}

#[cfg(target_os = "macos")]
pub(super) fn open() -> bool {
    std::process::Command::new("/usr/bin/open")
        .arg(RELEASES)
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "windows")]
pub(super) fn open() -> bool {
    use std::ptr::null;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let page: Vec<u16> = RELEASES.encode_utf16().chain([0]).collect();
    // SAFETY: this worker initializes COM and balances every successful
    // initialization on the same thread. Both strings are NUL-terminated and
    // live through the call. No window, parameters or directory are passed.
    unsafe {
        let flags = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        if CoInitializeEx(null(), flags as u32) < 0 {
            return false;
        }
        let result = ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::core::w!("open"),
            page.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        CoUninitialize();
        result as isize > 32
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(super) fn open() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_regular_manual_builds_offer_the_public_release_page() {
        assert_eq!(page(crate::APP_ID, true), Some(RELEASES));
        assert_eq!(page(crate::APP_ID, false), None);
        assert_eq!(page(crate::QA_ID, true), None);
        assert_eq!(page("", true), None);
    }
}
