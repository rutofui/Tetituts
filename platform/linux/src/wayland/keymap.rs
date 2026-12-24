//! Peta murni Wayland/libei: HID usage (K-1 `Control::Key`) <-> kode evdev,
//! tombol K-1 (`Control::Button`: 1 kiri, 2 kanan, 3 tengah) <-> kode BTN_* evdev,
//! scroll K-1 (1/120 takik, positif = kiri/atas) <-> libei (1/120 takik, positif = kanan/bawah).
//! Tidak digerbangi `cfg` agar dites di host mana pun. API ini dipakai capture.rs dan inject.rs.

/// Sumber kebenaran tunggal: (HID usage halaman 0x07, kode evdev `KEY_*` dari
/// linux/input-event-codes.h). Tanpa duplikat usage maupun evdev (dijaga tes).
/// Usage 0x32 (Non-US `#`) tidak ada di tabel: evdev-nya sama dengan 0x31 (KEY_BACKSLASH), jadi
/// hanya dipetakan satu arah di [`usage_to_evdev`] (agar `evdev_to_usage(43)` tetap 0x31).
#[rustfmt::skip]
const KEYS: &[(u16, u32)] = &[
    // Huruf A..Z.
    (0x04, 30),
    (0x05, 48),
    (0x06, 46),
    (0x07, 32),
    (0x08, 18),
    (0x09, 33),
    (0x0A, 34),
    (0x0B, 35),
    (0x0C, 23),
    (0x0D, 36),
    (0x0E, 37),
    (0x0F, 38),
    (0x10, 50),
    (0x11, 49),
    (0x12, 24),
    (0x13, 25),
    (0x14, 16),
    (0x15, 19),
    (0x16, 31),
    (0x17, 20),
    (0x18, 22),
    (0x19, 47),
    (0x1A, 17),
    (0x1B, 45),
    (0x1C, 21),
    (0x1D, 44),
    // Angka 1..9, 0.
    (0x1E, 2),
    (0x1F, 3),
    (0x20, 4),
    (0x21, 5),
    (0x22, 6),
    (0x23, 7),
    (0x24, 8),
    (0x25, 9),
    (0x26, 10),
    (0x27, 11),
    // Enter, Esc, Backspace, Tab, Space, - = [ ] \ ; ' ` , . /, CapsLock.
    (0x28, 28),
    (0x29, 1),
    (0x2A, 14),
    (0x2B, 15),
    (0x2C, 57),
    (0x2D, 12),
    (0x2E, 13),
    (0x2F, 26),
    (0x30, 27),
    (0x31, 43),
    (0x33, 39),
    (0x34, 40),
    (0x35, 41),
    (0x36, 51),
    (0x37, 52),
    (0x38, 53),
    (0x39, 58),
    // F1..F12.
    (0x3A, 59),
    (0x3B, 60),
    (0x3C, 61),
    (0x3D, 62),
    (0x3E, 63),
    (0x3F, 64),
    (0x40, 65),
    (0x41, 66),
    (0x42, 67),
    (0x43, 68),
    (0x44, 87),
    (0x45, 88),
    // PrintScreen(SYSRQ), ScrollLock, Pause, Insert, Home, PageUp, Delete, End, PageDown.
    (0x46, 99),
    (0x47, 70),
    (0x48, 119),
    (0x49, 110),
    (0x4A, 102),
    (0x4B, 104),
    (0x4C, 111),
    (0x4D, 107),
    (0x4E, 109),
    // Panah kanan, kiri, bawah, atas.
    (0x4F, 106),
    (0x50, 105),
    (0x51, 108),
    (0x52, 103),
    // NumLock, KP / * - + Enter, KP1..KP9, KP0, KP.
    (0x53, 69),
    (0x54, 98),
    (0x55, 55),
    (0x56, 74),
    (0x57, 78),
    (0x58, 96),
    (0x59, 79),
    (0x5A, 80),
    (0x5B, 81),
    (0x5C, 75),
    (0x5D, 76),
    (0x5E, 77),
    (0x5F, 71),
    (0x60, 72),
    (0x61, 73),
    (0x62, 82),
    (0x63, 83),
    // NonUS `\` (102ND), Application (COMPOSE), Power, KP=.
    (0x64, 86),
    (0x65, 127),
    (0x66, 116),
    (0x67, 117),
    // F13..F24.
    (0x68, 183),
    (0x69, 184),
    (0x6A, 185),
    (0x6B, 186),
    (0x6C, 187),
    (0x6D, 188),
    (0x6E, 189),
    (0x6F, 190),
    (0x70, 191),
    (0x71, 192),
    (0x72, 193),
    (0x73, 194),
    // Mute, Volume Up, Volume Down.
    (0x7F, 113),
    (0x80, 115),
    (0x81, 114),
    // KP comma.
    (0x85, 121),
    // International/LANG: RO, KATAKANAHIRAGANA, YEN, HENKAN, MUHENKAN, HANGEUL, HANJA,
    // KATAKANA, HIRAGANA.
    (0x87, 89),
    (0x88, 93),
    (0x89, 124),
    (0x8A, 92),
    (0x8B, 94),
    (0x8C, 95), // KEY_KPJPCOMMA
    (0x90, 122),
    (0x91, 123),
    (0x92, 90),
    (0x93, 91),
    // Modifier: LCtrl, LShift, LAlt, LMeta, RCtrl, RShift, RAlt, RMeta.
    (0xE0, 29),
    (0xE1, 42),
    (0xE2, 56),
    (0xE3, 125),
    (0xE4, 97),
    (0xE5, 54),
    (0xE6, 100),
    (0xE7, 126),
];

/// Left, right, middle and the two side buttons (BTN_SIDE / BTN_EXTRA).
const BUTTONS: &[(u16, u32)] = &[(1, 0x110), (2, 0x111), (3, 0x112), (4, 0x113), (5, 0x114)];

/// HID usage halaman Keyboard (0x07) -> kode evdev (`KEY_*`), `None` bila tak terpetakan.
pub fn usage_to_evdev(usage: u16) -> Option<u32> {
    if usage == 0x32 {
        return Some(43); // Non-US # (tuts ISO) -> KEY_BACKSLASH, seperti hid-input.c kernel
    }
    KEYS.iter().find(|(u, _)| *u == usage).map(|(_, e)| *e)
}

/// Kode evdev (`KEY_*`) -> HID usage, `None` bila tak terpetakan.
pub fn evdev_to_usage(code: u32) -> Option<u16> {
    KEYS.iter().find(|(_, e)| *e == code).map(|(u, _)| *u)
}

/// Tombol K-1 -> kode evdev `BTN_*`.
pub fn button_to_evdev(button: u16) -> Option<u32> {
    BUTTONS.iter().find(|(b, _)| *b == button).map(|(_, e)| *e)
}

/// Kode evdev `BTN_*` -> tombol K-1.
pub fn evdev_to_button(code: u32) -> Option<u16> {
    BUTTONS.iter().find(|(_, e)| *e == code).map(|(b, _)| *b)
}

/// Scroll K-1 (dx, dy) -> nilai `scroll_discrete` libei (dx, dy).
/// positif horizontal = kiri, vertikal = atas. libei/evdev: positif = kanan/bawah
/// (dokumen `ei_scroll` hanya menyebut 120 = satu takik; arah mengikuti konvensi libei).
/// Kedua sumbu dibalik; `i32::MIN` jenuh ke `i32::MAX`.
pub fn scroll_to_ei(dx: i32, dy: i32) -> (i32, i32) {
    (dx.saturating_neg(), dy.saturating_neg())
}

/// Nilai `scroll_discrete` libei (dx, dy) -> scroll K-1 (dx, dy). Kebalikan `scroll_to_ei`.
pub fn ei_to_scroll(dx: i32, dy: i32) -> (i32, i32) {
    (dx.saturating_neg(), dy.saturating_neg())
}

/// Piksel logis libei per satu takik roda.
// ponytail: tetap 15 px/takik (bawaan libinput), tidak bergantung perangkat/skala;
// kalibrasi pada compositor nyata di GF-WL (GNOME/KDE), lalu ganti konstanta ini.
pub const PX_PER_NOTCH: f64 = 15.0;

/// Akumulator scroll kontinu libei (`ei_scroll.scroll`, piksel logis float) -> takik K-1
/// (1/120, positif = kiri/atas). Sisa pecahan dibawa ke panggilan berikut per sumbu;
/// arah berlawanan mengurangi sisa lebih dulu.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ScrollAccum {
    x: f64,
    y: f64,
}

impl ScrollAccum {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tambah delta libei (piksel; positif = kanan/bawah), kembalikan takik K-1 (dx, dy)
    /// utuh (1/120) yang sudah terkumpul. Nilai non-hingga diabaikan.
    pub fn push(&mut self, px_x: f32, px_y: f32) -> (i32, i32) {
        let (ex, ey) = (Self::step(&mut self.x, px_x), Self::step(&mut self.y, px_y));
        ei_to_scroll(ex, ey)
    }

    /// `scroll_stop`/`is_cancel`/hilang fokus: buang sisa agar tidak bocor ke gestur berikut.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn step(acc: &mut f64, px: f32) -> i32 {
        if !px.is_finite() {
            return 0;
        }
        *acc += f64::from(px) * 120.0 / PX_PER_NOTCH;
        let whole = acc.trunc();
        *acc -= whole;
        whole as i32 // `as` jenuh; delta tak mungkin mendekati i32::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use tetituts::ports::Chord;

    #[test]
    fn no_duplicates_and_round_trip() {
        let usages: BTreeSet<_> = KEYS.iter().map(|(u, _)| *u).collect();
        let codes: BTreeSet<_> = KEYS.iter().map(|(_, e)| *e).collect();
        assert_eq!(usages.len(), KEYS.len());
        assert_eq!(codes.len(), KEYS.len());
        for &(u, e) in KEYS {
            assert_eq!(usage_to_evdev(u), Some(e));
            assert_eq!(evdev_to_usage(e), Some(u));
        }
        assert_eq!(usage_to_evdev(0x00), None);
        assert_eq!(usage_to_evdev(0x32), Some(43)); // satu arah
        assert_eq!(evdev_to_usage(43), Some(0x31));
        assert_eq!(evdev_to_usage(0), None);
    }

    #[test]
    fn anchors() {
        // Seluruh huruf (mudah tertukar, mis. B/C, M/N): KEY_A..KEY_Z dari input-event-codes.h.
        let letters = [
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
            17, 45, 21, 44,
        ];
        for (i, e) in letters.into_iter().enumerate() {
            assert_eq!(usage_to_evdev(0x04 + i as u16), Some(e), "huruf {}", i);
        }
        assert_eq!(usage_to_evdev(0x04), Some(30)); // A
        assert_eq!(usage_to_evdev(0x27), Some(11)); // 0
        assert_eq!(usage_to_evdev(0x64), Some(86)); // 102ND
        assert_eq!(usage_to_evdev(0x65), Some(127)); // COMPOSE
        assert_eq!(usage_to_evdev(0x73), Some(194)); // F24
        for (u, e) in [
            (0xE0, 29),
            (0xE1, 42),
            (0xE2, 56),
            (0xE3, 125),
            (0xE4, 97),
            (0xE5, 54),
            (0xE6, 100),
            (0xE7, 126),
        ] {
            assert_eq!(usage_to_evdev(u), Some(e));
        }
    }

    #[test]
    fn every_chord_key_is_mapped() {
        let mut names: Vec<String> = ('A'..='Z').map(|c| format!("Key{c}")).collect();
        names.extend((0..=9).map(|d| format!("Digit{d}")));
        names.extend((1..=24).map(|f| format!("F{f}")));
        names.extend(
            "Enter Escape Backspace Tab Space Minus Equal BracketLeft BracketRight Backslash \
             Semicolon Quote Backquote Comma Period Slash CapsLock PrintScreen ScrollLock Pause \
             Insert Home PageUp Delete End PageDown ArrowRight ArrowLeft ArrowDown ArrowUp"
                .split(' ')
                .map(String::from),
        );
        for n in names {
            let chord = Chord {
                key: n.clone(),
                ..Default::default()
            };
            let u = chord
                .key_usage()
                .unwrap_or_else(|| panic!("{n} tak dikenal Chord"));
            assert!(
                usage_to_evdev(u).is_some(),
                "{n} (usage {u:#x}) tak terpetakan"
            );
        }
    }

    #[test]
    fn buttons() {
        assert_eq!(button_to_evdev(1), Some(0x110));
        assert_eq!(button_to_evdev(2), Some(0x111));
        assert_eq!(button_to_evdev(3), Some(0x112));
        assert_eq!(button_to_evdev(0), None);
        assert_eq!(button_to_evdev(4), Some(0x113));
        assert_eq!(button_to_evdev(5), Some(0x114));
        assert_eq!(button_to_evdev(6), None);
        for b in 1..=5 {
            assert_eq!(evdev_to_button(button_to_evdev(b).unwrap()), Some(b));
        }
        assert_eq!(evdev_to_button(0x115), None);
    }

    #[test]
    fn scroll_signs() {
        // K-1 atas (+dy) = libei naik = negatif; K-1 kiri (+dx) = libei negatif.
        assert_eq!(scroll_to_ei(120, 240), (-120, -240));
        assert_eq!(ei_to_scroll(-120, 120), (120, -120));
        for (x, y) in [(0, 0), (7, -9), (i32::MAX, i32::MIN + 1)] {
            let (a, b) = scroll_to_ei(x, y);
            assert_eq!(ei_to_scroll(a, b), (x, y));
        }
        assert_eq!(scroll_to_ei(i32::MIN, 0), (i32::MAX, 0));
    }

    #[test]
    fn accumulator() {
        let mut a = ScrollAccum::new();
        // 15 px = 1 takik ke bawah libei = -120 K-1.
        assert_eq!(a.push(0.0, 15.0), (0, -120));
        // 1 px = 8 satuan; sisa 0 karena bulat. 0.5 px = 4.
        assert_eq!(a.push(0.0, 0.5), (0, -4));
        // Sisa pecahan dibawa: 0.1 px = 0.8 satuan -> 0, lalu 0.8 + 0.8 = 1.6 -> 1.
        let mut b = ScrollAccum::new();
        assert_eq!(b.push(0.1, 0.0), (0, 0));
        assert_eq!(b.push(0.1, 0.0), (-1, 0));
        // Arah berlawanan mengurangi sisa dulu (0.6 sisa; -0.1 px = -0.8 -> -0.2 -> 0).
        assert_eq!(b.push(-0.1, 0.0), (0, 0));
        // Reset membuang sisa.
        let mut c = ScrollAccum::new();
        c.push(0.1, 0.1);
        c.reset();
        assert_eq!(c, ScrollAccum::new());
        assert_eq!(c.push(f32::NAN, f32::INFINITY), (0, 0));
        // Kiri libei negatif -> K-1 positif.
        assert_eq!(c.push(-15.0, 0.0), (120, 0));
    }
}
