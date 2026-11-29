//! Pemetaan tampilan (display) macOS: `CGDirectDisplayID` <-> UUID. LENGKAP dan BEKU (K-8, WS-01).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `pub type DisplayId = u32;` `uuid_for(id: DisplayId) -> Option<String>`;
//! `display_for(uuid: &str) -> Option<DisplayId>`; `online_displays() -> io::Result<Vec<DisplayId>>`;
//! `main_display() -> DisplayId`.
//! Pengisi: WS-20 memakainya (modul ini tidak diubah). Mengubah tanda tangan ini butuh tiket/prosedur
//! perubahan kontrak.
//!
//! UUID = `CGDisplayCreateUUIDFromDisplayID` lewat `CFUUIDCreateString`: 36 karakter HURUF BESAR
//! berbentuk 8-4-4-4-12. UUID stabil antar-boot/koneksi ulang, berbeda dengan `CGDirectDisplayID`.

use std::ffi::{c_char, c_void};
use std::io;

/// `CGDirectDisplayID`.
pub type DisplayId = u32;

type CFTypeRef = *const c_void;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFUUIDCreateString(alloc: CFTypeRef, uuid: CFTypeRef) -> CFTypeRef;
    fn CFStringGetCString(
        s: CFTypeRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> CFTypeRef;
    fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGMainDisplayID() -> u32;
}

/// Tampilan utama (yang memuat menu bar).
pub fn main_display() -> DisplayId {
    // SAFETY: fungsi tanpa argumen/efek samping.
    unsafe { CGMainDisplayID() }
}

/// Semua tampilan online (termasuk cermin).
pub fn online_displays() -> io::Result<Vec<DisplayId>> {
    let mut count: u32 = 0;
    // SAFETY: `max` = 0 dan penampung null diizinkan; hanya mengisi `count`.
    let err = unsafe { CGGetOnlineDisplayList(0, std::ptr::null_mut(), &mut count) };
    if err != 0 {
        return Err(io::Error::other(format!(
            "CGGetOnlineDisplayList gagal (kode {err})"
        )));
    }
    // Beri ruang lebih bila daftar bertambah di antara dua panggilan.
    let cap = count as usize + 8;
    let mut ids = vec![0u32; cap];
    let mut got: u32 = 0;
    // SAFETY: `ids` punya `cap` elemen; `got` diisi sistem.
    let err = unsafe { CGGetOnlineDisplayList(cap as u32, ids.as_mut_ptr(), &mut got) };
    if err != 0 {
        return Err(io::Error::other(format!(
            "CGGetOnlineDisplayList gagal (kode {err})"
        )));
    }
    ids.truncate(got as usize);
    Ok(ids)
}

/// UUID tampilan (huruf besar, 36 karakter), atau `None` bila `id` tidak dikenal.
pub fn uuid_for(id: DisplayId) -> Option<String> {
    // SAFETY: mengembalikan objek dengan +1 retain (aturan Create) atau null.
    let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(id) };
    if uuid.is_null() {
        return None;
    }
    // SAFETY: `uuid` sah; hasil +1 retain atau null.
    let s = unsafe { CFUUIDCreateString(std::ptr::null(), uuid) };
    // SAFETY: `uuid` milik kita (aturan Create).
    unsafe { CFRelease(uuid) };
    if s.is_null() {
        return None;
    }
    let mut buf = [0 as c_char; 64];
    // SAFETY: `s` sah, `buf` cukup untuk 36 karakter + NUL.
    let ok = unsafe {
        CFStringGetCString(
            s,
            buf.as_mut_ptr(),
            buf.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    // SAFETY: `s` milik kita (aturan Create).
    unsafe { CFRelease(s) };
    if ok == 0 {
        return None;
    }
    // SAFETY: CFStringGetCString menulis string C ber-NUL ke `buf`.
    let text = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
    Some(text.to_string_lossy().to_uppercase())
}

/// Tampilan online dengan UUID itu (tanpa memandang huruf), atau `None`.
pub fn display_for(uuid: &str) -> Option<DisplayId> {
    let want = uuid.trim();
    if want.is_empty() {
        return None;
    }
    online_displays()
        .ok()?
        .into_iter()
        .find(|&id| uuid_for(id).is_some_and(|u| u.eq_ignore_ascii_case(want)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_upper_uuid(s: &str) -> bool {
        let parts: Vec<&str> = s.split('-').collect();
        s.len() == 36
            && parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
            && s.chars()
                .all(|c| c == '-' || c.is_ascii_digit() || ('A'..='F').contains(&c))
    }

    #[test]
    fn online_displays_lists_main_display() {
        let list = online_displays().expect("daftar tampilan");
        // Mac tanpa kepala (CI) bisa kosong; bila ada layar, tampilan utama termasuk.
        if !list.is_empty() {
            assert!(list.contains(&main_display()), "{list:?}");
        }
    }

    #[test]
    fn uuid_roundtrip_for_every_online_display() {
        for id in online_displays().unwrap() {
            let uuid = uuid_for(id).unwrap_or_else(|| panic!("uuid untuk {id}"));
            assert!(is_upper_uuid(&uuid), "{uuid}");
            assert_eq!(display_for(&uuid), Some(id));
            assert_eq!(display_for(&uuid.to_lowercase()), Some(id));
        }
    }

    #[test]
    fn unknown_inputs_give_none() {
        assert_eq!(display_for("bukan-uuid"), None);
        assert_eq!(display_for(""), None);
        assert_eq!(display_for("00000000-0000-0000-0000-000000000000"), None);
        // ID yang tidak ada tidak panik dan tidak menghasilkan UUID.
        assert_eq!(uuid_for(0xFFFF_FFF0), None);
    }
}
