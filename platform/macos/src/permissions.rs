//! Izin macOS (TCC): Post Events, Listen Events, Accessibility. Diimplementasikan WS-01 supaya
//! `tetituts-selftest request` bisa dipakai H-1b sebelum adaptor input ada.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `permissions::Os::new() -> io::Result<Os>` (impl `OsPermissions`).
//! Pengisi: WS-01 (tiga izin input), WS-21 (`pasteboard`, panel Pengaturan); `bluetooth` milik WS-74.
//! Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! `status()`: `post_events` = `CGPreflightPostEventAccess`, `listen_events` = `CGPreflightListenEventAccess`,
//! `accessibility` = `AXIsProcessTrusted` (Granted/Denied; preflight macOS tidak membedakan NotDetermined);
//! `local_network` = `Unknown`; `bluetooth` = `+[CBManager authorization]` (properti kelas macOS 10.15+,
//! TIDAK memicu dialog): 0 -> `NotDetermined`, 1 (restricted)/2 -> `Denied`, 3 -> `Granted`, lainnya
//! atau kelas tak ada -> `Unknown` (K-31).
//! `pasteboard` = `NSPasteboard.generalPasteboard.accessBehavior` (membacanya TIDAK memicu dialog;
//! rincian/WS-21-A-privasi-pasteboard.md): `Default`/`Ask` -> `NotDetermined` (belum pernah/selalu
//! bertanya; pengguna harus memilih "Izinkan" di Pengaturan), `AlwaysAllow` -> `Granted`,
//! `AlwaysDeny` -> `Denied`, nilai lain -> `Unknown`, OS < 15.4 (tanpa properti) -> `NotApplicable`.
//! `request()`: asinkron (U-3(m)); memicu dialog/pengaturan lalu kembali. Untuk tiga izin input, API
//! request (`CGRequest*EventAccess`, `AXIsProcessTrustedWithOptions` + prompt) SELALU dipanggil; bila
//! nilai baliknya masih "belum diberikan", panel Pengaturan Sistem terkait dibuka juga. Dialog TCC hanya
//! muncul sekali per BUNDEL sepanjang masa (bukan per proses), jadi setelah ditolak atau setelah
//! aplikasi dibuka ulang setiap klik tetap membuka panel. Pada permintaan pertama sepanjang masa dialog
//! dan panel bisa muncul bersamaan (dialog sistem sendiri juga menawarkan "Open System Settings").
//! `Pasteboard` tidak punya API pemicu dialog tanpa membaca isi: langsung membuka panelnya.
//! `LocalNetwork`/`Bluetooth` -> `Unsupported`.

use crate::clipboard::access_behavior;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSPasteboard, NSPasteboardAccessBehavior, NSWorkspace};
use objc2_foundation::{NSString, NSURL};
use std::ffi::c_void;
use std::io;
use tetituts::ports::{OsPermissions, PermKind, PermState, PermStatus};

type CFTypeRef = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
    static kAXTrustedCheckOptionPrompt: CFTypeRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
}

// Hanya menautkan CoreBluetooth agar `CBManager` ada; tak ada simbol C yang dipakai.
#[link(name = "CoreBluetooth", kind = "framework")]
extern "C" {}

/// `CBManagerAuthorization` -> `PermState` (murni).
fn bluetooth_state(raw: isize) -> PermState {
    match raw {
        0 => PermState::NotDetermined,
        1 | 2 => PermState::Denied,
        3 => PermState::Granted,
        _ => PermState::Unknown,
    }
}

/// Membaca `+[CBManager authorization]` tanpa membuat manajer (tanpa dialog).
fn bluetooth_authorization() -> PermState {
    use objc2::runtime::AnyClass;
    let Some(cls) = AnyClass::get(c"CBManager") else {
        return PermState::Unknown;
    };
    // SAFETY: properti kelas tanpa argumen yang mengembalikan NSInteger (`CBManagerAuthorization`).
    let raw: isize = unsafe { objc2::msg_send![cls, authorization] };
    bluetooth_state(raw)
}

#[repr(C)]
struct CFDictionaryKeyCallBacks {
    _opaque: [u8; 0],
}
#[repr(C)]
struct CFDictionaryValueCallBacks {
    _opaque: [u8; 0],
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
    static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const CFDictionaryKeyCallBacks,
        value_callbacks: *const CFDictionaryValueCallBacks,
    ) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
}

/// Anchor panel Pengaturan Sistem untuk izin ini; murni. Nama anchor diverifikasi terhadap
/// `SecurityPrivacyExtension.appex` di macOS 27 (Privacy_Accessibility, Privacy_ListenEvent,
/// Privacy_Pasteboard ada). Posting event ditampilkan di panel Accessibility. `LocalNetwork` tidak
/// punya anchor yang ditemukan; `Bluetooth` milik WS-74.
pub fn settings_url(kind: PermKind) -> Option<&'static str> {
    match kind {
        PermKind::PostEvents | PermKind::Accessibility => {
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        }
        PermKind::ListenEvents => {
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
        }
        PermKind::Pasteboard => {
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Pasteboard")
        }
        PermKind::LocalNetwork | PermKind::Bluetooth => None,
    }
}

/// `NSPasteboardAccessBehavior` (umum) -> `PermState`; murni. `None` = OS tanpa properti.
fn pasteboard_state(b: Option<NSPasteboardAccessBehavior>) -> PermState {
    match b {
        None => PermState::NotApplicable,
        Some(NSPasteboardAccessBehavior::AlwaysAllow) => PermState::Granted,
        Some(NSPasteboardAccessBehavior::AlwaysDeny) => PermState::Denied,
        Some(NSPasteboardAccessBehavior::Default) | Some(NSPasteboardAccessBehavior::Ask) => {
            PermState::NotDetermined
        }
        Some(_) => PermState::Unknown,
    }
}

fn open_settings(kind: PermKind) -> io::Result<()> {
    let unsupported = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("permissions: {kind:?} tidak bisa diminta dari sini"),
        )
    };
    let url = settings_url(kind).ok_or_else(unsupported)?;
    let nsurl = NSURL::URLWithString(&NSString::from_str(url)).ok_or_else(unsupported)?;
    if NSWorkspace::sharedWorkspace().openURL(&nsurl) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "permissions: gagal membuka panel Pengaturan untuk {kind:?}"
        )))
    }
}

/// Logika keputusan `request()`; murni kecuali lewat `prompt`/`open`. `prompt(kind)` memanggil API
/// request sistem dan mengembalikan apakah izin sudah diberikan; `open(kind)` membuka panel Pengaturan.
fn request_with(
    which: PermKind,
    prompt: impl FnOnce(PermKind) -> io::Result<bool>,
    open: impl FnOnce(PermKind) -> io::Result<()>,
) -> io::Result<()> {
    match which {
        PermKind::PostEvents | PermKind::ListenEvents | PermKind::Accessibility => {
            if prompt(which)? {
                Ok(())
            } else {
                open(which)
            }
        }
        PermKind::Pasteboard => open(which),
        PermKind::LocalNetwork | PermKind::Bluetooth => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("permissions: {which:?} tidak bisa diminta dari sini"),
        )),
    }
}

/// API request sistem untuk tiga izin input; `true` = sudah diberikan.
fn prompt_system(which: PermKind) -> io::Result<bool> {
    match which {
        // SAFETY: memicu dialog sistem (bila masih mungkin) lalu kembali dengan status saat ini.
        PermKind::PostEvents => Ok(unsafe { CGRequestPostEventAccess() }),
        // SAFETY: sama seperti di atas.
        PermKind::ListenEvents => Ok(unsafe { CGRequestListenEventAccess() }),
        PermKind::Accessibility => request_accessibility(),
        _ => Ok(false),
    }
}

fn state(granted: bool) -> PermState {
    if granted {
        PermState::Granted
    } else {
        PermState::Denied
    }
}

/// Memicu dialog Accessibility (`kAXTrustedCheckOptionPrompt = true`); `true` = sudah dipercaya.
fn request_accessibility() -> io::Result<bool> {
    // SAFETY: kunci/nilai adalah konstanta global CoreFoundation; kamus dilepas setelah dipakai.
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let dict = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return Err(io::Error::other(
                "permissions: gagal membuat opsi Accessibility",
            ));
        }
        let trusted = AXIsProcessTrustedWithOptions(dict);
        CFRelease(dict);
        Ok(trusted)
    }
}

/// Penanya izin macOS.
#[derive(Debug)]
pub struct Os {
    _private: (),
}

impl Os {
    pub fn new() -> io::Result<Os> {
        Ok(Os { _private: () })
    }
}

impl OsPermissions for Os {
    fn status(&self) -> PermStatus {
        // SAFETY: fungsi preflight tanpa efek samping (tidak memunculkan dialog).
        let (post, listen, ax) = unsafe {
            (
                CGPreflightPostEventAccess(),
                CGPreflightListenEventAccess(),
                AXIsProcessTrusted(),
            )
        };
        PermStatus {
            post_events: state(post),
            listen_events: state(listen),
            accessibility: state(ax),
            local_network: PermState::Unknown,
            bluetooth: bluetooth_authorization(),
            // Thread engine tak punya autorelease pool (lihat clipboard.rs).
            pasteboard: autoreleasepool(|_| {
                pasteboard_state(access_behavior(&NSPasteboard::generalPasteboard()))
            }),
        }
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        request_with(which, prompt_system, |k| {
            autoreleasepool(|_| open_settings(k))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_does_not_panic_and_marks_unknowns() {
        let s = Os::new().unwrap().status();
        for st in [s.post_events, s.listen_events, s.accessibility] {
            assert!(matches!(st, PermState::Granted | PermState::Denied));
        }
        assert_eq!(s.local_network, PermState::Unknown);
        // Nilai bergantung pada TCC mesin; yang dijamin: CBManager ada (macOS ≥ 10.15, minimum
        // bundel 11.0) sehingga nilainya terbaca, bukan Unknown/NotApplicable, tanpa dialog (C-3).
        assert!(
            !matches!(s.bluetooth, PermState::Unknown | PermState::NotApplicable),
            "{:?}",
            s.bluetooth
        );
        assert_eq!(s.bluetooth, bluetooth_authorization());
    }

    #[test]
    fn bluetooth_state_mapping() {
        assert_eq!(bluetooth_state(0), PermState::NotDetermined);
        assert_eq!(bluetooth_state(1), PermState::Denied);
        assert_eq!(bluetooth_state(2), PermState::Denied);
        assert_eq!(bluetooth_state(3), PermState::Granted);
        assert_eq!(bluetooth_state(4), PermState::Unknown);
        assert_eq!(bluetooth_state(-1), PermState::Unknown);
    }

    #[test]
    fn pasteboard_state_mapping() {
        use NSPasteboardAccessBehavior as B;
        assert_eq!(pasteboard_state(None), PermState::NotApplicable);
        assert_eq!(pasteboard_state(Some(B::Default)), PermState::NotDetermined);
        assert_eq!(pasteboard_state(Some(B::Ask)), PermState::NotDetermined);
        assert_eq!(pasteboard_state(Some(B::AlwaysAllow)), PermState::Granted);
        assert_eq!(pasteboard_state(Some(B::AlwaysDeny)), PermState::Denied);
        assert_eq!(pasteboard_state(Some(B(99))), PermState::Unknown);
    }

    #[test]
    fn settings_urls() {
        let p = "x-apple.systempreferences:com.apple.preference.security?";
        for (k, a) in [
            (PermKind::Accessibility, "Privacy_Accessibility"),
            (PermKind::PostEvents, "Privacy_Accessibility"),
            (PermKind::ListenEvents, "Privacy_ListenEvent"),
            (PermKind::Pasteboard, "Privacy_Pasteboard"),
        ] {
            assert_eq!(settings_url(k), Some(format!("{p}{a}").as_str()));
        }
        assert_eq!(settings_url(PermKind::LocalNetwork), None);
        assert_eq!(settings_url(PermKind::Bluetooth), None);
    }

    /// Jalankan `request_with` dengan prompt palsu; kembalikan (jumlah prompt, jumlah panel dibuka).
    fn run_request(which: PermKind, granted: bool) -> (io::Result<()>, u32, u32) {
        let (mut p, mut o) = (0, 0);
        let r = request_with(
            which,
            |_| {
                p += 1;
                Ok(granted)
            },
            |_| {
                o += 1;
                Ok(())
            },
        );
        (r, p, o)
    }

    #[test]
    fn request_opens_settings_whenever_still_not_granted() {
        for k in [
            PermKind::PostEvents,
            PermKind::ListenEvents,
            PermKind::Accessibility,
        ] {
            // Ditolak/belum diberikan: SETIAP panggilan (juga yang pertama di proses baru) memanggil
            // API request lalu membuka panel.
            for _ in 0..2 {
                let (r, p, o) = run_request(k, false);
                assert!(r.is_ok());
                assert_eq!((p, o), (1, 1), "{k:?}");
            }
            // Sudah diberikan: panel tidak dibuka.
            let (r, p, o) = run_request(k, true);
            assert!(r.is_ok());
            assert_eq!((p, o), (1, 0), "{k:?}");
        }
        // Pasteboard: tak ada API dialog, langsung panel.
        let (r, p, o) = run_request(PermKind::Pasteboard, false);
        assert!(r.is_ok());
        assert_eq!((p, o), (0, 1));
        for k in [PermKind::LocalNetwork, PermKind::Bluetooth] {
            let (r, p, o) = run_request(k, false);
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Unsupported);
            assert_eq!((p, o), (0, 0));
        }
    }

    #[test]
    fn request_propagates_prompt_error_without_opening() {
        let mut opened = false;
        let r = request_with(
            PermKind::Accessibility,
            |_| Err(io::Error::other("x")),
            |_| {
                opened = true;
                Ok(())
            },
        );
        assert!(r.is_err() && !opened);
    }

    #[test]
    fn unsupported_kinds_are_rejected_without_prompting() {
        // CATATAN: request() untuk izin lain TIDAK dipanggil di tes (dialog atau membuka Pengaturan).
        let os = Os::new().unwrap();
        for k in [PermKind::LocalNetwork, PermKind::Bluetooth] {
            assert_eq!(
                os.request(k).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        }
    }
}
