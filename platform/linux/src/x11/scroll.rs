//! Akumulator scroll MURNI: delta K-1 dalam 1/120 takik -> langkah tombol roda X11 (4/5 vertikal,
//! 6/7 horizontal). Sisa di bawah satu takik disimpan; arah berbalik membuang sisa lama.

/// Satuan delta K-1 per takik roda.
pub const UNITS_PER_NOTCH: i32 = 120;
/// Batas langkah per panggilan per sumbu (kelebihan dibuang, pola `MAX_SCROLL_STEPS` lama).
pub const MAX_SCROLL_STEPS: u32 = 8;

/// Tombol X11: 4 = atas, 5 = bawah, 6 = kiri, 7 = kanan (pemetaan sama dengan kode lama:
/// delta >= 0 -> 4/6, negatif -> 5/7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollAccum {
    x: i32,
    y: i32,
}

impl ScrollAccum {
    pub fn new() -> Self {
        Self::default()
    }

    /// Menambah delta, mengembalikan `[(tombol vertikal, langkah), (tombol horizontal, langkah)]`.
    /// Langkah 0 = tidak ada yang dikirim untuk sumbu itu.
    pub fn push(&mut self, dx: i32, dy: i32) -> [(u8, u32); 2] {
        [(&mut self.y, dy, 4, 5), (&mut self.x, dx, 6, 7)].map(
            |(acc, delta, positive, negative)| {
                if delta != 0 && (*acc < 0) != (delta < 0) && *acc != 0 {
                    *acc = 0;
                }
                *acc = acc.saturating_add(delta);
                let whole = *acc / UNITS_PER_NOTCH;
                *acc %= UNITS_PER_NOTCH;
                (
                    if whole >= 0 { positive } else { negative },
                    whole.unsigned_abs().min(MAX_SCROLL_STEPS),
                )
            },
        )
    }

    /// Membuang semua sisa (dipakai saat pembersihan lease).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Sisa yang belum menjadi satu takik `(x, y)`.
    pub fn remainder(&self) -> (i32, i32) {
        (self.x, self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_notches_map_to_buttons() {
        let mut a = ScrollAccum::new();
        assert_eq!(a.push(0, 120), [(4, 1), (6, 0)]);
        assert_eq!(a.push(0, -240), [(5, 2), (6, 0)]);
        assert_eq!(a.push(120, 0), [(4, 0), (6, 1)]);
        assert_eq!(a.push(-360, 0), [(4, 0), (7, 3)]);
    }

    #[test]
    fn fractions_accumulate_across_calls() {
        let mut a = ScrollAccum::new();
        assert_eq!(a.push(0, 50)[0].1, 0);
        assert_eq!(a.push(0, 50)[0].1, 0);
        assert_eq!(a.push(0, 50), [(4, 1), (6, 0)]);
        assert_eq!(a.remainder(), (0, 30));
    }

    #[test]
    fn direction_reversal_drops_stale_remainder() {
        let mut a = ScrollAccum::new();
        a.push(0, 100);
        // Tanpa pembuangan: 100 - 30 = 70 (tak ada takik); dengan: -30.
        assert_eq!(a.push(0, -30)[0].1, 0);
        assert_eq!(a.remainder(), (0, -30));
    }

    #[test]
    fn capped_and_extra_dropped() {
        let mut a = ScrollAccum::new();
        assert_eq!(a.push(0, 120 * 100)[0], (4, MAX_SCROLL_STEPS));
        assert_eq!(a.remainder(), (0, 0));
        assert_eq!(a.push(i32::MIN, 0)[1], (7, MAX_SCROLL_STEPS));
        assert_eq!(a.push(i32::MAX, i32::MAX), [(4, 8), (6, 8)]);
    }

    #[test]
    fn reset_drops_remainder() {
        let mut a = ScrollAccum::new();
        a.push(30, 50);
        assert_eq!(a.remainder(), (30, 50));
        a.reset();
        assert_eq!(a.remainder(), (0, 0));
    }

    #[test]
    fn zero_is_noop() {
        let mut a = ScrollAccum::new();
        assert_eq!(a.push(0, 0), [(4, 0), (6, 0)]);
    }
}
