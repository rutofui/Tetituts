//! Peta tuts macOS (murni, tanpa FFI): HID usage (halaman keyboard 0x07) <->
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

/// `CGEventFlags` umum dan bit `NX_DEVICE*KEYMASK` menurut urutan HID 0xe0..=0xe7.
pub(crate) const MODIFIERS: [(u64, u64); 8] = [
    (FLAG_CTRL, 0x1),
    (FLAG_SHIFT, 0x2),
    (FLAG_ALT, 0x20),
    (FLAG_META, 0x8),
    (FLAG_CTRL, 0x2000),
    (FLAG_SHIFT, 0x4),
    (FLAG_ALT, 0x40),
    (FLAG_META, 0x10),
];

/// Flag `CGEventFlags` bawaan tuts (bukan modifier yang ditahan): Fn/Globe
/// (`SecondaryFn`), keypad (`NumericPad`) dan `Help`.
pub(crate) const FLAG_FN: u64 = 1 << 23;
pub(crate) const FLAG_KEYPAD: u64 = 1 << 21;
pub(crate) const FLAG_HELP: u64 = 1 << 22;

/// Flag bawaan yang dibawa keyboard fisik Mac untuk kode tuts `code`: Fn pada F1..F20,
/// panah dan klaster navigasi; keypad pada panah dan tuts keypad. Flag ini dihitung ulang,
/// (sama dengan nilai bawaan `CGEventCreateKeyboardEvent`, termasuk Help dan Keypad Clear),
/// tidak diwarisi dari keadaan sumber event: Fn yang terwarisi membuat `E` menjadi Globe+E
/// (pemilih emoji), `F` layar penuh, `A` Dock, dst.
pub(crate) fn intrinsic_flags(code: u16) -> u64 {
    match code {
        123..=126 => FLAG_FN | FLAG_KEYPAD,
        114 => FLAG_FN | FLAG_HELP,
        65 | 67 | 69 | 75 | 76 | 78 | 81..=89 | 91 | 92 => FLAG_KEYPAD,
        64 | 71 | 79 | 80 | 90 | 96..=101 | 103 | 105..=107 | 109 | 111 | 113..=122 => FLAG_FN,
        _ => 0,
    }
}

/// HID usage -> kode tuts virtual macOS; `None` bila tidak dipetakan.
///
/// Batasan injeksi: Mute/Volume (0x7f..=0x81) dan tuts media lain pada sebagian sistem
/// diproses lewat event `NX_SYSDEFINED`, bukan `CGEventCreateKeyboardEvent`; kVK-nya tetap
/// dipetakan (agar capture dua arah konsisten), tetapi injeksi keyboard biasa mungkin
/// tidak mengubah volume. Tuts lain di sini diinjeksi sebagai event keyboard biasa.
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
        0x53 => 71,
        0x54 => 75,
        0x55 => 67,
        0x56 => 78,
        0x57 => 69,
        0x58 => 76,
        0x59..=0x61 => [83, 84, 85, 86, 87, 88, 89, 91, 92][(key - 0x59) as usize],
        0x62 => 82,
        0x63 => 65,
        0x64 => 10,
        0x67 => 81,
        0x68..=0x6f => [105, 107, 113, 106, 64, 79, 80, 90][(key - 0x68) as usize],
        0x7f => 74,
        0x80 => 72,
        0x81 => 73,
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
    modifier_flags_for(|usage| held.contains(&usage))
}

pub(crate) fn modifier_flags_for(is_held: impl Fn(u16) -> bool) -> u64 {
    MODIFIERS
        .into_iter()
        .enumerate()
        .filter(|(i, _)| is_held(0xe0 + *i as u16))
        .fold(0, |flags, (_, (group, bit))| flags | group | bit)
}

/// Tombol mouse K-1 -> `(tombol CG, jenis down, jenis up)`.
pub fn mouse_button(button: u16) -> Option<(u32, u32, u32)> {
    match button {
        1 => Some((0, 1, 2)),
        2 => Some((1, 3, 4)),
        3..=5 => Some((u32::from(button - 1), 25, 26)),
        _ => None,
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn translation_is_fail_closed() {
        assert_eq!(keycode(0x04), Some(0));
        assert_eq!(keycode(0xe7), Some(54));
        assert_eq!(keycode(0xffff), None);
        assert_eq!(keycode(0x32), None);
        assert_eq!(mouse_button(6), None);
        assert_eq!(mouse_button(0), None);
        assert_eq!(mouse_button(3), Some((2, 25, 26)));
        assert_eq!(mouse_button(5), Some((4, 25, 26)));
        assert_eq!(modifier_flags(&BTreeSet::from([0xe1])), FLAG_SHIFT | 0x2);
        assert_eq!(
            modifier_flags(&BTreeSet::from([0xe0, 0xe5])),
            FLAG_CTRL | FLAG_SHIFT | 0x1 | 0x4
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
        assert_eq!(n, 113);
    }

    /// Tabel independen: pasangan (usage HID halaman 0x07, kVK) ditulis tangan dari Events.h
    /// dan HID Usage Tables; sengaja TIDAK dihasilkan dari `keycode`.
    const EXPECTED: [(u16, u16); 113] = [
        (0x04, 0),   // A kVK_ANSI_A
        (0x05, 11),  // B kVK_ANSI_B
        (0x06, 8),   // C kVK_ANSI_C
        (0x07, 2),   // D kVK_ANSI_D
        (0x08, 14),  // E kVK_ANSI_E
        (0x09, 3),   // F kVK_ANSI_F
        (0x0a, 5),   // G kVK_ANSI_G
        (0x0b, 4),   // H kVK_ANSI_H
        (0x0c, 34),  // I kVK_ANSI_I
        (0x0d, 38),  // J kVK_ANSI_J
        (0x0e, 40),  // K kVK_ANSI_K
        (0x0f, 37),  // L kVK_ANSI_L
        (0x10, 46),  // M kVK_ANSI_M
        (0x11, 45),  // N kVK_ANSI_N
        (0x12, 31),  // O kVK_ANSI_O
        (0x13, 35),  // P kVK_ANSI_P
        (0x14, 12),  // Q kVK_ANSI_Q
        (0x15, 15),  // R kVK_ANSI_R
        (0x16, 1),   // S kVK_ANSI_S
        (0x17, 17),  // T kVK_ANSI_T
        (0x18, 32),  // U kVK_ANSI_U
        (0x19, 9),   // V kVK_ANSI_V
        (0x1a, 13),  // W kVK_ANSI_W
        (0x1b, 7),   // X kVK_ANSI_X
        (0x1c, 16),  // Y kVK_ANSI_Y
        (0x1d, 6),   // Z kVK_ANSI_Z
        (0x1e, 18),  // 1 kVK_ANSI_1
        (0x1f, 19),  // 2 kVK_ANSI_2
        (0x20, 20),  // 3 kVK_ANSI_3
        (0x21, 21),  // 4 kVK_ANSI_4
        (0x22, 23),  // 5 kVK_ANSI_5
        (0x23, 22),  // 6 kVK_ANSI_6
        (0x24, 26),  // 7 kVK_ANSI_7
        (0x25, 28),  // 8 kVK_ANSI_8
        (0x26, 25),  // 9 kVK_ANSI_9
        (0x27, 29),  // 0 kVK_ANSI_0
        (0x28, 36),  // Enter kVK_Return
        (0x29, 53),  // Escape kVK_Escape
        (0x2a, 51),  // Backspace kVK_Delete
        (0x2b, 48),  // Tab kVK_Tab
        (0x2c, 49),  // Space kVK_Space
        (0x2d, 27),  // Minus kVK_ANSI_Minus
        (0x2e, 24),  // Equal kVK_ANSI_Equal
        (0x2f, 33),  // [ kVK_ANSI_LeftBracket
        (0x30, 30),  // ] kVK_ANSI_RightBracket
        (0x31, 42),  // \ kVK_ANSI_Backslash
        (0x33, 41),  // ; kVK_ANSI_Semicolon
        (0x34, 39),  // ' kVK_ANSI_Quote
        (0x35, 50),  // ` kVK_ANSI_Grave
        (0x36, 43),  // , kVK_ANSI_Comma
        (0x37, 47),  // . kVK_ANSI_Period
        (0x38, 44),  // / kVK_ANSI_Slash
        (0x39, 57),  // CapsLock kVK_CapsLock
        (0x3a, 122), // F1 kVK_F1
        (0x3b, 120), // F2 kVK_F2
        (0x3c, 99),  // F3 kVK_F3
        (0x3d, 118), // F4 kVK_F4
        (0x3e, 96),  // F5 kVK_F5
        (0x3f, 97),  // F6 kVK_F6
        (0x40, 98),  // F7 kVK_F7
        (0x41, 100), // F8 kVK_F8
        (0x42, 101), // F9 kVK_F9
        (0x43, 109), // F10 kVK_F10
        (0x44, 103), // F11 kVK_F11
        (0x45, 111), // F12 kVK_F12
        (0x49, 114), // Insert kVK_Help
        (0x4a, 115), // Home kVK_Home
        (0x4b, 116), // PageUp kVK_PageUp
        (0x4c, 117), // Delete kVK_ForwardDelete
        (0x4d, 119), // End kVK_End
        (0x4e, 121), // PageDown kVK_PageDown
        (0x4f, 124), // Right kVK_RightArrow
        (0x50, 123), // Left kVK_LeftArrow
        (0x51, 125), // Down kVK_DownArrow
        (0x52, 126), // Up kVK_UpArrow
        (0x53, 71),  // Keypad NumLock/Clear kVK_ANSI_KeypadClear
        (0x54, 75),  // Keypad / kVK_ANSI_KeypadDivide
        (0x55, 67),  // Keypad * kVK_ANSI_KeypadMultiply
        (0x56, 78),  // Keypad - kVK_ANSI_KeypadMinus
        (0x57, 69),  // Keypad + kVK_ANSI_KeypadPlus
        (0x58, 76),  // Keypad Enter kVK_ANSI_KeypadEnter
        (0x59, 83),  // Keypad 1 kVK_ANSI_Keypad1
        (0x5a, 84),  // Keypad 2 kVK_ANSI_Keypad2
        (0x5b, 85),  // Keypad 3 kVK_ANSI_Keypad3
        (0x5c, 86),  // Keypad 4 kVK_ANSI_Keypad4
        (0x5d, 87),  // Keypad 5 kVK_ANSI_Keypad5
        (0x5e, 88),  // Keypad 6 kVK_ANSI_Keypad6
        (0x5f, 89),  // Keypad 7 kVK_ANSI_Keypad7
        (0x60, 91),  // Keypad 8 kVK_ANSI_Keypad8
        (0x61, 92),  // Keypad 9 kVK_ANSI_Keypad9
        (0x62, 82),  // Keypad 0 kVK_ANSI_Keypad0
        (0x63, 65),  // Keypad . kVK_ANSI_KeypadDecimal
        (0x64, 10),  // Non-US \ kVK_ISO_Section
        (0x67, 81),  // Keypad = kVK_ANSI_KeypadEquals
        (0x68, 105), // F13 kVK_F13
        (0x69, 107), // F14 kVK_F14
        (0x6a, 113), // F15 kVK_F15
        (0x6b, 106), // F16 kVK_F16
        (0x6c, 64),  // F17 kVK_F17
        (0x6d, 79),  // F18 kVK_F18
        (0x6e, 80),  // F19 kVK_F19
        (0x6f, 90),  // F20 kVK_F20
        (0x7f, 74),  // Mute kVK_Mute
        (0x80, 72),  // Volume Up kVK_VolumeUp
        (0x81, 73),  // Volume Down kVK_VolumeDown
        (0xe0, 59),  // Left Control kVK_Control
        (0xe1, 56),  // Left Shift kVK_Shift
        (0xe2, 58),  // Left Alt kVK_Option
        (0xe3, 55),  // Left GUI kVK_Command
        (0xe4, 62),  // Right Control kVK_RightControl
        (0xe5, 60),  // Right Shift kVK_RightShift
        (0xe6, 61),  // Right Alt kVK_RightOption
        (0xe7, 54),  // Right GUI kVK_RightCommand
    ];

    #[test]
    fn independent_table_pins_every_mapping() {
        for (usage, code) in EXPECTED {
            assert_eq!(keycode(usage), Some(code), "usage {usage:#x}");
            assert_eq!(usage_for(i64::from(code)), Some(usage), "kVK {code}");
        }
        for usage in 0..=0xffu16 {
            if !EXPECTED.iter().any(|&(u, _)| u == usage) {
                assert_eq!(keycode(usage), None, "usage {usage:#x} tak boleh dipetakan");
            }
        }
    }

    #[test]
    fn decode_rejects_invalid_native_codes() {
        assert_eq!(usage_for(0), Some(0x04));
        assert_eq!(usage_for(-1), None);
        assert_eq!(usage_for(65536), None);
        assert_eq!(usage_for(65535), None);
        assert_eq!(usage_for(10), Some(0x64)); // kVK_ISO_Section
        assert_eq!(usage_for(127), None); // kode virtual tak dikenal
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
