//! Scroll murni: `Input::Scroll` bermakna 1/120 takik (D-10, K-1); positif = kiri/atas.
//! Windows memakai satuan yang sama (`WHEEL_DELTA` = 120 per takik) dan menerima nilai
//! sub-takik, jadi injeksi meneruskannya langsung ("scroll 1/120 langsung").
//! Tidak digerbangi `cfg` agar tesnya jalan di host mana pun.

/// Satu takik roda Windows.
pub const WHEEL_DELTA: i32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// `MOUSEEVENTF_WHEEL`
    Vertical,
    /// `MOUSEEVENTF_HWHEEL`
    Horizontal,
}

/// Peristiwa roda yang harus dikirim: sumbu dan `mouseData` bertanda Windows
/// (vertikal positif = ke depan/atas; horizontal positif = kanan).
/// Sumbu bernilai nol dihilangkan. Urutan: vertikal lalu horizontal.
pub fn wheel_events(dx: i32, dy: i32) -> Vec<(Axis, i32)> {
    let mut out = Vec::with_capacity(2);
    if dy != 0 {
        out.push((Axis::Vertical, dy));
    }
    if dx != 0 {
        // Protokol: positif = kiri; Windows: positif = kanan. `saturating_neg` menjaga i32::MIN.
        out.push((Axis::Horizontal, dx.saturating_neg()));
    }
    out
}

/// Pengakumulasi sisa untuk tujuan yang hanya menerima kelipatan `step`
/// (1/120 takik): sisa di bawah `step` ditahan sampai cukup. Tanda dipertahankan
/// (sisa dihitung terhadap nol, bukan floor).
#[derive(Clone, Debug)]
pub struct Accumulator {
    step: i32,
    dx: i32,
    dy: i32,
}

impl Accumulator {
    /// `step` harus > 0; 0 diperlakukan sebagai 1.
    pub fn new(step: i32) -> Self {
        Self {
            step: step.max(1),
            dx: 0,
            dy: 0,
        }
    }

    /// Tambahkan delta; kembalikan `(dx, dy)` kelipatan `step` yang sudah dapat dikirim.
    pub fn add(&mut self, dx: i32, dy: i32) -> (i32, i32) {
        (
            Self::take(&mut self.dx, dx, self.step),
            Self::take(&mut self.dy, dy, self.step),
        )
    }

    /// Sisa yang masih ditahan `(dx, dy)`.
    pub fn remainder(&self) -> (i32, i32) {
        (self.dx, self.dy)
    }

    /// Buang sisa (mis. pada pelepasan lease).
    pub fn reset(&mut self) {
        self.dx = 0;
        self.dy = 0;
    }

    fn take(acc: &mut i32, delta: i32, step: i32) -> i32 {
        let total = i64::from(*acc) + i64::from(delta);
        let whole = total / i64::from(step) * i64::from(step);
        *acc = (total - whole) as i32;
        whole.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_keeps_direction_and_omits_zero_axes() {
        use Axis::*;
        for (dx, dy, expected) in [
            // positif = kiri/atas: kiri menjadi HWHEEL negatif, atas menjadi WHEEL positif
            (240, 120, &[(Vertical, 120), (Horizontal, -240)][..]),
            (-240, -120, &[(Vertical, -120), (Horizontal, 240)][..]),
            (0, -120, &[(Vertical, -120)][..]),
            (120, 0, &[(Horizontal, -120)][..]),
            // sub-takik diteruskan langsung
            (0, 7, &[(Vertical, 7)][..]),
        ] {
            assert_eq!(wheel_events(dx, dy), expected, "dx={dx} dy={dy}");
        }
        assert!(wheel_events(0, 0).is_empty());
        assert_eq!(wheel_events(i32::MIN, 0), [(Axis::Horizontal, i32::MAX)]);
    }

    #[test]
    fn accumulator_holds_remainder_and_keeps_sign() {
        let mut acc = Accumulator::new(WHEEL_DELTA);
        assert_eq!(acc.add(0, 50), (0, 0));
        assert_eq!(acc.add(0, 50), (0, 0));
        assert_eq!(acc.add(0, 50), (0, 120));
        assert_eq!(acc.remainder(), (0, 30));
        // arah berlawanan mengurangi sisa, tidak melompat satu takik
        assert_eq!(acc.add(0, -30), (0, 0));
        assert_eq!(acc.add(-100, -130), (0, -120));
        assert_eq!(acc.remainder(), (-100, -10));
        assert_eq!(acc.add(-20, 0), (-120, 0));
        assert_eq!(acc.add(0, 360), (0, 240));
        assert_eq!(acc.remainder(), (0, 110));
        acc.reset();
        assert_eq!(acc.remainder(), (0, 0));
    }

    #[test]
    fn accumulator_handles_extremes() {
        let mut acc = Accumulator::new(0);
        assert_eq!(acc.add(3, -4), (3, -4));
        let mut acc = Accumulator::new(120);
        let (_, dy) = acc.add(0, i32::MAX);
        assert_eq!(dy, i32::MAX / 120 * 120);
        let (_, dy) = acc.add(0, i32::MIN);
        assert!(dy <= 0);
    }
}
