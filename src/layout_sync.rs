//! Sinkronisasi tata letak otomatis dan perutean tepi cerdas (*smart routing*).
//!
//! Modul MURNI (tanpa fitur `net`): terkompilasi bersama `layout`/`layout_doc`
//! sehingga dapat diuji deterministik tanpa I/O atau jaringan.

use crate::layout::Side;
use crate::layout_doc::{
    DeviceRef, LayoutDevice, LayoutDoc, LayoutMonitor, LayoutSyncMeta, UnplacedMonitor,
};
use crate::proto::{
    DeviceId, LayoutDeviceWire, LayoutMonitorWire, Message, MonitorInfo, UnplacedMonitorWire,
    MAX_LAYOUT_DEVICES, MAX_LAYOUT_UNPLACED_MONITORS, MAX_MONITORS, MAX_MONITOR_ID_BYTES,
};
use std::collections::{BTreeMap, BTreeSet};

/// Urutan total ketat (*strict total order*) untuk menentukan dokumen tata letak
/// mana yang menang saat sinkronisasi antarperangkat, sehingga konvergensi di N
/// perangkat bebas siklus (*loop-free*).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LayoutRank {
    pub tier: u8,
    pub primary: u64,
    pub secondary: u64,
    pub tertiary: u64,
    pub origin: DeviceId,
}

/// Hitung peringkat dokumen untuk resolver konflik sinkronisasi:
/// - `tier = 3`: tata letak eksplisit pengguna (`revision > 0 && !auto`)
/// - `tier = 2`: tata letak manual lama pada disk sebelum metadata sinkronisasi (`sync: None` atau `revision == 0 && !auto`, dengan `devices` tidak kosong)
/// - `tier = 1`: tata letak otomatis cerdas (`auto == true`, dengan `devices` tidak kosong)
/// - `tier = 0`: kosong / belum ditempatkan
pub fn layout_rank(doc: &LayoutDoc, self_id: DeviceId) -> LayoutRank {
    match &doc.sync {
        Some(m) if m.revision > 0 && !m.auto => LayoutRank {
            tier: 3,
            primary: m.revision,
            secondary: m.updated_at_ms,
            tertiary: doc.devices.len() as u64,
            origin: m.origin,
        },
        Some(m) if m.auto && !doc.devices.is_empty() => LayoutRank {
            tier: 1,
            primary: doc.devices.len() as u64,
            secondary: m.revision,
            tertiary: m.updated_at_ms,
            origin: m.origin,
        },
        Some(m) if m.revision == 0 && !m.auto && !doc.devices.is_empty() => LayoutRank {
            tier: 2,
            primary: doc.devices.len() as u64,
            secondary: 0,
            tertiary: 0,
            origin: m.origin,
        },
        None if !doc.devices.is_empty() => LayoutRank {
            tier: 2,
            primary: doc.devices.len() as u64,
            secondary: 0,
            tertiary: 0,
            origin: self_id,
        },
        _ => LayoutRank {
            tier: 0,
            primary: 0,
            secondary: 0,
            tertiary: 0,
            origin: [0; 32],
        },
    }
}

/// Bandingkan dua `LayoutDoc` secara struktural (mengabaikan metadata `sync`).
pub fn docs_structurally_equal(a: &LayoutDoc, b: &LayoutDoc) -> bool {
    a.devices == b.devices && a.unplaced == b.unplaced && a.unplaced_monitors == b.unplaced_monitors
}

fn clamp_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Terjemahkan `LayoutDoc` lokal (`DeviceRef::SelfDevice`) menjadi pesan kawat
/// `Message::LayoutSync` dengan ID perangkat kanonis dan batas bidang K-2.
pub fn to_wire(doc: &LayoutDoc, self_id: DeviceId) -> Message {
    let (revision, updated_at_ms, origin, auto) = match &doc.sync {
        Some(m) => (m.revision, m.updated_at_ms, m.origin, m.auto),
        None => (0, 0, self_id, false),
    };

    let mut seen_devices = BTreeSet::new();
    let mut devices = Vec::new();
    for ld in &doc.devices {
        if devices.len() >= MAX_LAYOUT_DEVICES {
            break;
        }
        let dev = ld.device.resolve(self_id);
        if !seen_devices.insert(dev) {
            continue;
        }
        let mut seen_mons = BTreeSet::new();
        let mut monitors = Vec::new();
        for lm in &ld.monitors {
            if monitors.len() >= MAX_MONITORS {
                break;
            }
            let id = clamp_utf8(&lm.id, MAX_MONITOR_ID_BYTES);
            if id.is_empty() || !seen_mons.insert(id.clone()) {
                continue;
            }
            monitors.push(LayoutMonitorWire {
                id,
                x: lm.x,
                y: lm.y,
                w: lm.w,
                h: lm.h,
            });
        }
        devices.push(LayoutDeviceWire {
            device: dev,
            x: ld.x,
            y: ld.y,
            monitors,
        });
    }

    let mut seen_unplaced = BTreeSet::new();
    let mut unplaced = Vec::new();
    for &dev in &doc.unplaced {
        if unplaced.len() >= MAX_LAYOUT_DEVICES {
            break;
        }
        if seen_unplaced.insert(dev) {
            unplaced.push(dev);
        }
    }

    let mut seen_um = BTreeSet::new();
    let mut unplaced_monitors = Vec::new();
    for um in &doc.unplaced_monitors {
        if unplaced_monitors.len() >= MAX_LAYOUT_UNPLACED_MONITORS {
            break;
        }
        let dev = um.device.resolve(self_id);
        let id = clamp_utf8(&um.id, MAX_MONITOR_ID_BYTES);
        if id.is_empty() || !seen_um.insert((dev, id.clone())) {
            continue;
        }
        unplaced_monitors.push(UnplacedMonitorWire { device: dev, id });
    }

    Message::LayoutSync {
        revision,
        updated_at_ms,
        origin,
        auto,
        devices,
        unplaced,
        unplaced_monitors,
    }
}

/// Terjemahkan `Message::LayoutSync` dari jaringan menjadi `LayoutDoc` lokal
/// (ID perangkat sendiri dipetakan kembali ke `DeviceRef::SelfDevice`).
pub fn from_wire(msg: &Message, self_id: DeviceId) -> Option<LayoutDoc> {
    let Message::LayoutSync {
        revision,
        updated_at_ms,
        origin,
        auto,
        devices,
        unplaced,
        unplaced_monitors,
    } = msg
    else {
        return None;
    };

    let dref = |dev: DeviceId| {
        if dev == self_id {
            DeviceRef::SelfDevice
        } else {
            DeviceRef::Peer(dev)
        }
    };

    let mut seen_devices = BTreeSet::new();
    let mut out_devices = Vec::with_capacity(devices.len().min(MAX_LAYOUT_DEVICES));
    for d in devices {
        if out_devices.len() >= MAX_LAYOUT_DEVICES {
            break;
        }
        if !seen_devices.insert(d.device) {
            continue;
        }
        let mut seen_mons = BTreeSet::new();
        let mut monitors = Vec::with_capacity(d.monitors.len().min(MAX_MONITORS));
        for m in &d.monitors {
            if monitors.len() >= MAX_MONITORS {
                break;
            }
            if m.id.is_empty() || !seen_mons.insert(m.id.clone()) {
                continue;
            }
            monitors.push(LayoutMonitor {
                id: m.id.clone(),
                x: m.x,
                y: m.y,
                w: m.w,
                h: m.h,
            });
        }
        out_devices.push(LayoutDevice {
            device: dref(d.device),
            x: d.x,
            y: d.y,
            monitors,
        });
    }

    let mut seen_unplaced = BTreeSet::new();
    let mut out_unplaced = Vec::with_capacity(unplaced.len().min(MAX_LAYOUT_DEVICES));
    for &dev in unplaced {
        if out_unplaced.len() >= MAX_LAYOUT_DEVICES {
            break;
        }
        if dev == self_id {
            continue;
        }
        if seen_unplaced.insert(dev) {
            out_unplaced.push(dref(dev).resolve(self_id));
        }
    }

    let mut seen_um = BTreeSet::new();
    let mut out_um = Vec::with_capacity(unplaced_monitors.len().min(MAX_LAYOUT_UNPLACED_MONITORS));
    for um in unplaced_monitors {
        if out_um.len() >= MAX_LAYOUT_UNPLACED_MONITORS {
            break;
        }
        if um.id.is_empty() || !seen_um.insert((um.device, um.id.clone())) {
            continue;
        }
        out_um.push(UnplacedMonitor {
            device: dref(um.device),
            id: um.id.clone(),
        });
    }

    let sync = if *revision == 0 && !*auto && *updated_at_ms == 0 && out_devices.is_empty() {
        None
    } else {
        Some(LayoutSyncMeta {
            revision: *revision,
            updated_at_ms: *updated_at_ms,
            origin: *origin,
            auto: *auto,
        })
    };

    Some(LayoutDoc {
        version: Default::default(),
        devices: out_devices,
        unplaced: out_unplaced,
        unplaced_monitors: out_um,
        sync,
    })
}

// ------------------------------------------------------------------ geometri & smart routing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BBox {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl BBox {
    fn width(self) -> i64 {
        self.right - self.left
    }

    fn height(self) -> i64 {
        self.bottom - self.top
    }

    fn translated(self, dx: i64, dy: i64) -> Self {
        BBox {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }

    fn intersects(self, other: BBox) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

fn valid_stored_monitors(monitors: &[LayoutMonitor]) -> Vec<LayoutMonitor> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for m in monitors {
        if !m.id.is_empty() && m.w > 0 && m.h > 0 && seen.insert(m.id.clone()) {
            out.push(m.clone());
        }
    }
    out
}

fn normalize_detected_monitors(raw: &[MonitorInfo]) -> Vec<LayoutMonitor> {
    let mut seen = BTreeSet::new();
    let mut valid = Vec::new();
    for m in raw {
        if !m.id.is_empty() && m.w > 0 && m.h > 0 && seen.insert(m.id.clone()) {
            valid.push(m);
        }
    }
    if valid.is_empty() {
        return Vec::new();
    }
    let min_x = valid.iter().map(|m| i64::from(m.x)).min().unwrap_or(0);
    let min_y = valid.iter().map(|m| i64::from(m.y)).min().unwrap_or(0);
    valid
        .into_iter()
        .map(|m| LayoutMonitor {
            id: m.id.clone(),
            x: (i64::from(m.x) - min_x).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y: (i64::from(m.y) - min_y).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            w: m.w,
            h: m.h,
        })
        .collect()
}

fn relative_bbox(monitors: &[LayoutMonitor]) -> Option<BBox> {
    let mut left = i64::MAX;
    let mut top = i64::MAX;
    let mut right = i64::MIN;
    let mut bottom = i64::MIN;
    let mut any = false;
    for m in monitors {
        if m.w == 0 || m.h == 0 || m.id.is_empty() {
            continue;
        }
        any = true;
        let x0 = i64::from(m.x);
        let y0 = i64::from(m.y);
        let x1 = x0 + i64::from(m.w);
        let y1 = y0 + i64::from(m.h);
        left = left.min(x0);
        top = top.min(y0);
        right = right.max(x1);
        bottom = bottom.max(y1);
    }
    any.then_some(BBox {
        left,
        top,
        right,
        bottom,
    })
}

fn global_monitor_rects(dx: i32, dy: i32, monitors: &[LayoutMonitor]) -> Vec<BBox> {
    monitors
        .iter()
        .filter(|m| m.w > 0 && m.h > 0 && !m.id.is_empty())
        .map(|m| {
            let x0 = i64::from(dx) + i64::from(m.x);
            let y0 = i64::from(dy) + i64::from(m.y);
            BBox {
                left: x0,
                top: y0,
                right: x0 + i64::from(m.w),
                bottom: y0 + i64::from(m.h),
            }
        })
        .collect()
}

fn device_rects_intersect(a: &[BBox], b: &[BBox]) -> bool {
    a.iter().any(|ra| b.iter().any(|rb| ra.intersects(*rb)))
}

/// Apakah daftar monitor tersimpan memiliki susunan relatif yang sama persis
/// dengan `live` (hingga translasi seragam tunggal)?
fn monitors_match_live(stored: &[LayoutMonitor], live: &[LayoutMonitor]) -> bool {
    if stored.len() != live.len() {
        return false;
    }
    let Some(s_bbox) = relative_bbox(stored) else {
        return live.is_empty();
    };
    let Some(l_bbox) = relative_bbox(live) else {
        return false;
    };
    let mut s_norm: Vec<(&str, i64, i64, u32, u32)> = stored
        .iter()
        .map(|m| {
            (
                m.id.as_str(),
                i64::from(m.x) - s_bbox.left,
                i64::from(m.y) - s_bbox.top,
                m.w,
                m.h,
            )
        })
        .collect();
    let mut l_norm: Vec<(&str, i64, i64, u32, u32)> = live
        .iter()
        .map(|m| {
            (
                m.id.as_str(),
                i64::from(m.x) - l_bbox.left,
                i64::from(m.y) - l_bbox.top,
                m.w,
                m.h,
            )
        })
        .collect();
    s_norm.sort_unstable();
    l_norm.sort_unstable();
    s_norm == l_norm
}

#[derive(Clone, Copy, Debug)]
struct Relation {
    side: Side,
    touched: bool,
    old_overlap: i64,
    gap: i64,
    dist2: i128,
}

fn shared_len(a0: i64, a1: i64, b0: i64, b1: i64) -> i64 {
    (a1.min(b1) - a0.max(b0)).max(0)
}

fn infer_relation(u: BBox, v: BBox, touched_side: Option<Side>) -> Relation {
    let h_overlap = shared_len(u.left, u.right, v.left, v.right);
    let v_overlap = shared_len(u.top, u.bottom, v.top, v.bottom);

    let side = if let Some(s) = touched_side {
        s
    } else if v.left >= u.right {
        Side::Right
    } else if v.right <= u.left {
        Side::Left
    } else if v.top >= u.bottom {
        Side::Bottom
    } else if v.bottom <= u.top {
        Side::Top
    } else {
        // Sebelumnya bertumpuk: pilih sumbu dengan pemisahan pusat lebih besar.
        let dx = (v.left + v.right) - (u.left + u.right);
        let dy = (v.top + v.bottom) - (u.top + u.bottom);
        if dx.abs() >= dy.abs() {
            if dx >= 0 {
                Side::Right
            } else {
                Side::Left
            }
        } else if dy >= 0 {
            Side::Bottom
        } else {
            Side::Top
        }
    };

    let (old_overlap, gap) = match side {
        Side::Right => (v_overlap, (v.left - u.right).max(0)),
        Side::Left => (v_overlap, (u.left - v.right).max(0)),
        Side::Bottom => (h_overlap, (v.top - u.bottom).max(0)),
        Side::Top => (h_overlap, (u.top - v.bottom).max(0)),
    };

    let gx = if v.left > u.right {
        v.left - u.right
    } else if u.left > v.right {
        u.left - v.right
    } else {
        0
    };
    let gy = if v.top > u.bottom {
        v.top - u.bottom
    } else if u.top > v.bottom {
        u.top - v.bottom
    } else {
        0
    };
    let dist2 = i128::from(gx) * i128::from(gx) + i128::from(gy) * i128::from(gy);

    Relation {
        side,
        touched: touched_side.is_some(),
        old_overlap,
        gap,
        dist2,
    }
}

/// Tepi yang bersentuhan per pasangan perangkat: sisi beserta id monitor sumber
/// dan tujuan yang saling menempel.
fn intended_touched_edges(
    doc: &LayoutDoc,
    self_id: DeviceId,
) -> BTreeMap<(DeviceId, DeviceId), (Side, String, String)> {
    let all_online: BTreeSet<DeviceId> = doc
        .devices
        .iter()
        .map(|d| d.device.resolve(self_id))
        .collect();
    let (geom, _) = doc.to_geometry(self_id, &all_online, &BTreeMap::new());
    let mut map = BTreeMap::new();
    for edge in geom.routes() {
        let Ok(src) = crate::layout_doc::hexid::decode::<32>(&edge.source().device) else {
            continue;
        };
        let Ok(dst) = crate::layout_doc::hexid::decode::<32>(&edge.destination().device) else {
            continue;
        };
        map.entry((src, dst)).or_insert_with(|| {
            (
                edge.side(),
                edge.source().monitor.clone(),
                edge.destination().monitor.clone(),
            )
        });
    }
    map
}

/// Indeks monitor jangkar pada `side`, urut prioritas: monitor `touched_id`
/// bila masih ada, lalu monitor terluar pada sisi itu yang paling dekat dengan
/// rentang tangensial `near`.
fn anchor_order(
    monitors: &[LayoutMonitor],
    rects: &[BBox],
    touched_id: Option<&str>,
    side: Side,
    near: (i64, i64),
) -> Vec<usize> {
    let mut order: Vec<usize> = touched_id
        .and_then(|id| monitors.iter().position(|m| m.id == id))
        .into_iter()
        .collect();
    let outermost = (0..rects.len()).min_by_key(|&i| {
        let r = rects[i];
        let (outer, t0, t1) = match side {
            Side::Right => (-r.right, r.top, r.bottom),
            Side::Left => (r.left, r.top, r.bottom),
            Side::Bottom => (-r.bottom, r.left, r.right),
            Side::Top => (r.top, r.left, r.right),
        };
        (outer, (near.0 - t1).max(t0 - near.1).max(0))
    });
    if let Some(i) = outermost.filter(|i| !order.contains(i)) {
        order.push(i);
    }
    order
}

fn flush_primary_coord(parent: BBox, child: BBox, side: Side, gap: i64) -> i64 {
    match side {
        Side::Right => parent.right + gap,
        Side::Left => parent.left - gap - child.width(),
        Side::Bottom => parent.bottom + gap,
        Side::Top => parent.top - gap - child.height(),
    }
}

/// Pastikan tepi tangensial cukup tumpang tindih saat `must_touch == true`.
fn clamp_tangential(desired: i64, p_start: i64, p_end: i64, c_len: i64, min_overlap: i64) -> i64 {
    let p_len = p_end - p_start;
    let target_overlap = min_overlap.min(p_len).min(c_len).max(1);
    let lo = p_start - (c_len - target_overlap);
    let hi = p_end - target_overlap;
    if lo <= hi {
        desired.clamp(lo, hi)
    } else {
        p_start + (p_len - c_len) / 2
    }
}

fn place_device_rect(
    dev_monitors: &[LayoutMonitor],
    rel_bbox: BBox,
    gx: i64,
    gy: i64,
) -> (i32, i32, BBox, Vec<BBox>) {
    let ox = (gx - rel_bbox.left).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let oy = (gy - rel_bbox.top).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let g_bbox = BBox {
        left: i64::from(ox) + rel_bbox.left,
        top: i64::from(oy) + rel_bbox.top,
        right: i64::from(ox) + rel_bbox.right,
        bottom: i64::from(oy) + rel_bbox.bottom,
    };
    let rects = global_monitor_rects(ox, oy, dev_monitors);
    (ox, oy, g_bbox, rects)
}

fn has_collision(candidate_rects: &[BBox], placed: &[(DeviceId, BBox, Vec<BBox>)]) -> bool {
    placed
        .iter()
        .any(|(_, _, rects)| device_rects_intersect(candidate_rects, rects))
}

/// Tempatkan `child` menempel ke `parent` pada `side` (atau geser keluar tanpa
/// tumpang tindih dengan perangkat yang sudah ada).
#[allow(clippy::too_many_arguments)]
fn place_relative_to(
    parent_bbox: BBox,
    child_monitors: &[LayoutMonitor],
    child_rel: BBox,
    side: Side,
    desired_tan: i64,
    gap: i64,
    must_touch: bool,
    min_overlap: i64,
    placed: &[(DeviceId, BBox, Vec<BBox>)],
) -> (i32, i32, BBox, Vec<BBox>) {
    let horizontal = matches!(side, Side::Left | Side::Right);
    let (p_tan0, p_tan1, c_tan_len) = if horizontal {
        (parent_bbox.top, parent_bbox.bottom, child_rel.height())
    } else {
        (parent_bbox.left, parent_bbox.right, child_rel.width())
    };

    let tan_start = if must_touch {
        clamp_tangential(desired_tan, p_tan0, p_tan1, c_tan_len, min_overlap)
    } else {
        desired_tan
    };

    let primary_base = flush_primary_coord(parent_bbox, child_rel, side, gap);

    // Kumpulan kandidat koordinat tangensial sepanjang tepi `parent` bila posisi
    // awal bentrok dengan perangkat lain.
    let mut tan_candidates = vec![
        tan_start,
        p_tan0 + (p_tan1 - p_tan0 - c_tan_len) / 2,
        p_tan0,
        p_tan1 - c_tan_len,
    ];
    for (_, pb, _) in placed {
        if horizontal {
            tan_candidates.push(pb.top - c_tan_len);
            tan_candidates.push(pb.bottom);
        } else {
            tan_candidates.push(pb.left - c_tan_len);
            tan_candidates.push(pb.right);
        }
    }

    for tan in &tan_candidates {
        let (gx, gy) = if horizontal {
            (primary_base, *tan)
        } else {
            (*tan, primary_base)
        };
        let cand = place_device_rect(child_monitors, child_rel, gx, gy);
        if !has_collision(&cand.3, placed) {
            return cand;
        }
    }

    // Jika tetap bentrok saat menempel di jarak `gap`, dorong keluar searah `side`
    // melewati penghalang terjauh sambil mempertahankan koordinat tangensial terbaik.
    let mut cur_gap = gap;
    for _ in 0..placed.len().saturating_add(2) {
        let primary = flush_primary_coord(parent_bbox, child_rel, side, cur_gap);
        let (gx, gy) = if horizontal {
            (primary, tan_start)
        } else {
            (tan_start, primary)
        };
        let cand = place_device_rect(child_monitors, child_rel, gx, gy);
        if !has_collision(&cand.3, placed) {
            return cand;
        }
        let next_gap = match side {
            Side::Right => placed
                .iter()
                .filter(|(_, pb, rects)| {
                    device_rects_intersect(&cand.3, rects) || pb.right > cand.2.left
                })
                .map(|(_, pb, _)| pb.right - parent_bbox.right)
                .filter(|g| *g > cur_gap)
                .min(),
            Side::Left => placed
                .iter()
                .filter(|(_, pb, rects)| {
                    device_rects_intersect(&cand.3, rects) || pb.left < cand.2.right
                })
                .map(|(_, pb, _)| parent_bbox.left - pb.left)
                .filter(|g| *g > cur_gap)
                .min(),
            Side::Bottom => placed
                .iter()
                .filter(|(_, pb, rects)| {
                    device_rects_intersect(&cand.3, rects) || pb.bottom > cand.2.top
                })
                .map(|(_, pb, _)| pb.bottom - parent_bbox.bottom)
                .filter(|g| *g > cur_gap)
                .min(),
            Side::Top => placed
                .iter()
                .filter(|(_, pb, rects)| {
                    device_rects_intersect(&cand.3, rects) || pb.top < cand.2.bottom
                })
                .map(|(_, pb, _)| parent_bbox.top - pb.top)
                .filter(|g| *g > cur_gap)
                .min(),
        };
        match next_gap {
            Some(g) => cur_gap = g,
            None => break,
        }
    }

    // Pengaman akhir: tempel di kanan seluruh monitor terpasang.
    let max_right = placed.iter().map(|(_, pb, _)| pb.right).max().unwrap_or(0);
    place_device_rect(child_monitors, child_rel, max_right, 0)
}

#[derive(Clone)]
struct DevSpec {
    id: DeviceId,
    monitors: Vec<LayoutMonitor>,
    rel_bbox: BBox,
    old_pos: Option<(i32, i32)>,
    old_bbox: Option<BBox>,
    online: bool,
}

fn build_specs(
    doc: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
) -> (Vec<DevSpec>, BTreeSet<DeviceId>, bool) {
    let is_up = |dev: DeviceId| dev == self_id || online.contains(&dev);
    let mut specs = Vec::new();
    let mut seen = BTreeSet::new();
    let mut changed_devs = BTreeSet::new();
    let mut any_new_online = false;

    for ld in &doc.devices {
        let dev = ld.device.resolve(self_id);
        if !seen.insert(dev) {
            continue;
        }
        let up = is_up(dev);
        let stored_valid = valid_stored_monitors(&ld.monitors);
        let old_rel = relative_bbox(&stored_valid);
        let old_bbox = old_rel.map(|rb| rb.translated(i64::from(ld.x), i64::from(ld.y)));

        let live = if up {
            detected
                .get(&dev)
                .map(|raw| {
                    let mut mons = normalize_detected_monitors(raw);
                    mons.retain(|m| {
                        stored_valid.iter().any(|s| s.id == m.id)
                            || !doc
                                .unplaced_monitors
                                .iter()
                                .any(|um| um.device.resolve(self_id) == dev && um.id == m.id)
                    });
                    mons
                })
                .filter(|v| !v.is_empty())
        } else {
            None
        };

        let monitors = match live {
            Some(live_mons) => {
                if !monitors_match_live(&stored_valid, &live_mons) {
                    changed_devs.insert(dev);
                }
                live_mons
            }
            None => stored_valid,
        };

        if let Some(rel_bbox) = relative_bbox(&monitors) {
            specs.push(DevSpec {
                id: dev,
                monitors,
                rel_bbox,
                old_pos: Some((ld.x, ld.y)),
                old_bbox,
                online: up,
            });
        }
    }

    let unplaced_set: BTreeSet<DeviceId> = doc.unplaced.iter().copied().collect();
    let mut online_candidates: BTreeSet<DeviceId> = online.iter().copied().collect();
    online_candidates.insert(self_id);

    for dev in online_candidates {
        if seen.contains(&dev) || unplaced_set.contains(&dev) {
            continue;
        }
        let Some(raw) = detected.get(&dev) else {
            continue;
        };
        let live = normalize_detected_monitors(raw);
        let Some(rel_bbox) = relative_bbox(&live) else {
            continue;
        };
        seen.insert(dev);
        any_new_online = true;
        specs.push(DevSpec {
            id: dev,
            monitors: live,
            rel_bbox,
            old_pos: None,
            old_bbox: None,
            online: true,
        });
    }

    (specs, changed_devs, any_new_online)
}

fn is_already_clean(
    doc: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
    specs: &[DevSpec],
    changed_devs: &BTreeSet<DeviceId>,
    any_new_online: bool,
) -> bool {
    if any_new_online || !changed_devs.is_empty() {
        return false;
    }
    let mut seen = BTreeSet::new();
    for ld in &doc.devices {
        if !seen.insert(ld.device.resolve(self_id)) {
            return false;
        }
    }
    let (geom, conflicts) = doc.to_geometry(self_id, online, detected);
    if !conflicts.is_empty() {
        return false;
    }
    let online_placed = specs.iter().filter(|s| s.online).count();
    if online_placed >= 2 && geom.routes().is_empty() && doc.sync.as_ref().is_some_and(|s| s.auto) {
        return false;
    }
    true
}

/// Sembuhkan dan susun tata letak secara otomatis agar tidak ada benturan,
/// perangkat daring yang baru terdeteksi langsung tersambung, dan perubahan
/// monitor tetap menjaga koneksi tepi (*smart routing*).
///
/// Mengembalikan `None` bila dokumen sudah bersih dan tidak perlu diubah.
pub fn smart_reconcile(
    doc: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
) -> Option<LayoutDoc> {
    let (specs, changed_devs, any_new_online) = build_specs(doc, self_id, online, detected);
    if specs.is_empty() {
        return None;
    }
    if is_already_clean(
        doc,
        self_id,
        online,
        detected,
        &specs,
        &changed_devs,
        any_new_online,
    ) {
        return None;
    }

    let touched_edges = intended_touched_edges(doc, self_id);
    let dref = |dev: DeviceId| {
        if dev == self_id {
            DeviceRef::SelfDevice
        } else {
            DeviceRef::Peer(dev)
        }
    };

    let spec_map: BTreeMap<DeviceId, &DevSpec> = specs.iter().map(|s| (s.id, s)).collect();
    let existing_online: Vec<DeviceId> = specs
        .iter()
        .filter(|s| s.online && s.old_bbox.is_some())
        .map(|s| s.id)
        .collect();
    let mut new_online: Vec<DeviceId> = specs
        .iter()
        .filter(|s| s.online && s.old_bbox.is_none())
        .map(|s| s.id)
        .collect();
    // Urutan deterministik untuk perangkat baru: `self_id` lebih dulu, lalu id terkecil.
    new_online.sort_by_key(|&id| (id != self_id, id));

    let offline_existing: Vec<DeviceId> = specs
        .iter()
        .filter(|s| !s.online && s.old_bbox.is_some())
        .map(|s| s.id)
        .collect();

    let mut placed: Vec<(DeviceId, BBox, Vec<BBox>)> = Vec::new();
    let mut placed_coords: BTreeMap<DeviceId, (i32, i32)> = BTreeMap::new();

    if !existing_online.is_empty() {
        let root_id = existing_online[0];
        let root = spec_map[&root_id];
        let root_old = root.old_bbox.expect("existing_online has old_bbox");
        let (ox, oy, g_bbox, rects) =
            place_device_rect(&root.monitors, root.rel_bbox, root_old.left, root_old.top);
        placed.push((root_id, g_bbox, rects));
        placed_coords.insert(root_id, (ox, oy));

        let mut remaining: Vec<DeviceId> = existing_online[1..].to_vec();
        while !remaining.is_empty() {
            let mut best: Option<(usize, DeviceId, Relation)> = None;
            for (idx, &child_id) in remaining.iter().enumerate() {
                let child_old = spec_map[&child_id].old_bbox.expect("old_bbox");
                for &(parent_id, _, _) in &placed {
                    let parent_old = spec_map[&parent_id].old_bbox.expect("old_bbox");
                    let t_side = touched_edges.get(&(parent_id, child_id)).map(|t| t.0);
                    let rel = infer_relation(parent_old, child_old, t_side);
                    let replace = match best {
                        None => true,
                        Some((_, _, b_rel)) => {
                            (!b_rel.touched && rel.touched)
                                || (b_rel.touched == rel.touched && rel.dist2 < b_rel.dist2)
                        }
                    };
                    if replace {
                        best = Some((idx, parent_id, rel));
                    }
                }
            }
            let (idx, parent_id, rel) = best.expect("at least one placed");
            let child_id = remaining.remove(idx);
            let parent_old = spec_map[&parent_id].old_bbox.expect("old_bbox");
            let child_old = spec_map[&child_id].old_bbox.expect("old_bbox");
            let (parent_cur, parent_rects) = placed
                .iter()
                .find(|(id, _, _)| *id == parent_id)
                .map(|(_, b, rects)| (*b, rects.clone()))
                .expect("parent placed");
            let child = spec_map[&child_id];

            let desired_tan = if matches!(rel.side, Side::Left | Side::Right) {
                parent_cur.top + (child_old.top - parent_old.top)
            } else {
                parent_cur.left + (child_old.left - parent_old.left)
            };
            let either_changed =
                changed_devs.contains(&parent_id) || changed_devs.contains(&child_id);
            let old_overlap_broken =
                parent_old.intersects(child_old) && !parent_cur.intersects(child_old);
            let must_touch = rel.touched || either_changed || old_overlap_broken;
            let gap = if must_touch { 0 } else { rel.gap };
            let min_overlap = if rel.old_overlap > 0 {
                rel.old_overlap
            } else {
                1
            };

            // Tempel ke MONITOR induk (bukan kotak pembatas perangkat) supaya tepi
            // bersama tetap ada saat susunan monitor tidak lagi persegi: coba dulu
            // pasangan monitor jangkar, dan hanya terima hasil yang benar-benar
            // menyentuh induk tanpa tumpang tindih.
            let horizontal = matches!(rel.side, Side::Left | Side::Right);
            let tan = |b: BBox| {
                if horizontal {
                    (b.top, b.bottom)
                } else {
                    (b.left, b.right)
                }
            };
            let mut anchored = None;
            if must_touch {
                let touched = touched_edges.get(&(parent_id, child_id));
                let child_rel_rects = global_monitor_rects(0, 0, &child.monitors);
                let (c_tan0, c_tan1) = tan(child_old);
                let child_side = match rel.side {
                    Side::Left => Side::Right,
                    Side::Right => Side::Left,
                    Side::Top => Side::Bottom,
                    Side::Bottom => Side::Top,
                };
                let p_order = anchor_order(
                    &spec_map[&parent_id].monitors,
                    &parent_rects,
                    touched.map(|t| t.1.as_str()),
                    rel.side,
                    (desired_tan, desired_tan + (c_tan1 - c_tan0)),
                );
                let (p_tan0, p_tan1) = tan(parent_old);
                let rel_tan0 = tan(child.rel_bbox).0;
                let c_order = anchor_order(
                    &child.monitors,
                    &child_rel_rects,
                    touched.map(|t| t.2.as_str()),
                    child_side,
                    (rel_tan0 + p_tan0 - c_tan0, rel_tan0 + p_tan1 - c_tan0),
                );
                // Posisi global lama sebuah monitor menurut dokumen.
                let old_rect = |dev: DeviceId, id: &str| {
                    let ld = doc
                        .devices
                        .iter()
                        .find(|d| d.device.resolve(self_id) == dev)?;
                    let m = ld.monitors.iter().find(|m| m.id == id)?;
                    global_monitor_rects(ld.x, ld.y, std::slice::from_ref(m)).pop()
                };
                let parent_mons = &spec_map[&parent_id].monitors;
                // Menempel pada sisi yang SAMA; sentuhan di sisi lain berarti anak
                // tergeser melewati induk dan pindah sisi.
                let flush = |c: BBox, p: BBox| match rel.side {
                    Side::Right => {
                        p.right == c.left && shared_len(p.top, p.bottom, c.top, c.bottom) > 0
                    }
                    Side::Left => {
                        p.left == c.right && shared_len(p.top, p.bottom, c.top, c.bottom) > 0
                    }
                    Side::Bottom => {
                        p.bottom == c.top && shared_len(p.left, p.right, c.left, c.right) > 0
                    }
                    Side::Top => {
                        p.top == c.bottom && shared_len(p.left, p.right, c.left, c.right) > 0
                    }
                };
                'anchors: for &pi in &p_order {
                    for &ci in &c_order {
                        // Monitor yang dulu bersentuhan sudah dicabut: posisi lamanya
                        // tetap menjadi acuan offset, bukan monitor pengganti yang tidak
                        // pernah berbagi tepi.
                        let p_old = touched
                            .filter(|t| !parent_mons.iter().any(|m| m.id == t.1))
                            .and_then(|t| old_rect(parent_id, &t.1))
                            .or_else(|| old_rect(parent_id, &parent_mons[pi].id))
                            .unwrap_or(parent_old);
                        let c_old = touched
                            .filter(|t| !child.monitors.iter().any(|m| m.id == t.2))
                            .and_then(|t| old_rect(child_id, &t.2))
                            .or_else(|| old_rect(child_id, &child.monitors[ci].id))
                            .unwrap_or(child_old);
                        let (po0, po1) = tan(p_old);
                        let (co0, co1) = tan(c_old);
                        let cand = place_relative_to(
                            parent_rects[pi],
                            &child.monitors,
                            child_rel_rects[ci],
                            rel.side,
                            tan(parent_rects[pi]).0 + (co0 - po0),
                            0,
                            true,
                            shared_len(po0, po1, co0, co1).max(1),
                            &placed,
                        );
                        if !has_collision(&cand.3, &placed)
                            && cand
                                .3
                                .iter()
                                .any(|c| parent_rects.iter().any(|p| flush(*c, *p)))
                        {
                            anchored = Some(cand);
                            break 'anchors;
                        }
                    }
                }
            }
            // Jaring pengaman: perilaku lama, menempel ke kotak pembatas induk.
            let (cx, cy, _, c_rects) = anchored.unwrap_or_else(|| {
                place_relative_to(
                    parent_cur,
                    &child.monitors,
                    child.rel_bbox,
                    rel.side,
                    desired_tan,
                    gap,
                    must_touch,
                    min_overlap,
                    &placed,
                )
            });
            let c_bbox = child.rel_bbox.translated(i64::from(cx), i64::from(cy));
            placed.push((child_id, c_bbox, c_rects));
            placed_coords.insert(child_id, (cx, cy));
        }
    }

    // Tempatkan perangkat daring baru di sisi kanan perangkat paling kanan yang sudah terpasang.
    for dev_id in new_online {
        let spec = spec_map[&dev_id];
        if placed.is_empty() {
            let (ox, oy, g_bbox, rects) = place_device_rect(&spec.monitors, spec.rel_bbox, 0, 0);
            placed.push((dev_id, g_bbox, rects));
            placed_coords.insert(dev_id, (ox, oy));
        } else {
            let anchor = *placed
                .iter()
                .max_by_key(|(_, b, _)| b.right)
                .map(|(_, b, _)| b)
                .expect("non-empty placed");
            let desired_top = anchor.top + (anchor.height() - spec.rel_bbox.height()) / 2;
            let (ox, oy, g_bbox, rects) = place_relative_to(
                anchor,
                &spec.monitors,
                spec.rel_bbox,
                Side::Right,
                desired_top,
                0,
                true,
                spec.rel_bbox.height(),
                &placed,
            );
            placed.push((dev_id, g_bbox, rects));
            placed_coords.insert(dev_id, (ox, oy));
        }
    }

    // Pertahankan perangkat luring pada posisinya, kecuali bentrok dengan layar daring yang membesar.
    for dev_id in offline_existing {
        let spec = spec_map[&dev_id];
        let (old_x, old_y) = spec.old_pos.expect("old_pos");
        let old_bbox = spec.old_bbox.expect("old_bbox");
        let cand = place_device_rect(&spec.monitors, spec.rel_bbox, old_bbox.left, old_bbox.top);
        if !has_collision(&cand.3, &placed) {
            let _ = (old_x, old_y);
            placed.push((dev_id, cand.2, cand.3));
            placed_coords.insert(dev_id, (cand.0, cand.1));
        } else if let Some((_, parent_cur, parent_id)) = placed
            .iter()
            .filter_map(|(pid, pb, _)| {
                let p_old = spec_map[pid].old_bbox?;
                let t_side = touched_edges.get(&(*pid, dev_id)).map(|t| t.0);
                let rel = infer_relation(p_old, old_bbox, t_side);
                Some(((!rel.touched, rel.dist2), *pb, *pid))
            })
            .min_by_key(|(k, _, _)| *k)
            .map(|(_, pb, pid)| (pid, pb, pid))
        {
            let p_old = spec_map[&parent_id].old_bbox.expect("old_bbox");
            let t_side = touched_edges.get(&(parent_id, dev_id)).map(|t| t.0);
            let rel = infer_relation(p_old, old_bbox, t_side);
            let desired_tan = if matches!(rel.side, Side::Left | Side::Right) {
                parent_cur.top + (old_bbox.top - p_old.top)
            } else {
                parent_cur.left + (old_bbox.left - p_old.left)
            };
            let (cx, cy, c_bbox, c_rects) = place_relative_to(
                parent_cur,
                &spec.monitors,
                spec.rel_bbox,
                rel.side,
                desired_tan,
                0,
                rel.touched,
                rel.old_overlap.max(1),
                &placed,
            );
            placed.push((dev_id, c_bbox, c_rects));
            placed_coords.insert(dev_id, (cx, cy));
        } else {
            let max_right = placed.iter().map(|(_, pb, _)| pb.right).max().unwrap_or(0);
            let fallback = place_device_rect(&spec.monitors, spec.rel_bbox, max_right, 0);
            placed.push((dev_id, fallback.2, fallback.3));
            placed_coords.insert(dev_id, (fallback.0, fallback.1));
        }
    }

    let mut out_devices = Vec::with_capacity(specs.len());
    let mut placed_set = BTreeSet::new();
    let mut placed_monitors_set = BTreeSet::new();
    for spec in &specs {
        let Some(&(x, y)) = placed_coords.get(&spec.id) else {
            continue;
        };
        placed_set.insert(spec.id);
        for m in &spec.monitors {
            placed_monitors_set.insert((spec.id, m.id.clone()));
        }
        out_devices.push(LayoutDevice {
            device: dref(spec.id),
            x,
            y,
            monitors: spec.monitors.clone(),
        });
    }

    let out_unplaced: Vec<DeviceId> = doc
        .unplaced
        .iter()
        .copied()
        .filter(|d| !placed_set.contains(d))
        .collect();

    let out_unplaced_monitors: Vec<UnplacedMonitor> = doc
        .unplaced_monitors
        .iter()
        .filter(|um| {
            let dev = um.device.resolve(self_id);
            if placed_monitors_set.contains(&(dev, um.id.clone())) {
                return false;
            }
            let is_up = dev == self_id || online.contains(&dev);
            if !is_up {
                return true;
            }
            detected
                .get(&dev)
                .is_none_or(|mons| mons.iter().any(|m| m.id == um.id))
        })
        .cloned()
        .collect();

    let result = LayoutDoc {
        version: doc.version,
        devices: out_devices,
        unplaced: out_unplaced,
        unplaced_monitors: out_unplaced_monitors,
        sync: doc.sync.clone(),
    };

    if docs_structurally_equal(doc, &result) {
        None
    } else {
        Some(result)
    }
}

/// Gabungkan tata letak masuk (`incoming`) dengan topologi lokal ketika `incoming`
/// berasal dari rekan pada topologi bintang/rantai yang tidak mengenal sebagian
/// perangkat lokal (misalnya `self_id` atau peer ketiga yang terhubung ke kita).
pub fn smart_merge_incoming(
    local: &LayoutDoc,
    incoming: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
) -> LayoutDoc {
    let mut merged = incoming.clone();
    let is_up = |dev: DeviceId| dev == self_id || online.contains(&dev);

    let in_devices: BTreeSet<DeviceId> = merged
        .devices
        .iter()
        .map(|d| d.device.resolve(self_id))
        .collect();
    let in_unplaced: BTreeSet<DeviceId> = merged.unplaced.iter().copied().collect();

    let mut missing_local: Vec<&LayoutDevice> = Vec::new();
    for ld in &local.devices {
        let dev = ld.device.resolve(self_id);
        if is_up(dev) && !in_devices.contains(&dev) && !in_unplaced.contains(&dev) {
            missing_local.push(ld);
        }
    }

    if !missing_local.is_empty() {
        let mut placed: Vec<(DeviceId, BBox, Vec<BBox>)> = Vec::new();
        for d in &merged.devices {
            let dev = d.device.resolve(self_id);
            let valid = valid_stored_monitors(&d.monitors);
            if let Some(rb) = relative_bbox(&valid) {
                let gb = rb.translated(i64::from(d.x), i64::from(d.y));
                let rects = global_monitor_rects(d.x, d.y, &valid);
                placed.push((dev, gb, rects));
            }
        }
        let local_boxes: BTreeMap<DeviceId, BBox> = local
            .devices
            .iter()
            .filter_map(|d| {
                let valid = valid_stored_monitors(&d.monitors);
                let rb = relative_bbox(&valid)?;
                Some((
                    d.device.resolve(self_id),
                    rb.translated(i64::from(d.x), i64::from(d.y)),
                ))
            })
            .collect();
        let local_touched = intended_touched_edges(local, self_id);

        for ld in missing_local {
            let dev = ld.device.resolve(self_id);
            let mons = detected
                .get(&dev)
                .map(|raw| normalize_detected_monitors(raw))
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| valid_stored_monitors(&ld.monitors));
            let Some(rel_bbox) = relative_bbox(&mons) else {
                continue;
            };
            if placed.is_empty() {
                let (ox, oy, gb, rects) = place_device_rect(
                    &mons,
                    rel_bbox,
                    i64::from(ld.x) + rel_bbox.left,
                    i64::from(ld.y) + rel_bbox.top,
                );
                placed.push((dev, gb, rects));
                merged.devices.push(LayoutDevice {
                    device: ld.device,
                    x: ox,
                    y: oy,
                    monitors: mons,
                });
                continue;
            }
            let old_child = local_boxes.get(&dev).copied();
            let best_anchor = placed
                .iter()
                .filter_map(|(pid, pb, _)| {
                    let p_old = local_boxes.get(pid).copied()?;
                    let c_old = old_child?;
                    let t_side = local_touched.get(&(*pid, dev)).map(|t| t.0);
                    let rel = infer_relation(p_old, c_old, t_side);
                    Some(((!rel.touched, rel.dist2), *pid, *pb, p_old, c_old, rel))
                })
                .min_by_key(|(k, _, _, _, _, _)| *k);

            let (cx, cy, gb, rects) =
                if let Some((_, _, parent_cur, p_old, c_old, rel)) = best_anchor {
                    let desired_tan = if matches!(rel.side, Side::Left | Side::Right) {
                        parent_cur.top + (c_old.top - p_old.top)
                    } else {
                        parent_cur.left + (c_old.left - p_old.left)
                    };
                    place_relative_to(
                        parent_cur,
                        &mons,
                        rel_bbox,
                        rel.side,
                        desired_tan,
                        0,
                        true,
                        rel.old_overlap.max(1),
                        &placed,
                    )
                } else {
                    let anchor = placed
                        .iter()
                        .max_by_key(|(_, b, _)| b.right)
                        .map(|(_, b, _)| *b)
                        .expect("non-empty placed");
                    let desired_top = anchor.top + (anchor.height() - rel_bbox.height()) / 2;
                    place_relative_to(
                        anchor,
                        &mons,
                        rel_bbox,
                        Side::Right,
                        desired_top,
                        0,
                        true,
                        rel_bbox.height(),
                        &placed,
                    )
                };
            placed.push((dev, gb, rects));
            merged.devices.push(LayoutDevice {
                device: ld.device,
                x: cx,
                y: cy,
                monitors: mons,
            });
        }
    }

    if let Some(healed) = smart_reconcile(&merged, self_id, online, detected) {
        LayoutDoc {
            sync: incoming.sync.clone(),
            ..healed
        }
    } else {
        merged
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_doc::route_views;

    const A: DeviceId = [0x11; 32];
    const B: DeviceId = [0x22; 32];
    const C: DeviceId = [0x33; 32];

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary: x == 0 && y == 0,
        }
    }

    fn lmon(id: &str, x: i32, y: i32, w: u32, h: u32) -> LayoutMonitor {
        LayoutMonitor {
            id: id.into(),
            x,
            y,
            w,
            h,
        }
    }

    fn ldev(device: DeviceRef, x: i32, y: i32, monitors: Vec<LayoutMonitor>) -> LayoutDevice {
        LayoutDevice {
            device,
            x,
            y,
            monitors,
        }
    }

    #[test]
    fn wire_round_trip_preserves_geometry_and_symmetry() {
        let doc_a = LayoutDoc {
            version: Default::default(),
            devices: vec![
                ldev(
                    DeviceRef::SelfDevice,
                    0,
                    0,
                    vec![lmon("mac", 0, 0, 1512, 982)],
                ),
                ldev(
                    DeviceRef::Peer(B),
                    1512,
                    0,
                    vec![lmon("win", 0, 0, 1920, 1080)],
                ),
            ],
            unplaced: vec![C],
            unplaced_monitors: vec![UnplacedMonitor {
                device: DeviceRef::Peer(B),
                id: "ext".into(),
            }],
            sync: Some(LayoutSyncMeta {
                revision: 3,
                updated_at_ms: 1_700_000_000_000,
                origin: A,
                auto: false,
            }),
        };

        let wire = to_wire(&doc_a, A);
        let doc_b = from_wire(&wire, B).expect("valid LayoutSync");
        assert_eq!(doc_b.devices[0].device, DeviceRef::Peer(A));
        assert_eq!(doc_b.devices[1].device, DeviceRef::SelfDevice);
        assert_eq!(doc_b.unplaced, vec![C]);
        assert_eq!(doc_b.unplaced_monitors[0].device, DeviceRef::SelfDevice);
        assert_eq!(doc_b.sync, doc_a.sync);

        let online_ab = BTreeSet::from([A, B]);
        let (ga, _) = doc_a.to_geometry(A, &online_ab, &BTreeMap::new());
        let (gb, _) = doc_b.to_geometry(B, &online_ab, &BTreeMap::new());
        assert_eq!(ga.routes().len(), 2);
        assert_eq!(gb.routes().len(), 2);
        // Rute dan titik masuk pada kedua sisi identik.
        let r_ab = &ga.routes()[0];
        let r_ba = &gb.routes()[1];
        assert_eq!(r_ab.side(), Side::Right);
        assert_eq!(r_ba.side(), Side::Left);
        assert_eq!(r_ab.entry_point(500), gb.routes()[0].entry_point(500));
        assert_eq!(ga.routes()[1].entry_point(500), r_ba.entry_point(500));
    }

    #[test]
    fn layout_rank_total_order_is_deterministic_and_symmetric() {
        let empty = LayoutDoc::empty();
        let auto = LayoutDoc {
            devices: vec![ldev(
                DeviceRef::SelfDevice,
                0,
                0,
                vec![lmon("a", 0, 0, 100, 100)],
            )],
            sync: Some(LayoutSyncMeta {
                revision: 0,
                updated_at_ms: 1000,
                origin: A,
                auto: true,
            }),
            ..LayoutDoc::empty()
        };
        let legacy = LayoutDoc {
            devices: vec![ldev(
                DeviceRef::SelfDevice,
                0,
                0,
                vec![lmon("a", 0, 0, 100, 100)],
            )],
            sync: None,
            ..LayoutDoc::empty()
        };
        let user_rev1 = LayoutDoc {
            devices: vec![ldev(
                DeviceRef::SelfDevice,
                0,
                0,
                vec![lmon("a", 0, 0, 100, 100)],
            )],
            sync: Some(LayoutSyncMeta {
                revision: 1,
                updated_at_ms: 10,
                origin: A,
                auto: false,
            }),
            ..LayoutDoc::empty()
        };
        let user_rev2 = LayoutDoc {
            sync: Some(LayoutSyncMeta {
                revision: 2,
                updated_at_ms: 5,
                origin: B,
                auto: false,
            }),
            ..user_rev1.clone()
        };

        assert!(layout_rank(&empty, A) < layout_rank(&auto, A));
        assert!(layout_rank(&auto, A) < layout_rank(&legacy, A));
        assert!(layout_rank(&legacy, A) < layout_rank(&user_rev1, A));
        assert!(layout_rank(&user_rev1, A) < layout_rank(&user_rev2, A));

        // Legacy doc preserves identical rank across wire translation.
        let legacy_on_b = from_wire(&to_wire(&legacy, A), B).unwrap();
        assert_eq!(layout_rank(&legacy, A), layout_rank(&legacy_on_b, B));
    }

    #[test]
    fn smart_reconcile_auto_places_empty_layout_for_two_devices() {
        let online = BTreeSet::from([A, B]);
        let detected = BTreeMap::from([
            (A, vec![mon("mac", 0, 0, 1512, 982)]),
            (B, vec![mon("win", 0, 0, 1920, 1080)]),
        ]);
        let healed =
            smart_reconcile(&LayoutDoc::empty(), A, &online, &detected).expect("should auto-place");
        let (geom, conflicts) = healed.to_geometry(A, &online, &detected);
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert_eq!(route_views(&geom, A).len(), 2);
        assert_eq!(smart_reconcile(&healed, A, &online, &detected), None);
    }

    #[test]
    fn smart_reconcile_reflows_when_monitor_swaps_wider_or_narrower() {
        let doc = LayoutDoc {
            devices: vec![
                ldev(
                    DeviceRef::SelfDevice,
                    0,
                    0,
                    vec![lmon("mac", 0, 0, 1512, 982)],
                ),
                ldev(
                    DeviceRef::Peer(B),
                    1512,
                    0,
                    vec![lmon("win", 0, 0, 1920, 1080)],
                ),
            ],
            ..LayoutDoc::empty()
        };
        let online = BTreeSet::from([A, B]);

        // Swap MacBook internal display -> Mi external 2048x1152: pushes Windows right to x=2048.
        let wider = BTreeMap::from([
            (A, vec![mon("mi", 0, 0, 2048, 1152)]),
            (B, vec![mon("win", 0, 0, 1920, 1080)]),
        ]);
        let doc_wide = smart_reconcile(&doc, A, &online, &wider).expect("wider heals");
        assert_eq!(doc_wide.devices[0].x, 0);
        assert_eq!(doc_wide.devices[1].x, 2048);
        let (g1, c1) = doc_wide.to_geometry(A, &online, &wider);
        assert!(c1.is_empty(), "{c1:?}");
        assert_eq!(route_views(&g1, A).len(), 2);
        assert_eq!(smart_reconcile(&doc_wide, A, &online, &wider), None);

        // Shrink back to 1440x900: pulls Windows flush to x=1440 (no dead gap).
        let narrower = BTreeMap::from([
            (A, vec![mon("mac", 0, 0, 1440, 900)]),
            (B, vec![mon("win", 0, 0, 1920, 1080)]),
        ]);
        let doc_narrow = smart_reconcile(&doc_wide, A, &online, &narrower).expect("narrow heals");
        assert_eq!(doc_narrow.devices[1].x, 1440);
        let (g2, c2) = doc_narrow.to_geometry(A, &online, &narrower);
        assert!(c2.is_empty(), "{c2:?}");
        assert_eq!(route_views(&g2, A).len(), 2);
    }

    fn base_a_left_of_b() -> LayoutDoc {
        LayoutDoc {
            devices: vec![
                ldev(
                    DeviceRef::SelfDevice,
                    0,
                    0,
                    vec![lmon("mac", 0, 0, 1512, 982)],
                ),
                ldev(
                    DeviceRef::Peer(B),
                    1512,
                    0,
                    vec![lmon("win", 0, 0, 1920, 1080)],
                ),
            ],
            ..LayoutDoc::empty()
        }
    }

    /// Rekonsiliasi `doc`, lalu pastikan hasilnya stabil, tanpa konflik, dan
    /// punya rute A->B serta B->A. Mengembalikan dokumen hasil dan rutenya.
    fn reconcile_keeps_cross_routes(
        doc: &LayoutDoc,
        a_mons: Vec<MonitorInfo>,
        b_mons: Vec<MonitorInfo>,
    ) -> (LayoutDoc, Vec<crate::layout_doc::RouteView>) {
        let online = BTreeSet::from([A, B]);
        let detected = BTreeMap::from([(A, a_mons), (B, b_mons)]);
        let healed = smart_reconcile(doc, A, &online, &detected).expect("should heal");
        let (geom, conflicts) = healed.to_geometry(A, &online, &detected);
        assert!(conflicts.is_empty(), "{conflicts:?}");
        let routes = route_views(&geom, A);
        let peer = DeviceRef::Peer(B);
        assert!(
            routes
                .iter()
                .any(|r| r.from.0 == DeviceRef::SelfDevice && r.to.0 == peer),
            "no A->B route: {healed:?}"
        );
        assert!(
            routes
                .iter()
                .any(|r| r.from.0 == peer && r.to.0 == DeviceRef::SelfDevice),
            "no B->A route: {healed:?}"
        );
        assert_eq!(smart_reconcile(&healed, A, &online, &detected), None);
        (healed, routes)
    }

    fn win() -> Vec<MonitorInfo> {
        vec![mon("win", 0, 0, 1920, 1080)]
    }

    #[test]
    fn smart_reconcile_keeps_routes_when_self_adds_non_rectangular_monitor() {
        let doc = base_a_left_of_b();
        // Eksternal besar di kiri, layar bawaan rata bawah.
        reconcile_keeps_cross_routes(
            &doc,
            vec![
                mon("ext", -3840, -1178, 3840, 2160),
                mon("mac", 0, 0, 1512, 982),
            ],
            win(),
        );
        // Eksternal potret di kiri, layar bawaan dekat bagian bawahnya.
        reconcile_keeps_cross_routes(
            &doc,
            vec![
                mon("ext", -1080, -1100, 1080, 1920),
                mon("mac", 0, 0, 1512, 982),
            ],
            win(),
        );
        // Eksternal di atas, digeser ke kiri.
        reconcile_keeps_cross_routes(
            &doc,
            vec![
                mon("ext", -3000, -2160, 3840, 2160),
                mon("mac", 0, 0, 1512, 982),
            ],
            win(),
        );
    }

    #[test]
    fn smart_reconcile_keeps_routes_when_peer_adds_monitor_above_shifted_right() {
        reconcile_keeps_cross_routes(
            &base_a_left_of_b(),
            vec![mon("mac", 0, 0, 1512, 982)],
            vec![
                mon("win", 0, 0, 1920, 1080),
                mon("top", 960, -1080, 1920, 1080),
            ],
        );
    }

    #[test]
    fn smart_reconcile_keeps_builtin_route_when_external_is_above_or_below() {
        let builtin_to_b = |routes: &[crate::layout_doc::RouteView]| -> i64 {
            routes
                .iter()
                .filter(|r| {
                    r.from == crate::layout_doc::MonitorRef(DeviceRef::SelfDevice, "mac".into())
                        && r.to.0 == DeviceRef::Peer(B)
                })
                .map(|r| r.end - r.start)
                .sum()
        };
        for ext_y in [-2160, 982] {
            let (healed, routes) = reconcile_keeps_cross_routes(
                &base_a_left_of_b(),
                vec![
                    mon("ext", -1164, ext_y, 3840, 2160),
                    mon("mac", 0, 0, 1512, 982),
                ],
                win(),
            );
            assert_eq!(builtin_to_b(&routes), 982, "ext_y={ext_y}: {healed:?}");
        }
    }

    #[test]
    fn smart_reconcile_plug_then_unplug_returns_peer_next_to_builtin() {
        let doc = base_a_left_of_b();
        let (plugged, _) = reconcile_keeps_cross_routes(
            &doc,
            vec![
                mon("ext", -3840, -1178, 3840, 2160),
                mon("mac", 0, 0, 1512, 982),
            ],
            win(),
        );
        let (unplugged, _) =
            reconcile_keeps_cross_routes(&plugged, vec![mon("mac", 0, 0, 1512, 982)], win());
        assert_eq!(unplugged.devices, doc.devices);
    }

    #[test]
    fn smart_reconcile_external_on_peer_side_keeps_side_and_unplug_restores_route() {
        let doc = base_a_left_of_b();
        // Eksternal di KANAN laptop (sisi peer) menutup tepi kanan layar bawaan:
        // peer tetap di kanan (kini di kanan eksternal), lalu kembali saat dicabut.
        for (x, y, w, h) in [(1512, -1178, 3840, 2160), (1512, -1100, 1080, 1920)] {
            let a_mons = vec![mon("mac", 0, 0, 1512, 982), mon("ext", x, y, w, h)];
            let (plugged, _) = reconcile_keeps_cross_routes(&doc, a_mons, win());
            assert_eq!(plugged.devices[1].x, x + w as i32, "peer pindah sisi");
            let (unplugged, _) =
                reconcile_keeps_cross_routes(&plugged, vec![mon("mac", 0, 0, 1512, 982)], win());
            assert_eq!(unplugged.devices, doc.devices, "ext=({x},{y})");
        }
    }

    #[test]
    fn smart_reconcile_reflows_three_device_chain_without_overlap() {
        let doc = LayoutDoc {
            devices: vec![
                ldev(
                    DeviceRef::SelfDevice,
                    0,
                    0,
                    vec![lmon("a0", 0, 0, 1200, 800)],
                ),
                ldev(
                    DeviceRef::Peer(B),
                    1200,
                    0,
                    vec![lmon("b0", 0, 0, 1000, 800)],
                ),
                ldev(
                    DeviceRef::Peer(C),
                    2200,
                    0,
                    vec![lmon("c0", 0, 0, 1000, 800)],
                ),
            ],
            ..LayoutDoc::empty()
        };
        let online = BTreeSet::from([A, B, C]);
        let detected = BTreeMap::from([
            (A, vec![mon("a0", 0, 0, 1800, 800)]),
            (B, vec![mon("b0", 0, 0, 1000, 800)]),
            (C, vec![mon("c0", 0, 0, 1000, 800)]),
        ]);
        let healed = smart_reconcile(&doc, A, &online, &detected).expect("chain reflows");
        assert_eq!(healed.devices[0].x, 0);
        assert_eq!(healed.devices[1].x, 1800);
        assert_eq!(healed.devices[2].x, 2800);
        let (g, conflicts) = healed.to_geometry(A, &online, &detected);
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert_eq!(route_views(&g, A).len(), 4);
    }

    #[test]
    fn smart_reconcile_shifts_offline_device_out_of_overlap_without_removing_it() {
        let doc = LayoutDoc {
            devices: vec![
                ldev(
                    DeviceRef::SelfDevice,
                    0,
                    0,
                    vec![lmon("a0", 0, 0, 1200, 800)],
                ),
                ldev(
                    DeviceRef::Peer(B),
                    1200,
                    0,
                    vec![lmon("b0", 0, 0, 1000, 800)],
                ),
            ],
            ..LayoutDoc::empty()
        };
        let online = BTreeSet::from([A]);
        let detected = BTreeMap::from([(A, vec![mon("a0", 0, 0, 1600, 800)])]);
        let healed = smart_reconcile(&doc, A, &online, &detected).expect("offline shifted");
        assert_eq!(healed.devices.len(), 2);
        assert_eq!(healed.devices[1].x, 1600);
        let (_, conflicts) = healed.to_geometry(A, &online, &detected);
        assert!(conflicts.is_empty(), "{conflicts:?}");
    }

    #[test]
    fn smart_merge_incoming_preserves_local_star_topology_device() {
        // B adalah peer tengah yang memiliki (B, C); A (self) memiliki (A, B) lalu
        // menerima LayoutSync [B, C] dari B. A tetap mempertahankan dirinya agar rute A<->B utuh.
        let local = LayoutDoc {
            devices: vec![
                ldev(
                    DeviceRef::SelfDevice,
                    0,
                    0,
                    vec![lmon("a0", 0, 0, 1280, 800)],
                ),
                ldev(
                    DeviceRef::Peer(B),
                    1280,
                    0,
                    vec![lmon("b0", 0, 0, 1920, 1080)],
                ),
            ],
            ..LayoutDoc::empty()
        };
        let incoming = LayoutDoc {
            devices: vec![
                ldev(DeviceRef::Peer(B), 0, 0, vec![lmon("b0", 0, 0, 1920, 1080)]),
                ldev(
                    DeviceRef::Peer(C),
                    1920,
                    0,
                    vec![lmon("c0", 0, 0, 1920, 1080)],
                ),
            ],
            sync: Some(LayoutSyncMeta {
                revision: 2,
                updated_at_ms: 500,
                origin: B,
                auto: false,
            }),
            ..LayoutDoc::empty()
        };
        let online = BTreeSet::from([A, B]);
        let detected = BTreeMap::from([
            (A, vec![mon("a0", 0, 0, 1280, 800)]),
            (B, vec![mon("b0", 0, 0, 1920, 1080)]),
        ]);
        let merged = smart_merge_incoming(&local, &incoming, A, &online, &detected);
        assert_eq!(merged.devices.len(), 3);
        let (g, conflicts) = merged.to_geometry(A, &online, &detected);
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert_eq!(route_views(&g, A).len(), 2, "rute A<->B tetap aktif");
    }
}
