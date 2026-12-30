//! Penjaga aktivitas macOS (`PowerHint`) lewat `NSProcessInfo.beginActivity`.
//!
//! KONSTRUKTOR BEKU: `power::Guard::new(opts: &AdapterOpts) -> io::Result<Guard>` (impl `PowerHint`).
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! KEPUTUSAN (kecocokan-port "keputusan WS-21"): opsi aktivitas =
//! `NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical`.
//! - Mencegah App Nap dan penundaan/penggabungan timer (aplikasi latar yang sedang dikendalikan
//!   tetap responsif).
//! - Does not block system sleep. A connection can stay open for a long time and sleep ends the
//!   lease anyway, so `NSActivityIdleSystemSleepDisabled` and `IOPMAssertion` are not used and
//!   `hold_awake` keeps its default, which holds nothing.
//!
//! `hold_active` mengembalikan token yang saat di-drop memanggil `endActivity` (boleh dari thread
//! mana pun; `NSProcessInfo` aman-utas). Alasan aktivitas: `"tetituts:<profil>: <alasan>"`
//! (profil kosong -> `default`).

use crate::AdapterOpts;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};
use std::io;
use tetituts::ports::PowerHint;

#[derive(Debug)]
pub struct Guard {
    profile: String,
}

impl Guard {
    pub fn new(opts: &AdapterOpts) -> io::Result<Guard> {
        Ok(Guard {
            profile: opts.profile.clone(),
        })
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }
}

/// Alasan aktivitas yang terlihat di `Activity Monitor`/`pmset -g assertions`.
fn activity_reason(profile: &str, reason: &str) -> String {
    let profile = if profile.is_empty() {
        "default"
    } else {
        profile
    };
    format!("tetituts:{profile}: {reason}")
}

fn options() -> NSActivityOptions {
    NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical
}

/// Token aktivitas; `Drop` mengakhirinya.
struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: NSProcessInfo aman-utas (header: "ProcessInfo is thread-safe in macOS 10.7 and later");
// token adalah objek buram yang hanya diteruskan ke `endActivity:` dan di-release, keduanya boleh
// dari thread mana pun.
unsafe impl Send for Activity {}

impl Drop for Activity {
    fn drop(&mut self) {
        // SAFETY: token berasal dari `beginActivityWithOptions:reason:` pada proses yang sama
        // dan belum diakhiri (hanya Drop yang mengakhirinya).
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

impl PowerHint for Guard {
    fn hold_active(&self, reason: &str) -> Box<dyn Send> {
        let text = NSString::from_str(&activity_reason(&self.profile, reason));
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options(), &text);
        Box::new(Activity(token))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_includes_profile_and_defaults_when_empty() {
        assert_eq!(activity_reason("uji", "kontrol"), "tetituts:uji: kontrol");
        assert_eq!(activity_reason("", "x"), "tetituts:default: x");
        assert_eq!(activity_reason("p", ""), "tetituts:p: ");
    }

    #[test]
    fn options_allow_idle_sleep_and_are_latency_critical() {
        let o = options();
        assert!(o.contains(NSActivityOptions::LatencyCritical));
        assert!(!o.contains(NSActivityOptions::IdleSystemSleepDisabled));
        assert!(!o.contains(NSActivityOptions::IdleDisplaySleepDisabled));
    }

    #[test]
    fn profile_is_kept() {
        let g = Guard::new(&AdapterOpts::new("p")).unwrap();
        assert_eq!(g.profile(), "p");
    }

    #[test]
    fn nested_guards_and_drop_in_any_order() {
        let g = Guard::new(&AdapterOpts::new("")).unwrap();
        let a = g.hold_active("a");
        let b = g.hold_active("");
        let c = g.hold_active("c");
        drop(b);
        drop(a);
        drop(c);
    }

    #[test]
    fn guard_can_be_dropped_on_another_thread() {
        let g = Guard::new(&AdapterOpts::new("t")).unwrap();
        let held = g.hold_active("lintas thread");
        std::thread::spawn(move || drop(held)).join().unwrap();
    }
}
