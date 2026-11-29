//! Izin macOS (TCC): Post Events, Listen Events, Accessibility. Diimplementasikan WS-01 supaya
//! `tetituts-selftest request` bisa dipakai H-1b sebelum adaptor input ada.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `permissions::Os::new() -> io::Result<Os>` (impl `OsPermissions`).
//! Pengisi: WS-01 (lengkap untuk tiga izin input); `local_network`, `bluetooth`, `pasteboard` diisi
//! WS-21/WS-74. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.
//!
//! `status()`: `post_events` = `CGPreflightPostEventAccess`, `listen_events` = `CGPreflightListenEventAccess`,
//! `accessibility` = `AXIsProcessTrusted` (Granted/Denied; preflight macOS tidak membedakan NotDetermined);
//! `local_network`, `bluetooth`, `pasteboard` = `Unknown`.
//! `request()`: asinkron (U-3(m)); memicu dialog/pengaturan lalu kembali. Tipe lain -> `Unsupported`.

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

fn state(granted: bool) -> PermState {
    if granted {
        PermState::Granted
    } else {
        PermState::Denied
    }
}

/// Memicu dialog Accessibility (`kAXTrustedCheckOptionPrompt = true`).
fn request_accessibility() -> io::Result<()> {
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
        let _ = AXIsProcessTrustedWithOptions(dict);
        CFRelease(dict);
    }
    Ok(())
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
            bluetooth: PermState::Unknown,
            pasteboard: PermState::Unknown,
        }
    }

    fn request(&self, which: PermKind) -> io::Result<()> {
        match which {
            PermKind::PostEvents => {
                // SAFETY: memicu dialog sistem lalu kembali; hasilnya dibaca lewat status().
                let _ = unsafe { CGRequestPostEventAccess() };
                Ok(())
            }
            PermKind::ListenEvents => {
                // SAFETY: sama seperti di atas.
                let _ = unsafe { CGRequestListenEventAccess() };
                Ok(())
            }
            PermKind::Accessibility => request_accessibility(),
            PermKind::LocalNetwork | PermKind::Bluetooth | PermKind::Pasteboard => {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("permissions: {which:?} tidak bisa diminta dari sini"),
                ))
            }
        }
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
        assert_eq!(s.bluetooth, PermState::Unknown);
        assert_eq!(s.pasteboard, PermState::Unknown);
    }

    #[test]
    fn unsupported_kinds_are_rejected_without_prompting() {
        let os = Os::new().unwrap();
        // CATATAN: request() untuk tiga izin input TIDAK dipanggil di tes (memunculkan dialog).
        for k in [
            PermKind::LocalNetwork,
            PermKind::Bluetooth,
            PermKind::Pasteboard,
        ] {
            assert_eq!(
                os.request(k).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        }
    }
}
