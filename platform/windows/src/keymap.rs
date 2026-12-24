//! Peta tuts murni: HID usage (halaman keyboard 0x07, K-1) ke scan code set 1 Windows.
//! Disalin dari `desktop/src/windows_input.rs`; tidak digerbangi `cfg` agar tesnya jalan di host mana pun.

/// Awalan byte tinggi untuk scan code extended (`0xe0xx`).
pub const EXTENDED_PREFIX: u16 = 0xe0;

// Print Screen and Pause both change encoding with modifiers. Pause
// uses an E1 sequence that KEYEVENTF_EXTENDEDKEY cannot represent.
// https://learn.microsoft.com/windows/win32/inputdev/about-keyboard-input
#[cfg(any(windows, test))]
pub(crate) fn virtual_key(usage: u16) -> Option<u16> {
    match usage {
        0x48 => Some(0x13),                // VK_PAUSE
        0x46 => Some(0x2c),                // VK_SNAPSHOT
        0x68..=0x73 => Some(usage + 0x14), // VK_F13..=VK_F24
        _ => None,
    }
}

pub(crate) fn usage_for_virtual_key(vk: u32) -> Option<u16> {
    match vk {
        0x2c => Some(0x46),
        0x13 | 0x03 => Some(0x48), // VK_PAUSE or Ctrl+Pause (VK_CANCEL)
        0x90 => Some(0x53),        // VK_NUMLOCK
        0x7c..=0x87 => Some(vk as u16 - 0x14),
        _ => None,
    }
}

/// HID usage → scan code set 1. Byte tinggi `0xe0` = tuts extended (`KEYEVENTF_EXTENDEDKEY`).
/// `None` = tuts tidak ada di peta (adaptor injeksi mengabaikannya dengan `Ok` + hitung, F-5/D-10).
pub fn scan_code(usage: u16) -> Option<u16> {
    Some(match usage {
        0x04..=0x1d => [
            0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31,
            0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
        ][usize::from(usage - 0x04)],
        0x1e..=0x27 => usage - 0x1c,
        0x28..=0x31 => {
            [0x1c, 0x01, 0x0e, 0x0f, 0x39, 0x0c, 0x0d, 0x1a, 0x1b, 0x2b][usize::from(usage - 0x28)]
        }
        // 0x32 beralias dengan 0x31 di Windows; hanya satu pemilik untuk scan code 0x2b.
        0x33..=0x39 => [0x27, 0x28, 0x29, 0x33, 0x34, 0x35, 0x3a][usize::from(usage - 0x33)],
        0x3a..=0x43 => usage + 1,
        0x44..=0x45 => usage + 0x13,
        0x46 => 0xe037, // Print Screen, injeksi memakai VK_SNAPSHOT.
        0x47 => 0x46,
        // Pause memakai urutan E1 yang tidak bisa dikodekan KEYEVENTF_EXTENDEDKEY.
        0x49..=0x52 => [
            0xe052, 0xe047, 0xe049, 0xe053, 0xe04f, 0xe051, 0xe04d, 0xe04b, 0xe050, 0xe048,
        ][usize::from(usage - 0x49)],
        0x53..=0x65 => [
            0xe045, 0xe035, 0x37, 0x4a, 0x4e, 0xe01c, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47,
            0x48, 0x49, 0x52, 0x53, 0x56, 0xe05d,
        ][usize::from(usage - 0x53)],
        0x67 => 0x59,
        0x68..=0x72 => usage - 4, // F13–F23
        // F24 shares 0x76 with an input-mode key. Only trust VK_F24.
        0x85 => 0x7e, // Keypad comma
        0x87..=0x8c => [0x73, 0x70, 0x7d, 0x79, 0x7b, 0x5c][usize::from(usage - 0x87)],
        0x92 => 0x78, // Katakana
        0x93 => 0x77, // Hiragana
        0xe0..=0xe7 => {
            [0x1d, 0x2a, 0x38, 0xe05b, 0xe01d, 0x36, 0xe038, 0xe05c][usize::from(usage - 0xe0)]
        }
        _ => return None,
    })
}

/// Modifier (halaman keyboard 0xe0..=0xe7) tidak diulang otomatis oleh keyboard.
pub fn is_modifier(usage: u16) -> bool {
    (0xe0..=0xe7).contains(&usage)
}

/// Hold letters and navigation keys for repeat. A toggle, screenshot
/// or input-mode switch must only fire once per physical press.
#[cfg(any(windows, test))]
pub(crate) fn repeats(usage: u16) -> bool {
    !is_modifier(usage) && !matches!(usage,0x39|0x46..=0x48|0x53|0x88|0x8a..=0x8b|0x90..=0x94)
}

/// Pecah scan code menjadi `(byte rendah, extended)`.
pub fn split(scan: u16) -> (u16, bool) {
    (scan & 0xff, scan >> 8 == EXTENDED_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn scan_codes_are_unique() {
        let mut seen = BTreeSet::new();
        assert!((0..=0xff)
            .filter_map(scan_code)
            .all(|scan| seen.insert(scan)));
    }

    #[test]
    fn known_keys() {
        assert_eq!(scan_code(0x04), Some(0x1e)); // A
        assert_eq!(scan_code(0x29), Some(0x01)); // Escape
        assert_eq!(scan_code(0x28), Some(0x1c)); // Enter
        assert_eq!(scan_code(0x3a), Some(0x3b)); // F1
        assert_eq!(scan_code(0x44), Some(0x57)); // F11
        assert_eq!(scan_code(0x46), Some(0xe037)); // Print Screen
        assert_eq!(scan_code(0x52), Some(0xe048)); // panah atas
        assert_eq!(scan_code(0xe0), Some(0x1d)); // Ctrl kiri
        assert_eq!(scan_code(0xe4), Some(0xe01d)); // Ctrl kanan (extended)
        assert_eq!(scan_code(0xe3), Some(0xe05b)); // Win kiri
    }

    #[test]
    fn unmapped_keys_return_none() {
        for usage in [0x00, 0x01, 0x32, 0x48, 0x66, 0x73, 0x74, 0xdf, 0xe8, 0xffff] {
            assert_eq!(scan_code(usage), None, "{usage:#x}");
        }
    }

    #[test]
    fn modifiers_are_detected() {
        assert!((0xe0..=0xe7).all(is_modifier));
        assert!(![0x04, 0xdf, 0xe8].into_iter().any(is_modifier));
    }

    #[test]
    fn virtual_keys_round_trip_for_screenshot_and_extended_function_keys() {
        for usage in [0x46, 0x48].into_iter().chain(0x68..=0x73) {
            assert_eq!(
                usage_for_virtual_key(u32::from(virtual_key(usage).unwrap())),
                Some(usage)
            );
        }
        assert_eq!(usage_for_virtual_key(0x2a), None);
    }

    #[test]
    fn extended_layout_toggle_keys_do_not_repeat() {
        for usage in [
            0x39, 0x46, 0x47, 0x48, 0x53, 0x88, 0x8a, 0x8b, 0x92, 0x93, 0xe1,
        ] {
            assert!(!repeats(usage));
        }
        for usage in [0x4, 0x2a, 0x52, 0x85, 0x87, 0x89] {
            assert!(repeats(usage));
        }
    }

    #[test]
    fn split_marks_extended() {
        assert_eq!(split(0xe01d), (0x1d, true));
        assert_eq!(split(0x1d), (0x1d, false));
        assert_eq!(split(scan_code(0xe0).unwrap()), (0x1d, false));
    }
}
