//! Komposisi flag event keyboard macOS, terpisah dari panggilan Core Graphics.

use crate::keymap;

/// Flag `CGEventFlags` bawaan tuts (bukan modifier yang ditahan): Fn/Globe
/// (`SecondaryFn`), keypad (`NumericPad`) dan `Help`.
pub(crate) const FLAG_FN: u64 = 1 << 23;
const FLAG_KEYPAD: u64 = 1 << 21;
const FLAG_HELP: u64 = 1 << 22;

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

/// Semua bit modifier (umum + sisi) yang dikelola sink.
pub(crate) fn modifier_mask() -> u64 {
    keymap::MODIFIERS
        .iter()
        .fold(0, |mask, (group, bit)| mask | group | bit)
}

/// Flag akhir event: bit lain dari `inherited` (mis. Caps Lock, non-coalesced) dipertahankan,
/// modifier diganti modifier sesi jarak jauh, dan Fn/keypad/Help diganti flag bawaan tuts.
/// Event dari sumber NULL mewarisi Fn basi (mis. setelah panah/F-key), yang membuat `E`
/// diterima sebagai Globe+E dan membuka pemilih emoji.
pub(crate) fn event_flags(inherited: u64, modifiers: u64, intrinsic: u64) -> u64 {
    let owned = modifier_mask() | FLAG_FN | FLAG_KEYPAD | FLAG_HELP;
    (inherited & !owned) | modifiers | intrinsic
}

#[test]
fn stale_fn_flag_never_reaches_letters() {
    use keymap::FLAG_SHIFT;
    let caps_lock = 1 << 16;
    let stale = FLAG_FN | FLAG_KEYPAD | FLAG_HELP | caps_lock | 0x100;
    // `E` (kVK 14) dengan Fn basi -> Fn dibuang (tanpa itu: Globe+E = pemilih emoji).
    let e = event_flags(stale, FLAG_SHIFT | 0x2, intrinsic_flags(14));
    assert_eq!(e, caps_lock | 0x100 | FLAG_SHIFT | 0x2);
    // Tuts yang memang membawa Fn/keypad pada keyboard fisik tetap membawanya.
    let left_arrow = event_flags(0, 0, intrinsic_flags(123));
    assert_eq!(left_arrow, FLAG_FN | FLAG_KEYPAD);
    // F1, Forward Delete, keypad 1.
    assert_eq!(event_flags(0, 0, intrinsic_flags(122)), FLAG_FN);
    assert_eq!(event_flags(0, 0, intrinsic_flags(117)), FLAG_FN);
    assert_eq!(event_flags(0, 0, intrinsic_flags(83)), FLAG_KEYPAD);
    // Help/Insert dan Keypad Clear mengikuti flag bawaan macOS.
    assert_eq!(event_flags(0, 0, intrinsic_flags(114)), FLAG_FN | FLAG_HELP);
    assert_eq!(event_flags(0, 0, intrinsic_flags(71)), FLAG_FN);
    // Tidak ada tuts huruf/angka/tanda baca yang membawa Fn.
    for code in (0x04..=0x38u16).filter_map(keymap::keycode) {
        assert_eq!(intrinsic_flags(code), 0, "kVK {code}");
    }
}
