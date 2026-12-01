//! Scroll murni: `Input::Scroll` bermakna 1/120 takik (D-10, K-1); positif = kiri/atas.
//! Windows memakai satuan yang sama (`WHEEL_DELTA` = 120 per takik) dan menerima nilai
//! sub-takik, jadi injeksi meneruskannya langsung ("scroll 1/120 langsung").
//! Juga memuat pemetaan murni `MoveTo` → koordinat absolut `SendInput` (`absolute_on_virtual_desktop`;
//! ditaruh di sini karena `inject` bergerbang `cfg(windows)` sedangkan tesnya harus jalan di host).
//! Tidak digerbangi `cfg` agar tesnya jalan di host mana pun.

use crate::monitor_layout::PhysicalMonitor;
use tetituts::layout::denormalize;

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

/// Koordinat absolut `SendInput` (`MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`, 0..=65535 melintang
/// desktop virtual = gabungan persegi fisik semua monitor) untuk titik `(x, y)` (0..=65535 melintang
/// monitor berid `id`). `None` bila id tak ada atau desktop virtual kosong.
pub fn absolute_on_virtual_desktop(
    monitors: &[PhysicalMonitor],
    id: &str,
    x: u16,
    y: u16,
) -> Option<(i32, i32)> {
    let target = monitors.iter().find(|m| m.id == id)?;
    let end = |m: &PhysicalMonitor, horizontal: bool| {
        let (o, n) = if horizontal { (m.x, m.w) } else { (m.y, m.h) };
        i64::from(o) + i64::from(n)
    };
    let min_x = monitors.iter().map(|m| i64::from(m.x)).min()?;
    let min_y = monitors.iter().map(|m| i64::from(m.y)).min()?;
    let span_x = monitors.iter().map(|m| end(m, true)).max()? - min_x;
    let span_y = monitors.iter().map(|m| end(m, false)).max()? - min_y;
    if span_x <= 0 || span_y <= 0 {
        return None;
    }
    let px = i64::from(target.x) + i64::from(denormalize(x, target.w));
    let py = i64::from(target.y) + i64::from(denormalize(y, target.h));
    Some((
        virtual_abs(px - min_x, span_x),
        virtual_abs(py - min_y, span_y),
    ))
}

/// Piksel `px` (0..span) → nilai absolut 0..=65535. Titik ujung memetakan ke 0 dan 65535
/// sehingga tepi terjauh desktop virtual selalu terjangkau; titik tengah dibidik dengan aman
/// agar `floor(abs * span / 65536)` maupun `MulDiv(abs, span - 1, 65535)` tepat kembali ke `px`.
fn virtual_abs(px: i64, span: i64) -> i32 {
    let px = px.clamp(0, span - 1);
    if px == 0 {
        0
    } else if px == span - 1 {
        65535
    } else {
        let bias = 32768_i64.max(span - 1);
        ((px * 65536 + bias) / span).min(65535) as i32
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

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32) -> PhysicalMonitor {
        PhysicalMonitor {
            id: id.into(),
            x,
            y,
            w,
            h,
            dpi: 96,
            primary: x == 0 && y == 0,
        }
    }

    /// Model konversi Windows: piksel = floor(abs * span / 65536).
    fn back(abs: i32, span: i64) -> i64 {
        i64::from(abs) * span / 65536
    }

    #[test]
    fn move_to_single_monitor_corners() {
        let m = [mon("A", 0, 0, 1920, 1080)];
        assert_eq!(absolute_on_virtual_desktop(&m, "A", 0, 0), Some((0, 0)));
        let (ax, ay) = absolute_on_virtual_desktop(&m, "A", 65535, 65535).unwrap();
        assert_eq!((back(ax, 1920), back(ay, 1080)), (1919, 1079));
        assert!(ax <= 65535 && ay <= 65535);
        let (cx, cy) = absolute_on_virtual_desktop(&m, "A", 32768, 32768).unwrap();
        assert_eq!((back(cx, 1920), back(cy, 1080)), (960, 540));
    }

    #[test]
    fn move_to_negative_origin_and_mixed_desktop() {
        // kiri berkoordinat negatif (dan naik), utama di tengah, kecil di kanan-bawah
        let m = [
            mon("L", -1920, -200, 1920, 1080),
            mon("P", 0, 0, 2560, 1440),
            mon("R", 2560, 600, 1280, 720),
        ];
        let (min_x, min_y, sx, sy) = (-1920_i64, -200_i64, 1920 + 2560 + 1280, 1640_i64);
        // sudut kiri-atas monitor L = pojok desktop virtual
        assert_eq!(absolute_on_virtual_desktop(&m, "L", 0, 0), Some((0, 0)));
        // sudut kanan-bawah monitor L → piksel fisik (-1, 879)
        let (ax, ay) = absolute_on_virtual_desktop(&m, "L", 65535, 65535).unwrap();
        assert_eq!((back(ax, sx) + min_x, back(ay, sy) + min_y), (-1, 879));
        // sudut monitor utama: (0,0) dan (2559,1439)
        let (ax, ay) = absolute_on_virtual_desktop(&m, "P", 0, 0).unwrap();
        assert_eq!((back(ax, sx) + min_x, back(ay, sy) + min_y), (0, 0));
        let (ax, ay) = absolute_on_virtual_desktop(&m, "P", 65535, 65535).unwrap();
        assert_eq!((back(ax, sx) + min_x, back(ay, sy) + min_y), (2559, 1439));
        // sudut kanan-bawah monitor R = ujung desktop virtual pada x; nilai tidak melebihi 65535
        let (ax, ay) = absolute_on_virtual_desktop(&m, "R", 65535, 65535).unwrap();
        assert_eq!((back(ax, sx) + min_x, back(ay, sy) + min_y), (3839, 1319));
        assert!(ax <= 65535 && ay <= 65535);
    }

    #[test]
    fn move_to_unknown_id_or_empty_is_none() {
        let m = [mon("A", 0, 0, 100, 100)];
        assert_eq!(absolute_on_virtual_desktop(&m, "B", 0, 0), None);
        assert_eq!(absolute_on_virtual_desktop(&[], "A", 0, 0), None);
    }

    #[test]
    fn virtual_abs_round_trips_every_pixel() {
        for span in [1_i64, 2, 800, 1920, 2560, 3840, 5280, 7680, 65536] {
            let mut prev = -1;
            for px in 0..span {
                let abs = virtual_abs(px, span);
                assert!((0..=65535).contains(&abs) && abs >= prev);
                assert_eq!(back(abs, span), px, "span {span} px {px}");
                prev = abs;
            }
        }
        // lebih lebar dari 65536 hanya dijepit, tidak meluap
        assert_eq!(virtual_abs(99_999, 100_000), 65535);
    }
}
