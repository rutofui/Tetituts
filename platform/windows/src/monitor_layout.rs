//! Penyusunan ulang monitor fisik → ruang logis (D-11). Murni; tidak digerbangi `cfg`.
//! KERANGKA WS-01: tiap monitor diskalakan sendiri ke piksel logis (`fisik * 96 / dpi`). Isi penuh
//! (mempertahankan ketetanggaan dan tanpa tumpang tindih untuk skala campuran) milik WS-70.
//! Urutan keluaran = urutan masukan (`monitors::Provider` satu-satunya sumber urutan, K-8).

use tetituts::proto::MonitorInfo;

/// DPI dasar Windows (skala 100%).
pub const BASE_DPI: u32 = 96;

/// Monitor dalam piksel fisik desktop virtual.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalMonitor {
    /// Id perangkat stabil (≤ `proto::MAX_MONITOR_ID_BYTES`).
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// DPI efektif (96 = 100%); 0 diperlakukan sebagai 96.
    pub dpi: u32,
    pub primary: bool,
}

fn scale_round(value: i64, dpi: u32) -> i64 {
    // pembulatan ke terdekat, setengah menjauhi nol
    let num = value * i64::from(BASE_DPI);
    let den = i64::from(dpi);
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

pub fn arrange(physical: &[PhysicalMonitor]) -> Vec<MonitorInfo> {
    physical
        .iter()
        .map(|m| {
            let dpi = if m.dpi == 0 { BASE_DPI } else { m.dpi };
            MonitorInfo {
                id: m.id.clone(),
                x: scale_round(i64::from(m.x), dpi) as i32,
                y: scale_round(i64::from(m.y), dpi) as i32,
                w: scale_round(i64::from(m.w), dpi).max(1) as u32,
                h: scale_round(i64::from(m.h), dpi).max(1) as u32,
                scale_milli: (u64::from(dpi) * 1000 / u64::from(BASE_DPI)) as u32,
                primary: m.primary,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32, dpi: u32, primary: bool) -> PhysicalMonitor {
        PhysicalMonitor {
            id: id.into(),
            x,
            y,
            w,
            h,
            dpi,
            primary,
        }
    }

    #[test]
    fn single_100_percent_monitor_is_identity() {
        let out = arrange(&[mon("A", 0, 0, 1920, 1080, 96, true)]);
        assert_eq!(
            out,
            vec![MonitorInfo {
                id: "A".into(),
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
                scale_milli: 1000,
                primary: true
            }]
        );
    }

    #[test]
    fn mixed_scales_convert_size_and_scale() {
        // 200% di kiri, 100% utama, 150% di kanan (piksel fisik berdampingan)
        let out = arrange(&[
            mon("L", -3840, 0, 3840, 2160, 192, false),
            mon("M", 0, 0, 1920, 1080, 96, true),
            mon("R", 1920, 0, 2880, 1620, 144, false),
        ]);
        assert_eq!(
            out.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["L", "M", "R"]
        );
        assert_eq!(
            (out[0].x, out[0].w, out[0].h, out[0].scale_milli),
            (-1920, 1920, 1080, 2000)
        );
        assert_eq!((out[1].x, out[1].w, out[1].scale_milli), (0, 1920, 1000));
        // KERANGKA: posisi x tiap monitor hanya diskalakan sendiri, sehingga R (x 1280..3200)
        // tumpang tindih dengan M (x 0..1920). Itu diketahui dan BUKAN harapan; WS-70 mengganti
        // penyusunan ulang. Yang dikunci di sini hanya ukuran dan skala.
        assert_eq!(
            (out[2].w, out[2].h, out[2].scale_milli),
            (1920, 1080, 1500)
        );
        assert_eq!(out.iter().filter(|m| m.primary).count(), 1);
    }

    #[test]
    fn zero_dpi_is_treated_as_base_and_sizes_stay_nonzero() {
        let out = arrange(&[mon("Z", 10, -10, 1, 1, 0, true)]);
        assert_eq!((out[0].x, out[0].y, out[0].w, out[0].h), (10, -10, 1, 1));
        assert_eq!(out[0].scale_milli, 1000);
        let tiny = arrange(&[mon("T", 0, 0, 1, 1, 960, false)]);
        assert_eq!((tiny[0].w, tiny[0].h), (1, 1));
    }

    #[test]
    fn negative_coordinates_round_symmetrically() {
        let out = arrange(&[mon("N", -100, 100, 100, 100, 144, false)]);
        assert_eq!((out[0].x, out[0].y), (-67, 67));
        assert!(arrange(&[]).is_empty());
    }
}
