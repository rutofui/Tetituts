//! Peta MURNI: HID usage (K-1) -> nama tuts fisik XKB 4 byte (salinan `key_name` dari
//! `desktop/src/x11_input.rs`). Posisi fisik HID dibiarkan ditafsirkan tata letak tujuan.

/// Nama tuts XKB (`AC01`, `RTRN`, ...; dilengkapi `\0`) untuk HID usage, atau `None`.
pub fn key_name(key: u16) -> Option<&'static [u8; 4]> {
    let indexed = |first: u16, names: &'static [&[u8; 4]]| names[usize::from(key - first)];
    Some(match key {
        0x04..=0x1d => indexed(
            0x04,
            &[
                b"AC01", b"AB05", b"AB03", b"AC03", b"AD03", b"AC04", b"AC05", b"AC06", b"AD08",
                b"AC07", b"AC08", b"AC09", b"AB07", b"AB06", b"AD09", b"AD10", b"AD01", b"AD04",
                b"AC02", b"AD05", b"AD07", b"AB04", b"AD02", b"AB02", b"AD06", b"AB01",
            ],
        ),
        0x1e..=0x27 => indexed(
            0x1e,
            &[
                b"AE01", b"AE02", b"AE03", b"AE04", b"AE05", b"AE06", b"AE07", b"AE08", b"AE09",
                b"AE10",
            ],
        ),
        0x28..=0x31 => indexed(
            0x28,
            &[
                b"RTRN", b"ESC\0", b"BKSP", b"TAB\0", b"SPCE", b"AE11", b"AE12", b"AD11", b"AD12",
                b"BKSL",
            ],
        ),
        0x33..=0x39 => indexed(
            0x33,
            &[
                b"AC10", b"AC11", b"TLDE", b"AB08", b"AB09", b"AB10", b"CAPS",
            ],
        ),
        0x3a..=0x45 => indexed(
            0x3a,
            &[
                b"FK01", b"FK02", b"FK03", b"FK04", b"FK05", b"FK06", b"FK07", b"FK08", b"FK09",
                b"FK10", b"FK11", b"FK12",
            ],
        ),
        0x46..=0x52 => indexed(
            0x46,
            &[
                b"PRSC", b"SCLK", b"PAUS", b"INS\0", b"HOME", b"PGUP", b"DELE", b"END\0", b"PGDN",
                b"RGHT", b"LEFT", b"DOWN", b"UP\0\0",
            ],
        ),
        0x53..=0x58 => indexed(
            0x53,
            &[b"NMLK", b"KPDV", b"KPMU", b"KPSU", b"KPAD", b"KPEN"],
        ),
        0x59..=0x63 => indexed(
            0x59,
            &[
                b"KP1\0", b"KP2\0", b"KP3\0", b"KP4\0", b"KP5\0", b"KP6\0", b"KP7\0", b"KP8\0",
                b"KP9\0", b"KP0\0", b"KPDL",
            ],
        ),
        0x64 => b"LSGT",
        0x67 => b"KPEQ",
        0xe0..=0xe7 => indexed(
            0xe0,
            &[
                b"LCTL", b"LFSH", b"LALT", b"LWIN", b"RCTL", b"RTSH", b"RALT", b"RWIN",
            ],
        ),
        _ => return None,
    })
}

/// Tombol logis X11 untuk nomor tombol K-1 (K-1: 1 kiri, 2 kanan, 3 tengah; X11: 1 kiri, 2 tengah, 3 kanan, jadi 2 dan 3 ditukar).
pub fn logical_button(button: u16) -> Option<u8> {
    match button {
        1 => Some(1),
        2 => Some(3),
        3 => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn known_anchors() {
        assert_eq!(key_name(0x04), Some(b"AC01"));
        assert_eq!(key_name(0x29), Some(b"ESC\0"));
        assert_eq!(key_name(0x52), Some(b"UP\0\0"));
        assert_eq!(key_name(0xe7), Some(b"RWIN"));
        assert_eq!(key_name(0x64), Some(b"LSGT"));
    }

    #[test]
    fn unmapped_usages() {
        for u in [0x00, 0x03, 0x32, 0x65, 0x66, 0x68, 0xdf, 0xe8, 0xffff] {
            assert_eq!(key_name(u), None, "{u:#x}");
        }
    }

    #[test]
    fn mapped_names_are_unique_and_every_range_member_maps() {
        let mut seen = BTreeSet::new();
        for u in 0u16..=0xffff {
            if let Some(n) = key_name(u) {
                assert!(seen.insert(*n), "nama ganda untuk {u:#x}");
            }
        }
        assert_eq!(seen.len(), 26 + 10 + 10 + 7 + 12 + 13 + 6 + 11 + 1 + 1 + 8);
    }

    #[test]
    fn chord_default_key_is_mapped() {
        let usage = tetituts::ports::Chord::default().key_usage().unwrap();
        assert!(key_name(usage).is_some());
    }

    #[test]
    fn buttons_swap_middle_and_right() {
        assert_eq!(logical_button(1), Some(1));
        assert_eq!(logical_button(2), Some(3));
        assert_eq!(logical_button(3), Some(2));
        assert_eq!(logical_button(0), None);
        assert_eq!(logical_button(4), None);
    }
}
