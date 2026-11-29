//! Peta tuts macOS (murni, tanpa FFI): HID usage (K-1, halaman keyboard 0x07) <->
//! kode tuts virtual macOS (`kVK_*`), tidak bergantung tata letak. Dipakai `inject`
//! (HID -> kode) dan `capture` (kode -> HID). Disalin dari `desktop/src/macos_input.rs`.

use std::collections::BTreeSet;

/// Penanda event buatan Tetituts (`kCGEventSourceUserData`, field 42) agar capture
/// mengabaikan event miliknya sendiri. Nilai tetap: ASCII "Tetituts".
pub const TAG: i64 = 0x5465_7469_7475_7473;

/// Bit modifier umum `CGEventFlags` (tanpa sisi) dan HID modifier kiri/kanan.
pub const FLAG_SHIFT: u64 = 1 << 17;
pub const FLAG_CTRL: u64 = 1 << 18;
pub const FLAG_ALT: u64 = 1 << 19;
pub const FLAG_META: u64 = 1 << 20;

/// HID usage -> kode tuts virtual macOS; `None` bila tidak dipetakan.
pub fn keycode(key: u16) -> Option<u16> {
    Some(match key {
        0x04..=0x1d => [
            0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7,
            16, 6,
        ][(key - 4) as usize],
        0x1e..=0x27 => [18, 19, 20, 21, 23, 22, 26, 28, 25, 29][(key - 0x1e) as usize],
        0x28 => 36,
        0x29 => 53,
        0x2a => 51,
        0x2b => 48,
        0x2c => 49,
        0x2d => 27,
        0x2e => 24,
        0x2f => 33,
        0x30 => 30,
        0x31 => 42,
        0x33 => 41,
        0x34 => 39,
        0x35 => 50,
        0x36 => 43,
        0x37 => 47,
        0x38 => 44,
        0x39 => 57,
        0x3a..=0x45 => {
            [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111][(key - 0x3a) as usize]
        }
        0x49 => 114,
        0x4a => 115,
        0x4b => 116,
        0x4c => 117,
        0x4d => 119,
        0x4e => 121,
        0x4f => 124,
        0x50 => 123,
        0x51 => 125,
        0x52 => 126,
        0x54 => 75,
        0x55 => 67,
        0x56 => 78,
        0x57 => 69,
        0x58 => 76,
        0x59..=0x61 => [83, 84, 85, 86, 87, 88, 89, 91, 92][(key - 0x59) as usize],
        0x62 => 82,
        0x63 => 65,
        0x67 => 81,
        0xe0..=0xe7 => [59, 56, 58, 55, 62, 60, 61, 54][(key - 0xe0) as usize],
        _ => return None,
    })
}

/// Kebalikan [`keycode`]: kode tuts virtual macOS -> HID usage; `None` bila tidak dikenal
/// (juga untuk nilai di luar `u16`).
pub fn usage_for(code: i64) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    (0..=0xff).find(|&key| keycode(key) == Some(code))
}

/// `true` untuk HID usage modifier (0xe0..=0xe7).
pub fn is_modifier(usage: u16) -> bool {
    (0xe0..=0xe7).contains(&usage)
}

/// Bit modifier `CGEventFlags` untuk himpunan tuts modifier yang tertahan.
pub fn modifier_flags(held: &BTreeSet<u16>) -> u64 {
    [
        (0xe0, FLAG_CTRL),
        (0xe1, FLAG_SHIFT),
        (0xe2, FLAG_ALT),
        (0xe3, FLAG_META),
        (0xe4, FLAG_CTRL),
        (0xe5, FLAG_SHIFT),
        (0xe6, FLAG_ALT),
        (0xe7, FLAG_META),
    ]
    .into_iter()
    .filter(|(key, _)| held.contains(key))
    .fold(0, |flags, (_, flag)| flags | flag)
}

/// Tombol mouse K-1 (1 kiri, 2 kanan, 3 tengah) -> `(tombol CG, jenis down, jenis up)`.
pub fn mouse_button(button: u16) -> Option<(u32, u32, u32)> {
    match button {
        1 => Some((0, 1, 2)),
        2 => Some((1, 3, 4)),
        3 => Some((2, 25, 26)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_is_fail_closed() {
        assert_eq!(keycode(0x04), Some(0));
        assert_eq!(keycode(0xe7), Some(54));
        assert_eq!(keycode(0xffff), None);
        assert_eq!(keycode(0x32), None);
        assert_eq!(mouse_button(4), None);
        assert_eq!(mouse_button(0), None);
        assert_eq!(mouse_button(3), Some((2, 25, 26)));
        assert_eq!(modifier_flags(&BTreeSet::from([0xe1])), 1 << 17);
        assert_eq!(
            modifier_flags(&BTreeSet::from([0xe0, 0xe5])),
            FLAG_CTRL | FLAG_SHIFT
        );
    }

    #[test]
    fn inverse_map_is_consistent_for_all_entries() {
        let mut seen = BTreeSet::new();
        let mut n = 0;
        for usage in 0..=0xffffu16 {
            if let Some(code) = keycode(usage) {
                n += 1;
                assert!(seen.insert(code), "kode {code} dipetakan dua kali");
                assert_eq!(usage_for(i64::from(code)), Some(usage), "usage {usage:#x}");
            }
        }
        assert_eq!(n, 100);
    }

    #[test]
    fn decode_rejects_invalid_native_codes() {
        assert_eq!(usage_for(0), Some(0x04));
        assert_eq!(usage_for(-1), None);
        assert_eq!(usage_for(65536), None);
        assert_eq!(usage_for(65535), None);
        assert_eq!(usage_for(10), None); // kVK_ISO_Section tidak dipetakan
    }

    #[test]
    fn chord_vocabulary_resolves_to_mapped_keys() {
        use tetituts::ports::{Chord, ChordMods};
        let chord = Chord::default();
        let usage = chord.key_usage().expect("Escape dikenal");
        assert_eq!(keycode(usage), Some(53));
        let held = ChordMods {
            ctrl: true,
            alt: true,
            shift: true,
            meta: false,
        };
        assert!(chord.matches(held, usage));
        assert!(!chord.matches(ChordMods { meta: true, ..held }, usage));
        assert!(is_modifier(0xe3) && !is_modifier(0x04));
    }
}
