//! Penyusunan ulang monitor fisik → ruang logis (D-11). Murni; tidak digerbangi `cfg`.
//! `arrange`: tiap monitor diskalakan ke piksel logis (`fisik * 96 / dpi`), posisi diturunkan dari
//! tetangga yang sudah ditempatkan (ketetanggaan terjaga), sisa tumpang tindih digeser. Juga id
//! perangkat stabil, urutan, dan konversi titik fisik <-> logis.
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

/// Susun ulang monitor berpiksel fisik berskala campuran ke satu ruang logis (D-11): ukuran tiap
/// monitor = fisik*96/dpi; posisi diturunkan HANYA dari tetangga yang sudah ditempatkan dan
/// bersentuhan tepi secara fisik (`place`), sehingga monitor yang bersentuhan tepi tetap
/// bersentuhan tepi di sisi yang sama. Sumbu sejajar-tepi: ujung rata dipertahankan bila ada, jika
/// tidak dijangkarkan pada awal segmen tepi bersama (`edge_anchor`). Hasil akhir dijamin tanpa
/// tumpang tindih (tumpang tindih sisa, mis. monitor cermin atau susunan melingkar, digeser dengan
/// perpindahan terkecil; ketetanggaan itu hilang, itu batasnya).
///
/// BATAS JUJUR ketetanggaan (tes di modul ini, seed tetap): n = 2 selalu terjaga (0 hilang dari
/// 20.000 kasus acak). Susunan meja umum terjaga penuh: tiga monitor sebaris dengan tengah berskala
/// lain (0/1944), laptop di bawah dua monitor eksternal (0/108), dan laptop dengan monitor tepat di
/// atas + monitor di samping yang tidak saling sentuh (0/510). Untuk n >= 3 tidak dijamin: penempatan
/// rakus (tiap monitor sekali, tanpa mundur) memilih kandidat yang menjaga tetangga terbanyak, tetapi
/// bila skala berbeda membuat dua tetangga tak bisa disentuh bersamaan tanpa menggeser monitor yang
/// sudah ditempatkan, satu tetangga hilang. Di susunan meja yang diuji itu hanya terjadi pada siklus
/// kontak (tiga monitor saling sentuh): dua monitor berdampingan dengan laptop di bawah yang
/// menyentuh keduanya (16/1232), dan laptop dengan monitor atas dan monitor samping yang juga
/// menyentuh monitor atas (11/270; mis. monitor atas 4K 200% yang secara logis hanya selebar
/// monitor samping). Terukur pada 5.000 susunan pohon
/// acak: n=3 hilang di 4 kasus (0,08%), n=4 di 45 (0,9%); sisi terbalik 0 / 8 (0,16%). Riwayat:
/// sebelum U-1 23,7%/50,5% (jangkar dari monitor yang tidak bersentuhan), sebelum V-1 6,4%/16,0%
/// (urutan penempatan mengabaikan kontak sehingga `place` jatuh ke jalur cadangan); keduanya sudah
/// diperbaiki. Tanpa tumpang tindih dijamin untuk semua n.
/// Kontak < 1 piksel logis (mis. 1 px fisik di 200%) tak terwakili di ruang logis bulat. Primer di asal fisik (0,0) → asal logis (0,0).
pub fn arrange(physical: &[PhysicalMonitor]) -> Vec<MonitorInfo> {
    let n = physical.len();
    let dpi: Vec<u32> = physical
        .iter()
        .map(|m| if m.dpi == 0 { BASE_DPI } else { m.dpi })
        .collect();
    let size: Vec<(i64, i64)> = physical
        .iter()
        .zip(&dpi)
        .map(|(m, &d)| {
            (
                scale_round(i64::from(m.w), d).max(1),
                scale_round(i64::from(m.h), d).max(1),
            )
        })
        .collect();
    let mut pos: Vec<Option<(i64, i64)>> = vec![None; n];
    for i in placement_order(physical) {
        pos[i] = Some(place(i, physical, &dpi, &size, &pos));
    }
    let mut pos: Vec<(i64, i64)> = pos.into_iter().map(Option::unwrap_or_default).collect();
    if let Some(p) = physical
        .iter()
        .position(|m| m.primary && m.x == 0 && m.y == 0)
    {
        let (dx, dy) = pos[p];
        for q in &mut pos {
            *q = (q.0 - dx, q.1 - dy);
        }
    }
    physical
        .iter()
        .enumerate()
        .map(|(i, m)| MonitorInfo {
            id: m.id.clone(),
            x: pos[i].0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y: pos[i].1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            w: size[i].0.min(i64::from(u32::MAX)) as u32,
            h: size[i].1.min(i64::from(u32::MAX)) as u32,
            scale_milli: (u64::from(dpi[i]) * 1000 / u64::from(BASE_DPI)) as u32,
            primary: m.primary,
        })
        .collect()
}

fn span_overlap(a0: i64, a1: i64, b0: i64, b1: i64) -> i64 {
    a1.min(b1) - a0.max(b0)
}

fn pr(m: &PhysicalMonitor) -> (i64, i64, i64, i64) {
    (
        i64::from(m.x),
        i64::from(m.y),
        i64::from(m.x) + i64::from(m.w),
        i64::from(m.y) + i64::from(m.h),
    )
}

/// Panjang tumpang tindih vertikal bila `p` seluruhnya di kiri `m` (jika tidak, 0).
fn left_of(p: &PhysicalMonitor, m: &PhysicalMonitor) -> i64 {
    let (p, m) = (pr(p), pr(m));
    if p.2 <= m.0 {
        span_overlap(p.1, p.3, m.1, m.3).max(0)
    } else {
        0
    }
}

/// Panjang tumpang tindih horizontal bila `p` seluruhnya di atas `m` (jika tidak, 0).
fn above(p: &PhysicalMonitor, m: &PhysicalMonitor) -> i64 {
    let (p, m) = (pr(p), pr(m));
    if p.3 <= m.1 {
        span_overlap(p.0, p.2, m.0, m.2).max(0)
    } else {
        0
    }
}

/// `a` dan `b` bersentuhan tepi secara fisik (tepi bertemu dan rentang bersama > 0).
fn touching(a: &PhysicalMonitor, b: &PhysicalMonitor) -> bool {
    let (p, m) = (pr(a), pr(b));
    ((p.2 == m.0 || m.2 == p.0) && span_overlap(p.1, p.3, m.1, m.3) > 0)
        || ((p.3 == m.1 || m.3 == p.1) && span_overlap(p.0, p.2, m.0, m.2) > 0)
}

/// Urutan penempatan (V-1): setelah monitor pertama, monitor yang BERSENTUHAN fisik dengan monitor
/// yang sudah ditempatkan selalu didahulukan (penelusuran graf kontak), sehingga `place` punya
/// tetangga bersentuhan sebagai jangkar; jalur cadangan `place` (offset dari monitor terdekat yang
/// tidak bersentuhan) hanya dipakai susunan yang benar-benar terputus. Di antara kandidat setara:
/// tetangga kiri/atas lebih dulu (urutan topologis "siap"), lalu posisi fisik terkecil (x, y), lalu
/// indeks; siklus (mis. susunan kincir) diputus dengan kunci yang sama.
fn placement_order(physical: &[PhysicalMonitor]) -> Vec<usize> {
    let n = physical.len();
    let mut done = vec![false; n];
    let mut order = Vec::with_capacity(n);
    while order.len() < n {
        let ready = |i: usize| {
            (0..n).all(|j| {
                j == i
                    || done[j]
                    || (left_of(&physical[j], &physical[i]) == 0
                        && above(&physical[j], &physical[i]) == 0)
            })
        };
        let touches = |i: usize| (0..n).any(|j| done[j] && touching(&physical[j], &physical[i]));
        let started = !order.is_empty();
        let pick = (0..n)
            .filter(|&i| !done[i])
            .min_by_key(|&i| {
                (
                    started && !touches(i),
                    !ready(i),
                    physical[i].x,
                    physical[i].y,
                    i,
                )
            })
            .unwrap_or_default();
        done[pick] = true;
        order.push(pick);
    }
    order
}

/// Koordinat logis monitor baru di sumbu sejajar-tepi, dijangkarkan pada TITIK AWAL segmen tepi
/// bersama (`s = max(awal_m, awal_p)` fisik), bukan asal monitor rujukan: titik `s` jatuh di logis
/// yang sama bagi kedua monitor, sehingga rentang tepi bersama tidak menyusut ke nol walau DPI
/// berbeda dan monitor baru menjorok melewati asal rujukan (M-1).
fn edge_anchor(p_logical: i64, p_start: i64, m_start: i64, dpi_p: u32, dpi_m: u32) -> i64 {
    let s = m_start.max(p_start);
    p_logical + scale_round(s - p_start, dpi_p) - scale_round(s - m_start, dpi_m)
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Above,
    Below,
}

/// Posisi logis monitor `i` (sudah bebas tumpang tindih). Jangkar HANYA dari tetangga yang sudah
/// ditempatkan dan BERSENTUHAN tepi secara fisik (rentang bersama > 0); monitor yang sekadar
/// berada di kiri/atas tanpa bersentuhan tidak ikut menentukan posisi (U-1). Tiap tetangga
/// menyumbang kandidat: sumbu tegak lurus tepi = tepi logis tetangga; sumbu sejajar tepi = ujung
/// rata (bawah rata untuk tetangga kiri/kanan, kanan rata untuk tetangga atas/bawah; didahulukan)
/// lalu awal segmen tepi bersama (`edge_anchor`). Dari semua kombinasi kandidat x × y, setelah
/// `resolve_overlap`, dipilih yang mempertahankan tetangga bersentuhan terbanyak (seri → kandidat
/// paling awal). Tanpa tetangga yang bersentuhan (hanya monitor pertama atau susunan terputus,
/// karena `placement_order` mendahulukan monitor yang bersentuhan): offset fisik dari monitor
/// terdekat yang sudah ditempatkan.
fn place(
    i: usize,
    physical: &[PhysicalMonitor],
    dpi: &[u32],
    size: &[(i64, i64)],
    pos: &[Option<(i64, i64)>],
) -> (i64, i64) {
    let m = pr(&physical[i]);
    let (mw, mh) = size[i];
    // (kandidat ujung rata, kandidat lain) per sumbu; tetangga = (indeks, sisi tetangga relatif `i`)
    let (mut fx, mut ax, mut fy, mut ay) = (vec![], vec![], vec![], vec![]);
    let mut nbr: Vec<(usize, Side)> = vec![];
    let mut nearest: Option<(i64, usize)> = None;
    for (j, p) in physical.iter().enumerate() {
        let Some((px, py)) = pos[j] else { continue };
        let (pw, ph) = size[j];
        let q = pr(p);
        if (q.2 == m.0 || m.2 == q.0) && span_overlap(q.1, q.3, m.1, m.3) > 0 {
            ax.push(if q.2 == m.0 { px + pw } else { px - mw });
            if q.3 == m.3 {
                fy.push(py + ph - mh);
            }
            ay.push(edge_anchor(py, q.1, m.1, dpi[j], dpi[i]));
            nbr.push((j, if q.2 == m.0 { Side::Left } else { Side::Right }));
        }
        if (q.3 == m.1 || m.3 == q.1) && span_overlap(q.0, q.2, m.0, m.2) > 0 {
            ay.push(if q.3 == m.1 { py + ph } else { py - mh });
            if q.2 == m.2 {
                fx.push(px + pw - mw);
            }
            ax.push(edge_anchor(px, q.0, m.0, dpi[j], dpi[i]));
            nbr.push((j, if q.3 == m.1 { Side::Above } else { Side::Below }));
        }
        let gap = (q.0 - m.2).max(m.0 - q.2).max(0) + (q.1 - m.3).max(m.1 - q.3).max(0);
        if nearest.is_none_or(|(g, _)| gap < g) {
            nearest = Some((gap, j));
        }
    }
    if nbr.is_empty() {
        let start = match nearest {
            Some((_, j)) => {
                let (px, py) = pos[j].unwrap_or_default();
                let q = &physical[j];
                (
                    px + scale_round(m.0 - i64::from(q.x), dpi[j]),
                    py + scale_round(m.1 - i64::from(q.y), dpi[j]),
                )
            }
            None => (scale_round(m.0, dpi[i]), scale_round(m.1, dpi[i])),
        };
        return resolve_overlap(i, start, size, pos);
    }
    let kept = |(x, y): (i64, i64)| {
        nbr.iter()
            .filter(|&&(j, side)| {
                // sisi fisik harus terjaga: tetangga yang pindah ke sisi seberang tidak dihitung
                let (px, py) = pos[j].unwrap_or_default();
                let (pw, ph) = size[j];
                let along_y = span_overlap(py, py + ph, y, y + mh) > 0;
                let along_x = span_overlap(px, px + pw, x, x + mw) > 0;
                match side {
                    Side::Left => px + pw == x && along_y,
                    Side::Right => x + mw == px && along_y,
                    Side::Above => py + ph == y && along_x,
                    Side::Below => y + mh == py && along_x,
                }
            })
            .count()
    };
    let xs: Vec<i64> = fx.into_iter().chain(ax).collect();
    let ys: Vec<i64> = fy.into_iter().chain(ay).collect();
    // Cadangan: tepi semua monitor yang sudah ditempatkan, dipasangkan dengan kandidat tetangga di
    // sumbu lain. Menangani tetangga yang tepinya menyusut di bawah monitor lain (laptop di bawah
    // monitor kanan yang menjorok ke bawah monitor kiri) tanpa digeser `resolve_overlap` menjauh.
    let ex: Vec<i64> = (0..size.len())
        .filter_map(|j| pos[j].map(|(px, _)| [px + size[j].0, px - mw]))
        .flatten()
        .collect();
    let ey: Vec<i64> = (0..size.len())
        .filter_map(|j| pos[j].map(|(_, py)| [py + size[j].1, py - mh]))
        .flatten()
        .collect();
    let (xs, ys) = (&xs, &ys);
    let pairs = xs
        .iter()
        .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
        .chain(ex.iter().flat_map(|&x| ys.iter().map(move |&y| (x, y))))
        .chain(xs.iter().flat_map(|&x| ey.iter().map(move |&y| (x, y))));
    // ponytail: O(kandidat × resolve_overlap) ~ O(n^3) per monitor; berhenti begitu semua tetangga
    // terjaga, jadi n <= 4 (lazim) murah; grid 32 monitor (MAX_MONITORS) ~53 ms debug, dan
    // `to_physical`/`to_logical` memakai hasil `arranged` yang di-cache.
    let mut best: Option<(usize, (i64, i64))> = None;
    for (x, y) in pairs {
        let at = resolve_overlap(i, (x, y), size, pos);
        let k = kept(at);
        if best.is_none_or(|(b, _)| k > b) {
            best = Some((k, at));
            if k == nbr.len() {
                break;
            }
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// Geser `(x, y)` dengan perpindahan terkecil sampai tidak menumpuk monitor yang sudah ditempatkan.
fn resolve_overlap(
    i: usize,
    (mut x, mut y): (i64, i64),
    size: &[(i64, i64)],
    pos: &[Option<(i64, i64)>],
) -> (i64, i64) {
    let (w, h) = size[i];
    for _ in 0..4 * size.len() + 4 {
        let hit = (0..size.len()).find(|&j| {
            pos[j].is_some_and(|(px, py)| {
                span_overlap(x, x + w, px, px + size[j].0) > 0
                    && span_overlap(y, y + h, py, py + size[j].1) > 0
            })
        });
        let Some(j) = hit else { return (x, y) };
        let (px, py) = pos[j].unwrap_or_default();
        // kanan, bawah, kiri, atas; terkecil menang, seri → urutan ini
        let options = [
            (px + size[j].0 - x, (px + size[j].0, y)),
            (py + size[j].1 - y, (x, py + size[j].1)),
            (x + w - px, (px - w, y)),
            (y + h - py, (x, py - h)),
        ];
        (x, y) = options
            .iter()
            .min_by_key(|o| o.0)
            .map(|o| o.1)
            .unwrap_or((x, y));
    }
    // Tidak konvergen (mustahil untuk <= MAX_MONITORS): ke kanan semua yang ada.
    let right = (0..size.len())
        .filter_map(|j| pos[j].map(|(px, _)| px + size[j].0))
        .max()
        .unwrap_or(x);
    (right, y)
}

/// Id perangkat stabil dari path antarmuka perangkat (`\\?\DISPLAY#GSM5B09#5&1a2b3c4d&0&UID4352#{guid}`):
/// buang awalan `\\?\` dan GUID kelas di ujung (konstan), pertahankan bagian yang membedakan
/// panel+port; bila masih > `MAX_MONITOR_ID_BYTES`, pangkas ke awalan + `~` + hash FNV-1a 64 bit
/// seluruh path (deterministik antar boot dan versi Rust, tidak memakai `DefaultHasher`).
pub fn stable_device_id(interface_path: &str) -> String {
    use tetituts::proto::MAX_MONITOR_ID_BYTES as MAX;
    let t = interface_path
        .strip_prefix("\\\\?\\")
        .unwrap_or(interface_path);
    let t = match t.rfind("#{") {
        Some(i) if t.ends_with('}') => &t[..i],
        _ => t,
    };
    if t.len() <= MAX {
        return t.to_string();
    }
    let hash = interface_path
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    let suffix = format!("~{hash:016x}");
    let mut cut = MAX - suffix.len();
    while !t.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{suffix}", &t[..cut])
}

/// Urutan stabil: primer dulu, lalu x, y, id (tidak bergantung urutan enumerasi OS).
pub fn sort_stable(monitors: &mut [PhysicalMonitor]) {
    monitors.sort_by(|a, b| (!a.primary, a.x, a.y, &a.id).cmp(&(!b.primary, b.x, b.y, &b.id)));
}

/// Pastikan id unik (monitor kembar/cermin bisa berbagi path): duplikat diberi `~2`, `~3`, ...
/// (urutan harus sudah stabil), tetap <= `MAX_MONITOR_ID_BYTES`.
pub fn dedupe_ids(monitors: &mut [PhysicalMonitor]) {
    use tetituts::proto::MAX_MONITOR_ID_BYTES as MAX;
    for i in 1..monitors.len() {
        let base = monitors[i].id.clone();
        let mut n = 1;
        while monitors[..i].iter().any(|m| m.id == monitors[i].id) {
            n += 1;
            let suffix = format!("~{n}");
            let mut cut = base.len().min(MAX - suffix.len());
            while !base.is_char_boundary(cut) {
                cut -= 1;
            }
            monitors[i].id = format!("{}{suffix}", &base[..cut]);
        }
    }
}

/// KONTRAK INTERNAL WS-70 (Opus; dipakai `inject`, `capture`, `cursor`): titik di ruang logis
/// (keluaran [`arrange`]) → piksel fisik desktop virtual. Monitor logis yang memuat titik dipetakan
/// proporsional ke persegi fisiknya; `None` bila titik di luar semua monitor.
pub fn to_physical(physical: &[PhysicalMonitor], x: i32, y: i32) -> Option<(i32, i32)> {
    let logical = arranged(physical);
    let (l, p) = logical
        .iter()
        .zip(physical)
        .find(|(l, _)| contains(l.x, l.y, l.w, l.h, x, y))?;
    Some((
        p.x + scale_into(x - l.x, l.w, p.w),
        p.y + scale_into(y - l.y, l.h, p.h),
    ))
}

/// Kebalikan [`to_physical`]: piksel fisik desktop virtual → titik di ruang logis.
pub fn to_logical(physical: &[PhysicalMonitor], px: i32, py: i32) -> Option<(i32, i32)> {
    to_logical_in(physical, &arranged(physical), px, py)
}

/// [`arrange`] dengan cache satu entri (C-1): `to_physical`/`to_logical` dipanggil pada tiap
/// `cursor::warp_logical`/`position`, sedangkan susunan monitor jarang berubah.
fn arranged(physical: &[PhysicalMonitor]) -> Vec<MonitorInfo> {
    use std::sync::{Mutex, PoisonError};
    type Entry = (Vec<PhysicalMonitor>, Vec<MonitorInfo>);
    static CACHE: Mutex<Option<Entry>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((p, l)) = cache.as_ref() {
        if p.as_slice() == physical {
            return l.clone();
        }
    }
    let logical = arrange(physical);
    *cache = Some((physical.to_vec(), logical.clone()));
    logical
}

/// KONTRAK INTERNAL WS-70 (Opus, Perbaikan 1 n-1): [`to_logical`] dengan `logical = arrange(physical)`
/// yang sudah dihitung pemanggil (indeks sejajar), agar callback hook tidak menyusun ulang per event.
pub fn to_logical_in(
    physical: &[PhysicalMonitor],
    logical: &[MonitorInfo],
    px: i32,
    py: i32,
) -> Option<(i32, i32)> {
    let (l, p) = logical
        .iter()
        .zip(physical)
        .find(|(_, p)| contains(p.x, p.y, p.w, p.h, px, py))?;
    Some((
        l.x + scale_into(px - p.x, p.w, l.w),
        l.y + scale_into(py - p.y, p.h, l.h),
    ))
}

fn contains(x: i32, y: i32, w: u32, h: u32, px: i32, py: i32) -> bool {
    i64::from(px) >= i64::from(x)
        && i64::from(px) < i64::from(x) + i64::from(w)
        && i64::from(py) >= i64::from(y)
        && i64::from(py) < i64::from(y) + i64::from(h)
}

/// `offset` dalam `0..from` → `0..to` (proporsional, dibulatkan ke bawah, dijepit).
fn scale_into(offset: i32, from: u32, to: u32) -> i32 {
    let v = i64::from(offset) * i64::from(to) / i64::from(from.max(1));
    v.clamp(0, i64::from(to.max(1)) - 1) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_physical_and_back_on_mixed_dpi() {
        let phys = [
            mon("A", 0, 0, 1920, 1080, 96, true),
            mon("B", 1920, 0, 3840, 2160, 192, false),
        ];
        // Titik tengah tiap monitor logis kembali ke tengah fisiknya.
        let logical = arrange(&phys);
        for (l, p) in logical.iter().zip(&phys) {
            let c = (l.x + l.w as i32 / 2, l.y + l.h as i32 / 2);
            let got = to_physical(&phys, c.0, c.1).unwrap();
            assert_eq!(got, (p.x + p.w as i32 / 2, p.y + p.h as i32 / 2));
            assert_eq!(to_logical(&phys, got.0, got.1), Some(c));
        }
        assert_eq!(to_physical(&phys, -5, 0), None);
        assert_eq!(to_logical(&phys, 0, 5000), None);
        // cache `arranged` (C-1): susunan lain tidak memakai hasil susunan sebelumnya
        let left = [phys[0].clone(), mon("B", -3840, 0, 3840, 2160, 192, false)];
        assert_eq!(to_physical(&left, -960, 540), Some((-1920, 1080)));
        assert_eq!(to_logical(&left, -1920, 1080), Some((-960, 540)));
        assert_eq!(to_physical(&phys, 2880, 540), Some((3840, 1080)));
        // review-WS-70-ulang-3 C-1: hanya skala B berubah (resolusi sama) -> cache tak boleh basi
        let dpi144 = [phys[0].clone(), mon("B", 1920, 0, 3840, 2160, 144, false)];
        assert_ne!(
            to_physical(&phys, 2900, 100),
            to_physical(&dpi144, 2900, 100)
        );
    }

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

    /// Tak ada dua persegi logis yang tumpang tindih; id unik.
    fn assert_sound(out: &[MonitorInfo]) {
        for (i, a) in out.iter().enumerate() {
            for b in &out[i + 1..] {
                let (ax, ay) = (i64::from(a.x), i64::from(a.y));
                let (bx, by) = (i64::from(b.x), i64::from(b.y));
                let ox = span_overlap(ax, ax + i64::from(a.w), bx, bx + i64::from(b.w));
                let oy = span_overlap(ay, ay + i64::from(a.h), by, by + i64::from(b.h));
                assert!(ox <= 0 || oy <= 0, "tumpang tindih {a:?} {b:?}");
                assert_ne!(a.id, b.id);
            }
        }
    }

    /// Pasangan yang bersentuhan tepi secara fisik tetap bersentuhan tepi (dan berbagi rentang) secara logis.
    fn assert_edges_kept(phys: &[PhysicalMonitor], out: &[MonitorInfo]) {
        let lr = |m: &MonitorInfo| {
            (
                i64::from(m.x),
                i64::from(m.y),
                i64::from(m.x) + i64::from(m.w),
                i64::from(m.y) + i64::from(m.h),
            )
        };
        for i in 0..phys.len() {
            for j in 0..phys.len() {
                let (p, m) = (pr(&phys[i]), pr(&phys[j]));
                let (lp, lm) = (lr(&out[i]), lr(&out[j]));
                if i != j && p.2 == m.0 && span_overlap(p.1, p.3, m.1, m.3) > 0 {
                    assert_eq!(lp.2, lm.0, "kiri-kanan {} {}", phys[i].id, phys[j].id);
                    assert!(span_overlap(lp.1, lp.3, lm.1, lm.3) > 0);
                }
                if i != j && p.3 == m.1 && span_overlap(p.0, p.2, m.0, m.2) > 0 {
                    assert_eq!(lp.3, lm.1, "atas-bawah {} {}", phys[i].id, phys[j].id);
                    assert!(span_overlap(lp.0, lp.2, lm.0, lm.2) > 0);
                }
            }
        }
    }

    fn check(phys: &[PhysicalMonitor]) -> Vec<MonitorInfo> {
        let out = arrange(phys);
        assert_eq!(
            out.iter().map(|m| &m.id).collect::<Vec<_>>(),
            phys.iter().map(|m| &m.id).collect::<Vec<_>>()
        );
        assert_sound(&out);
        assert_edges_kept(phys, &out);
        out
    }

    // Primer 100% 1920x1080 di (0,0) + 150% (2880x1620) + 200% (3840x2160), tiap-tiap di semua sisi.
    #[test]
    fn mixed_scales_on_every_side_keep_adjacency() {
        let p = mon("P", 0, 0, 1920, 1080, 96, true);
        let sides: [(&str, i32, i32, u32, u32, u32); 6] = [
            ("150-kanan", 1920, 0, 2880, 1620, 144),
            ("200-kanan", 1920, 0, 3840, 2160, 192),
            ("150-kiri", -2880, 0, 2880, 1620, 144),
            ("200-kiri", -3840, 0, 3840, 2160, 192),
            ("150-atas", 0, -1620, 2880, 1620, 144),
            ("200-atas", 0, -2160, 3840, 2160, 192),
        ];
        for (id, x, y, w, h, dpi) in sides {
            let phys = [p.clone(), mon(id, x, y, w, h, dpi, false)];
            let out = check(&phys);
            assert_eq!((out[0].x, out[0].y), (0, 0), "{id}");
            assert_eq!((out[1].w, out[1].h), (1920, 1080), "{id}");
            let want = match id {
                "150-kanan" | "200-kanan" => (1920, 0),
                "150-kiri" | "200-kiri" => (-1920, 0),
                _ => (0, -1080),
            };
            assert_eq!((out[1].x, out[1].y), want, "{id}");
        }
        // bawah
        let out = check(&[p.clone(), mon("200-bawah", 0, 1080, 3840, 2160, 192, false)]);
        assert_eq!((out[1].x, out[1].y), (0, 1080));
        // monitor 200% di sisi kanan dengan tepi atas bergeser: posisi di sepanjang tepi dipertahankan
        let out = check(&[p, mon("R", 1920, 540, 3840, 2160, 192, false)]);
        assert_eq!((out[1].x, out[1].y), (1920, 540));
    }

    #[test]
    fn three_in_a_row_and_primary_origin_not_first() {
        // masukan: 100% primer di tengah dulu, lalu 200% kiri, 150% kanan; urutan keluaran = masukan.
        let phys = [
            mon("M", 0, 0, 1920, 1080, 96, true),
            mon("L", -3840, -500, 3840, 2160, 192, false),
            mon("R", 1920, 0, 2880, 1620, 144, false),
        ];
        let out = check(&phys);
        assert_eq!(
            out.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["M", "L", "R"]
        );
        assert_eq!((out[0].x, out[0].y), (0, 0));
        assert_eq!((out[1].x, out[1].y), (-1920, -250));
        assert_eq!(out[2].x, 1920);
    }

    #[test]
    fn vertical_stack_mixed_scales() {
        let phys = [
            mon("T", 300, -1620, 2880, 1620, 144, false),
            mon("M", 0, 0, 1920, 1080, 96, true),
            mon("B", 0, 1080, 3840, 2160, 192, false),
        ];
        let out = check(&phys);
        assert_eq!((out[1].x, out[1].y), (0, 0));
        assert_eq!((out[0].y, out[2].y), (-1080, 1080));
        // T dan M berbagi tepi mulai x fisik 300 (awal T); jangkar di awal segmen tepi bersama:
        // M.x logis = T.x - 300 (di skala M), sehingga setelah primer dinormalkan T.x = 300.
        assert_eq!(out[0].x, 300);
    }

    #[test]
    fn leftover_overlaps_are_pushed_apart() {
        // monitor cermin (rect fisik sama) dan susunan kincir: tak ada tumpang tindih tersisa.
        assert_sound(&arrange(&[
            mon("A", 0, 0, 1920, 1080, 96, true),
            mon("B", 0, 0, 1920, 1080, 96, false),
        ]));
        assert_sound(&arrange(&[
            mon("A", 0, 0, 2000, 1000, 144, true),
            mon("B", 2000, 0, 1000, 2000, 192, false),
            mon("C", 1000, 2000, 2000, 1000, 96, false),
            mon("D", 0, 1000, 1000, 2000, 120, false),
        ]));
    }

    #[test]
    fn stable_ids_are_trimmed_hashed_and_deduped() {
        let path =
            "\\\\?\\DISPLAY#GSM5B09#5&1a2b3c4d&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(
            stable_device_id(path),
            "DISPLAY#GSM5B09#5&1a2b3c4d&0&UID4352"
        );
        let long = format!("\\\\?\\DISPLAY#{}#{{guid}}", "X".repeat(100));
        let id = stable_device_id(&long);
        assert_eq!(id.len(), tetituts::proto::MAX_MONITOR_ID_BYTES);
        assert_eq!(id, stable_device_id(&long));
        assert_ne!(id, stable_device_id(&long.replace('X', "Y")));
        assert_eq!(stable_device_id("\\\\.\\DISPLAY1"), "\\\\.\\DISPLAY1");
        let mut v = vec![
            mon("S", 0, 0, 1, 1, 96, false),
            mon("S", 0, 0, 1, 1, 96, false),
            mon("S", 0, 0, 1, 1, 96, false),
        ];
        dedupe_ids(&mut v);
        assert_eq!(
            v.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["S", "S~2", "S~3"]
        );
    }

    #[test]
    fn sort_is_primary_first_then_position() {
        let mut v = vec![
            mon("c", 1920, 0, 1, 1, 96, false),
            mon("a", -1920, 0, 1, 1, 96, false),
            mon("p", 0, 0, 1, 1, 96, true),
            mon("b", 0, 1080, 1, 1, 96, false),
        ];
        sort_stable(&mut v);
        assert_eq!(
            v.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["p", "a", "b", "c"]
        );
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
        // R (fisik x 1920..4800 @150%) disusun ulang tepat di kanan M: tanpa tumpang tindih.
        assert_eq!((out[2].x, out[2].y), (1920, 0));
        assert_sound(&out);
        assert_eq!((out[2].w, out[2].h, out[2].scale_milli), (1920, 1080, 1500));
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

    // ---- M-1 (D-11): ketetanggaan pada sumbu sejajar-tepi ----

    fn lr(m: &MonitorInfo) -> (i64, i64, i64, i64) {
        let (x, y) = (i64::from(m.x), i64::from(m.y));
        (x, y, x + i64::from(m.w), y + i64::from(m.h))
    }

    /// Setiap pasangan yang bersentuhan tepi secara fisik: tepi logis bertemu DAN berbagi rentang > 0.
    fn lost_adjacency(phys: &[PhysicalMonitor], out: &[MonitorInfo]) -> usize {
        let mut lost = 0;
        for i in 0..phys.len() {
            for j in 0..phys.len() {
                if i == j {
                    continue;
                }
                let (p, m) = (pr(&phys[i]), pr(&phys[j]));
                let (a, b) = (lr(&out[i]), lr(&out[j]));
                if p.2 == m.0
                    && span_overlap(p.1, p.3, m.1, m.3) > 0
                    && !(a.2 == b.0 && span_overlap(a.1, a.3, b.1, b.3) > 0)
                {
                    lost += 1;
                }
                if p.3 == m.1
                    && span_overlap(p.0, p.2, m.0, m.2) > 0
                    && !(a.3 == b.1 && span_overlap(a.0, a.2, b.0, b.2) > 0)
                {
                    lost += 1;
                }
            }
        }
        lost
    }

    fn overlaps(out: &[MonitorInfo]) -> bool {
        for (i, a) in out.iter().enumerate() {
            for b in &out[i + 1..] {
                let (a, b) = (lr(a), lr(b));
                if span_overlap(a.0, a.2, b.0, b.2) > 0 && span_overlap(a.1, a.3, b.1, b.3) > 0 {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    fn right_aligned_below_and_beside_keep_shared_edge() {
        // (a) 4K 200% di bawah primer, rata kanan (kasus reviewer M-1): ujung kanan rata dipertahankan
        let out = check(&[
            mon("P", 0, 0, 1920, 1080, 96, true),
            mon("B", -1920, 1080, 3840, 2160, 192, false),
        ]);
        assert_eq!(
            (out[1].x, out[1].y, out[1].w, out[1].h),
            (0, 1080, 1920, 1080)
        );
        // (b) 4K 200% di kanan, rata bawah (y=-1080: bawah tetap rata) dan tepi atas lebih tinggi
        // (y=-1500: dijangkar di awal segmen tepi bersama)
        for (y, want_y) in [(-1080, 0), (-1500, -750)] {
            let out = check(&[
                mon("P", 0, 0, 1920, 1080, 96, true),
                mon("R", 1920, y, 3840, 2160, 192, false),
            ]);
            assert_eq!((out[1].x, out[1].y), (1920, want_y), "y={y}");
        }
    }

    #[test]
    fn l_shape_with_portrait_150_and_200_below_never_overlaps() {
        let phys = [
            mon("P", 0, 0, 1920, 1080, 96, true),
            mon("V", -1440, -1480, 1440, 2560, 144, false),
            mon("B", -1000, 1080, 3840, 2160, 192, false),
        ];
        let out = arrange(&phys);
        assert!(!overlaps(&out));
        // Siklus P-V-B berskala campuran: sejak U-1 ketiganya terjaga (terukur 0); batas atas 1 sesuai
        // BATAS JUJUR `arrange` (n >= 3 tidak dijamin).
        assert!(lost_adjacency(&phys, &out) <= 1, "{out:?}");
    }

    /// PRNG xorshift64 sederhana (tanpa crate), seed tetap.
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    const KINDS: [(u32, u32, u32); 8] = [
        (1920, 1080, 96),
        (2560, 1440, 120),
        (2880, 1620, 144),
        (3840, 2160, 192),
        (3840, 2160, 144),
        (1080, 1920, 96),
        (1440, 2560, 144),
        (1366, 768, 96),
    ];

    /// Susunan berbentuk pohon: tiap monitor baru menempel di tepi monitor yang ada (kiri/kanan/
    /// atas/bawah) dengan offset acak sepanjang tepi, tanpa tumpang tindih fisik.
    fn random_layout(rng: &mut Rng, n: usize) -> Option<Vec<PhysicalMonitor>> {
        let (w, h, dpi) = KINDS[rng.below(8) as usize];
        let mut v = vec![mon("m0", 0, 0, w, h, dpi, true)];
        let mut tries = 0;
        while v.len() < n {
            tries += 1;
            if tries > 200 {
                return None;
            }
            let p = v[rng.below(v.len() as u64) as usize].clone();
            let (w, h, dpi) = KINDS[rng.below(8) as usize];
            let (pw, ph) = (p.w as i32, p.h as i32);
            // Segmen tepi bersama >= MIN_SHARED piksel fisik: kontak < 1 piksel logis (mis. 1 px
            // fisik di 200%) tak terwakili di ruang logis bulat, itu bukan cacat susunan.
            const MIN_SHARED: i32 = 8;
            let along_y = p.y - h as i32
                + MIN_SHARED
                + rng.below(u64::from(p.h + h) - 2 * MIN_SHARED as u64 + 1) as i32;
            let along_x = p.x - w as i32
                + MIN_SHARED
                + rng.below(u64::from(p.w + w) - 2 * MIN_SHARED as u64 + 1) as i32;
            let (x, y) = match rng.below(4) {
                0 => (p.x + pw, along_y),
                1 => (p.x - w as i32, along_y),
                2 => (along_x, p.y + ph),
                _ => (along_x, p.y - h as i32),
            };
            let m = mon(&format!("m{}", v.len()), x, y, w, h, dpi, false);
            let (a, b) = (pr(&m), (0..v.len()).map(|k| pr(&v[k])));
            if b.into_iter().any(|b| {
                span_overlap(a.0, a.2, b.0, b.2) > 0 && span_overlap(a.1, a.3, b.1, b.3) > 0
            }) {
                continue;
            }
            v.push(m);
        }
        Some(v)
    }

    /// (kasus, jumlah dengan tumpang tindih, jumlah dengan ketetanggaan hilang)
    /// (kasus, dengan tumpang tindih, dengan ketetanggaan hilang, dengan sisi terbalik)
    fn run_random(n: usize, iters: usize) -> (usize, usize, usize, usize) {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ n as u64);
        let (mut total, mut ovl, mut lost, mut flip) = (0, 0, 0, 0);
        for _ in 0..iters {
            let Some(phys) = random_layout(&mut rng, n) else {
                continue;
            };
            total += 1;
            let out = arrange(&phys);
            ovl += usize::from(overlaps(&out));
            lost += usize::from(lost_adjacency(&phys, &out) > 0);
            flip += usize::from(side_flipped(&phys, &out));
        }
        (total, ovl, lost, flip)
    }

    #[test]
    fn random_two_monitor_layouts_keep_adjacency_and_never_overlap() {
        let (total, ovl, lost, flip) = run_random(2, 20_000);
        eprintln!("n=2 total={total} overlap={ovl} lost_adjacency={lost} flip={flip}");
        assert!(total >= 20_000);
        assert_eq!((ovl, lost, flip), (0, 0, 0));
    }

    #[test]
    fn random_three_and_four_monitor_layouts_never_overlap() {
        // ambang dalam permil (seed tetap); lihat konstanta di bawah
        for (n, max_lost, max_flip) in [
            (3, MAX_LOST_PERMIL_N3, MAX_FLIP_PERMIL_N3),
            (4, MAX_LOST_PERMIL_N4, MAX_FLIP_PERMIL_N4),
        ] {
            let (total, ovl, lost, flip) = run_random(n, 5_000);
            eprintln!("n={n} total={total} overlap={ovl} lost_adjacency={lost} flip={flip}");
            assert_eq!(ovl, 0, "n={n}");
            assert!(
                lost * 1000 <= total * max_lost,
                "n={n} hilang: {lost}/{total}"
            );
            assert!(
                flip * 1000 <= total * max_flip,
                "n={n} terbalik: {flip}/{total}"
            );
        }
    }

    // Terukur (V-1, urutan menurut kontak fisik): hilang n=3 4/5000 (0,08%), n=4 45/5000 (0,9%);
    // sisi terbalik n=3 0, n=4 8/5000 (0,16%). Sebelum V-1: hilang 6,4% / 16,0%; sebelum U-1:
    // 23,7% / 50,5%. Ambang hilang = target review (1% / 2%); ambang terbalik = terukur dibulatkan.
    const MAX_LOST_PERMIL_N3: usize = 10;
    const MAX_LOST_PERMIL_N4: usize = 20;
    const MAX_FLIP_PERMIL_N3: usize = 1;
    const MAX_FLIP_PERMIL_N4: usize = 2;

    /// Panel umum (landscape) untuk susunan meja nyata.
    const DESK: [(u32, u32, u32); 6] = [
        (1920, 1080, 96),
        (2560, 1440, 96),
        (2560, 1440, 120),
        (2880, 1800, 192),
        (3840, 2160, 144),
        (3840, 2160, 192),
    ];

    fn physically_disjoint(v: &[PhysicalMonitor]) -> bool {
        (0..v.len()).all(|i| {
            (i + 1..v.len()).all(|j| {
                let (p, q) = (pr(&v[i]), pr(&v[j]));
                span_overlap(p.0, p.2, q.0, q.2) <= 0 || span_overlap(p.1, p.3, q.1, q.3) <= 0
            })
        })
    }

    /// Pasangan yang bersentuhan secara fisik tidak pernah bertukar sisi secara logis (tetangga
    /// bawah tidak berakhir di atas, tetangga kanan tidak berakhir di kiri), walau ketetanggaan hilang.
    fn assert_no_side_flip(phys: &[PhysicalMonitor], out: &[MonitorInfo]) {
        assert!(
            !side_flipped(phys, out),
            "sisi terbalik {phys:?} -> {out:?}"
        );
    }

    fn side_flipped(phys: &[PhysicalMonitor], out: &[MonitorInfo]) -> bool {
        (0..phys.len()).any(|i| {
            (0..phys.len()).any(|j| {
                let (p, m) = (pr(&phys[i]), pr(&phys[j]));
                let (a, b) = (lr(&out[i]), lr(&out[j]));
                (i != j && p.2 == m.0 && span_overlap(p.1, p.3, m.1, m.3) > 0 && a.2 > b.0)
                    || (i != j && p.3 == m.1 && span_overlap(p.0, p.2, m.0, m.2) > 0 && a.3 > b.1)
            })
        })
    }

    /// (kasus, kasus dengan ketetanggaan hilang); tumpang tindih logis atau sisi terbalik selalu gagal.
    fn tally(name: &str, cases: &[Vec<PhysicalMonitor>]) -> (usize, usize) {
        let mut lost = 0;
        for phys in cases {
            let out = arrange(phys);
            assert!(!overlaps(&out), "{name}: {phys:?} -> {out:?}");
            assert_no_side_flip(phys, &out);
            if lost_adjacency(phys, &out) > 0 {
                if lost < 3 {
                    eprintln!("{name} LOST {phys:?}\n  -> {out:?}");
                }
                lost += 1;
            }
        }
        eprintln!("{name}: total={} lost={lost}", cases.len());
        (cases.len(), lost)
    }

    /// Tiga monitor sebaris A | B | C (B primer, mis. 125%), tiap sambungan rata atas/bawah/tengah.
    #[test]
    fn three_in_a_row_with_scaled_middle_keeps_adjacency() {
        let mut cases = vec![];
        for a in DESK {
            for b in DESK {
                for c in DESK {
                    for al1 in 0..3 {
                        for al2 in 0..3 {
                            let y = |al: i32, h: u32| match al {
                                0 => 0,
                                1 => b.1 as i32 - h as i32,
                                _ => (b.1 as i32 - h as i32) / 2,
                            };
                            cases.push(vec![
                                mon("B", 0, 0, b.0, b.1, b.2, true),
                                mon("A", -(a.0 as i32), y(al1, a.1), a.0, a.1, a.2, false),
                                mon("C", b.0 as i32, y(al2, c.1), c.0, c.1, c.2, false),
                            ]);
                        }
                    }
                }
            }
        }
        assert_eq!(tally("row3", &cases), (1944, 0));
        // kasus konkret review U-1: tengah 125%, C harus menempel di kanan B (x = 2048)
        let out = check(&[
            mon("A", -1920, 0, 1920, 1080, 96, false),
            mon("B", 0, 0, 2560, 1440, 120, true),
            mon("C", 2560, 0, 1920, 1080, 96, false),
        ]);
        assert_eq!((out[0].x, out[1].w, out[2].x), (-1920, 2048, 2048));
    }

    /// Laptop primer dengan dua monitor eksternal di atasnya (masing-masing menutupi setengah laptop).
    #[test]
    fn laptop_below_two_external_monitors_keeps_adjacency() {
        let mut cases = vec![];
        for a in DESK {
            for b in DESK {
                for lap in [
                    (1920u32, 1080u32, 144u32),
                    (2880, 1800, 192),
                    (2560, 1600, 144),
                ] {
                    let half = lap.0 as i32 / 2;
                    cases.push(vec![
                        mon("L", 0, 0, lap.0, lap.1, lap.2, true),
                        mon("A", half - a.0 as i32, -(a.1 as i32), a.0, a.1, a.2, false),
                        mon("B", half, -(b.1 as i32), b.0, b.1, b.2, false),
                    ]);
                }
            }
        }
        assert_eq!(tally("laptop+two-above", &cases), (108, 0));
        // kasus konkret review U-1
        check(&[
            mon("L", 0, 0, 2880, 1800, 192, true),
            mon("A", -480, -1080, 1920, 1080, 96, false),
            mon("B", 1440, -1080, 1920, 1080, 96, false),
        ]);
    }

    /// Laptop primer + monitor tepat di atasnya + monitor di kiri laptop (V-1). Sebelum V-1 monitor
    /// kiri ditempatkan lebih dulu (x terkecil), monitor atas dijangkarkan darinya lewat jalur
    /// cadangan (tidak bersentuhan), dan tepi laptop–monitor atas hilang (69/780 di grid review).
    #[test]
    fn laptop_with_monitor_above_and_one_beside_keeps_adjacency() {
        // kasus konkret review V-1
        let out = check(&[
            mon("L", 0, 0, 2880, 1800, 192, true),
            mon("E", 0, -1440, 2560, 1440, 120, false),
            mon("F", -1920, 720, 1920, 1080, 96, false),
        ]);
        assert_eq!(out[1].y + out[1].h as i32, 0, "{out:?}");
        // grid generator review2b: laptop × monitor atas × monitor kiri × posisi x atas × posisi y kiri
        let laps = [
            (2880u32, 1800u32, 192u32),
            (1920, 1080, 144),
            (2560, 1600, 144),
            (1920, 1200, 120),
        ];
        let ext = [
            (1920u32, 1080u32, 96u32),
            (2560, 1440, 96),
            (2560, 1440, 120),
            (3840, 2160, 144),
            (3840, 2160, 192),
        ];
        let (mut apart, mut touch) = (vec![], vec![]);
        for lap in laps {
            for e in ext {
                for f in ext {
                    for ex in [-(e.0 as i32) / 2, -(e.0 as i32) / 4, 0] {
                        for fy in [0, lap.1 as i32 / 3, lap.1 as i32 - f.1 as i32] {
                            let v = vec![
                                mon("L", 0, 0, lap.0, lap.1, lap.2, true),
                                mon("E", ex, -(e.1 as i32), e.0, e.1, e.2, false),
                                mon("F", -(f.0 as i32), fy, f.0, f.1, f.2, false),
                            ];
                            if !physically_disjoint(&v) {
                                continue;
                            }
                            if touching(&v[1], &v[2]) {
                                touch.push(v);
                            } else {
                                apart.push(v);
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(tally("above+side", &apart), (510, 0));
        // F juga menyentuh E (siklus kontak L–E–F berskala campuran): batas eksplisit. Contoh yang
        // hilang: E 4K 200% di atas F 1080p 100% dan separuh L; secara logis E selebar F, dan
        // penempatan rakus menaruh F rata kiri di bawah E sehingga tak tersisa tepi E untuk L.
        let (mut lost, mut flip) = (0, 0);
        for v in &touch {
            let out = arrange(v);
            assert!(!overlaps(&out), "{v:?} -> {out:?}");
            lost += usize::from(lost_adjacency(v, &out) > 0);
            flip += usize::from(side_flipped(v, &out));
        }
        eprintln!(
            "above+side-touch: total={} lost={lost} flip={flip}",
            touch.len()
        );
        assert_eq!((touch.len(), flip), (270, 0));
        assert!(lost <= MAX_LOST_ABOVE_SIDE_TOUCH, "{lost}");
    }

    /// Terukur 11/270 (seed tidak relevan; grid tetap). Sebelum V-1: seluruh grid 69/780.
    const MAX_LOST_ABOVE_SIDE_TOUCH: usize = 11;

    /// Dua monitor berdampingan (primer kiri) + laptop di bawah kiri/kanan/menyeberang sambungan.
    #[test]
    fn two_monitors_with_laptop_below_keep_adjacency() {
        let mut cases = vec![];
        for a in DESK {
            for b in DESK {
                for lap in [
                    (1920u32, 1080u32, 144u32),
                    (2880, 1800, 192),
                    (2560, 1600, 144),
                    (1366, 768, 96),
                ] {
                    for al in 0..3 {
                        for at in 0..3 {
                            let by = match al {
                                0 => 0,
                                1 => a.1 as i32 - b.1 as i32,
                                _ => (a.1 as i32 - b.1 as i32) / 2,
                            };
                            let (lx, ly) = match at {
                                0 => ((a.0 as i32 - lap.0 as i32) / 2, a.1 as i32),
                                1 => (
                                    a.0 as i32 + (b.0 as i32 - lap.0 as i32) / 2,
                                    by + b.1 as i32,
                                ),
                                _ => (
                                    a.0 as i32 - lap.0 as i32 / 2,
                                    (a.1 as i32).max(by + b.1 as i32),
                                ),
                            };
                            let v = vec![
                                mon("A", 0, 0, a.0, a.1, a.2, true),
                                mon("B", a.0 as i32, by, b.0, b.1, b.2, false),
                                mon("L", lx, ly, lap.0, lap.1, lap.2, false),
                            ];
                            if physically_disjoint(&v) {
                                cases.push(v);
                            }
                        }
                    }
                }
            }
        }
        let (total, lost) = tally("two+laptop-below", &cases);
        assert_eq!(total, 1232);
        assert!(lost <= MAX_LOST_TWO_LAPTOP_BELOW, "{lost}");
    }

    /// Terukur 16/1232, semuanya pola sudut yang sama: laptop tepat di bawah B dan tepi kirinya =
    /// tepi kanan A, sedangkan bawah logis B >= bawah logis A. Menjaga keduanya butuh menggeser B
    /// yang sudah ditempatkan (penempatan rakus tidak mundur); lihat BATAS JUJUR di `arrange`.
    const MAX_LOST_TWO_LAPTOP_BELOW: usize = 16;
}
