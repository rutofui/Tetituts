//! Rectangles and placement rules shared by layout reconciliation and merging.

use crate::layout::Side;
use crate::layout_doc::LayoutMonitor;
use crate::proto::{DeviceId, MonitorInfo};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BBox {
    pub left: i64,
    pub top: i64,
    pub right: i64,
    pub bottom: i64,
}

impl BBox {
    fn width(self) -> i64 {
        self.right - self.left
    }

    pub fn height(self) -> i64 {
        self.bottom - self.top
    }

    pub fn translated(self, dx: i64, dy: i64) -> Self {
        BBox {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }

    pub fn intersects(self, other: BBox) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// The interval along an edge on `side`: vertical for left and right, horizontal otherwise.
    pub fn span(self, side: Side) -> (i64, i64) {
        if is_horizontal(side) {
            (self.top, self.bottom)
        } else {
            (self.left, self.right)
        }
    }

    /// Whether `child` shares part of this rectangle's `side` edge.
    pub fn touches(self, child: BBox, side: Side) -> bool {
        let flush = match side {
            Side::Right => self.right == child.left,
            Side::Left => self.left == child.right,
            Side::Bottom => self.bottom == child.top,
            Side::Top => self.top == child.bottom,
        };
        flush && shared_len(self.span(side), child.span(side)) > 0
    }
}

/// Whether moving toward `side` changes the horizontal coordinate.
fn is_horizontal(side: Side) -> bool {
    matches!(side, Side::Left | Side::Right)
}

pub(super) fn opposite(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}

pub(super) fn shared_len(a: (i64, i64), b: (i64, i64)) -> i64 {
    (a.1.min(b.1) - a.0.max(b.0)).max(0)
}

pub(super) fn valid_stored_monitors(monitors: &[LayoutMonitor]) -> Vec<LayoutMonitor> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for m in monitors {
        if !m.id.is_empty() && m.w > 0 && m.h > 0 && seen.insert(m.id.clone()) {
            out.push(m.clone());
        }
    }
    out
}

pub(super) fn normalize_detected_monitors(raw: &[MonitorInfo]) -> Vec<LayoutMonitor> {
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
            x: clamp_i32(i64::from(m.x) - min_x),
            y: clamp_i32(i64::from(m.y) - min_y),
            w: m.w,
            h: m.h,
        })
        .collect()
}

fn clamp_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

pub(super) fn relative_bbox(monitors: &[LayoutMonitor]) -> Option<BBox> {
    global_monitor_rects(0, 0, monitors)
        .into_iter()
        .reduce(|a, b| BBox {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
}

pub(super) fn global_monitor_rects(dx: i32, dy: i32, monitors: &[LayoutMonitor]) -> Vec<BBox> {
    monitors
        .iter()
        .filter(|m| m.w > 0 && m.h > 0 && !m.id.is_empty())
        .map(|m| {
            let left = i64::from(dx) + i64::from(m.x);
            let top = i64::from(dy) + i64::from(m.y);
            BBox {
                left,
                top,
                right: left + i64::from(m.w),
                bottom: top + i64::from(m.h),
            }
        })
        .collect()
}

/// Where a device's origin lands, with its bounding box and screens in layout coordinates.
#[derive(Clone, Debug)]
pub(super) struct Placement {
    pub x: i32,
    pub y: i32,
    pub bbox: BBox,
    pub rects: Vec<BBox>,
}

impl Placement {
    /// Put the top-left corner of `rel_bbox` at `left` and `top`.
    pub fn at(monitors: &[LayoutMonitor], rel_bbox: BBox, left: i64, top: i64) -> Self {
        let x = clamp_i32(left - rel_bbox.left);
        let y = clamp_i32(top - rel_bbox.top);
        Self {
            x,
            y,
            bbox: rel_bbox.translated(i64::from(x), i64::from(y)),
            rects: global_monitor_rects(x, y, monitors),
        }
    }

    pub fn collides(&self, placed: &[Placed]) -> bool {
        placed.iter().any(|p| self.overlaps(&p.at))
    }

    fn overlaps(&self, other: &Placement) -> bool {
        self.rects
            .iter()
            .any(|a| other.rects.iter().any(|b| a.intersects(*b)))
    }
}

#[derive(Clone, Debug)]
pub(super) struct Placed {
    pub device: DeviceId,
    pub at: Placement,
}

/// How two devices sat relative to each other in the saved layout.
#[derive(Clone, Copy, Debug)]
pub(super) struct Relation {
    pub side: Side,
    pub touched: bool,
    pub gap: i64,
    /// Bounding boxes from the saved layout.
    pub parent: BBox,
    pub child: BBox,
    old_overlap: i64,
    dist2: i128,
}

impl Relation {
    pub fn infer(parent: BBox, child: BBox, touched_side: Option<Side>) -> Self {
        let (u, v) = (parent, child);
        let side = touched_side.unwrap_or_else(|| {
            if v.left >= u.right {
                Side::Right
            } else if v.right <= u.left {
                Side::Left
            } else if v.top >= u.bottom {
                Side::Bottom
            } else if v.bottom <= u.top {
                Side::Top
            } else {
                // The devices overlapped. Use the axis with the larger distance between centers.
                let dx = (v.left + v.right) - (u.left + u.right);
                let dy = (v.top + v.bottom) - (u.top + u.bottom);
                match (dx.abs() >= dy.abs(), dx >= 0, dy >= 0) {
                    (true, true, _) => Side::Right,
                    (true, false, _) => Side::Left,
                    (false, _, true) => Side::Bottom,
                    (false, _, false) => Side::Top,
                }
            }
        });
        let gap = match side {
            Side::Right => v.left - u.right,
            Side::Left => u.left - v.right,
            Side::Bottom => v.top - u.bottom,
            Side::Top => u.top - v.bottom,
        }
        .max(0);
        let gx = i128::from((v.left - u.right).max(u.left - v.right).max(0));
        let gy = i128::from((v.top - u.bottom).max(u.top - v.bottom).max(0));

        Self {
            side,
            touched: touched_side.is_some(),
            gap,
            parent,
            child,
            old_overlap: shared_len(u.span(side), v.span(side)),
            dist2: gx * gx + gy * gy,
        }
    }

    /// Order candidate parents: devices that shared an edge first, then the closest.
    pub fn rank(&self) -> (bool, i128) {
        (!self.touched, self.dist2)
    }

    /// Whether the devices overlapped before and no longer would.
    pub fn overlap_broken(&self, parent_now: BBox) -> bool {
        self.parent.intersects(self.child) && !parent_now.intersects(self.child)
    }

    /// Keep the saved side and offset now that the parent may have moved to `parent_now`.
    pub fn attach(&self, parent_now: BBox, gap: i64, must_touch: bool) -> Attach {
        let offset = self.child.span(self.side).0 - self.parent.span(self.side).0;
        Attach {
            side: self.side,
            tangent: parent_now.span(self.side).0 + offset,
            gap,
            must_touch,
            min_overlap: self.old_overlap.max(1),
        }
    }
}

/// Requested position of a child along one side of its parent.
#[derive(Clone, Copy, Debug)]
pub(super) struct Attach {
    pub side: Side,
    /// Preferred start along the shared edge.
    pub tangent: i64,
    pub gap: i64,
    /// Adjust `tangent` until at least `min_overlap` of the edge is shared.
    pub must_touch: bool,
    pub min_overlap: i64,
}

fn flush_primary_coord(parent: BBox, child: BBox, side: Side, gap: i64) -> i64 {
    match side {
        Side::Right => parent.right + gap,
        Side::Left => parent.left - gap - child.width(),
        Side::Bottom => parent.bottom + gap,
        Side::Top => parent.top - gap - child.height(),
    }
}

/// Keep enough tangential overlap for the cursor to cross.
fn clamp_tangential(desired: i64, parent: (i64, i64), child_len: i64, min_overlap: i64) -> i64 {
    let parent_len = parent.1 - parent.0;
    let overlap = min_overlap.min(parent_len).min(child_len).max(1);
    let lo = parent.0 - (child_len - overlap);
    let hi = parent.1 - overlap;
    if lo <= hi {
        desired.clamp(lo, hi)
    } else {
        parent.0 + (parent_len - child_len) / 2
    }
}

/// Place a child against `parent`, or move it outward until it clears every placed device.
pub(super) fn place_relative_to(
    parent: BBox,
    monitors: &[LayoutMonitor],
    rel_bbox: BBox,
    attach: Attach,
    placed: &[Placed],
) -> Placement {
    let side = attach.side;
    let edge = parent.span(side);
    let child_span = rel_bbox.span(side);
    let child_len = child_span.1 - child_span.0;
    let place = |tangent: i64, gap: i64| {
        let primary = flush_primary_coord(parent, rel_bbox, side, gap);
        let (left, top) = if is_horizontal(side) {
            (primary, tangent)
        } else {
            (tangent, primary)
        };
        Placement::at(monitors, rel_bbox, left, top)
    };

    let start = if attach.must_touch {
        clamp_tangential(attach.tangent, edge, child_len, attach.min_overlap)
    } else {
        attach.tangent
    };

    // When the preferred position is taken, slide along the parent's edge.
    let mut tangents = vec![
        start,
        edge.0 + (edge.1 - edge.0 - child_len) / 2,
        edge.0,
        edge.1 - child_len,
    ];
    for p in placed {
        let (from, to) = p.at.bbox.span(side);
        tangents.extend([from - child_len, to]);
    }
    for tangent in tangents {
        let candidate = place(tangent, attach.gap);
        if !candidate.collides(placed) {
            return candidate;
        }
    }

    // Every position on the edge is taken. Push outward past the nearest obstacle
    // while keeping the preferred tangential coordinate.
    let mut gap = attach.gap;
    for _ in 0..placed.len().saturating_add(2) {
        let candidate = place(start, gap);
        if !candidate.collides(placed) {
            return candidate;
        }
        let own = candidate.bbox;
        let next = placed
            .iter()
            .filter_map(|p| {
                let other = p.at.bbox;
                let (beyond, clearance) = match side {
                    Side::Right => (other.right > own.left, other.right - parent.right),
                    Side::Left => (other.left < own.right, parent.left - other.left),
                    Side::Bottom => (other.bottom > own.top, other.bottom - parent.bottom),
                    Side::Top => (other.top < own.bottom, parent.top - other.top),
                };
                (beyond || candidate.overlaps(&p.at)).then_some(clearance)
            })
            .filter(|&clearance| clearance > gap)
            .min();
        match next {
            Some(next) => gap = next,
            None => break,
        }
    }

    place_after_all(monitors, rel_bbox, placed)
}

/// Last resort: right of every placed device, aligned with the top of the layout.
pub(super) fn place_after_all(
    monitors: &[LayoutMonitor],
    rel_bbox: BBox,
    placed: &[Placed],
) -> Placement {
    let right = placed.iter().map(|p| p.at.bbox.right).max().unwrap_or(0);
    Placement::at(monitors, rel_bbox, right, 0)
}

/// Center a device on the right edge of the rightmost one. `None` when nothing is placed yet.
pub(super) fn place_beside_rightmost(
    monitors: &[LayoutMonitor],
    rel_bbox: BBox,
    placed: &[Placed],
) -> Option<Placement> {
    let anchor = placed.iter().max_by_key(|p| p.at.bbox.right)?.at.bbox;
    let attach = Attach {
        side: Side::Right,
        tangent: anchor.top + (anchor.height() - rel_bbox.height()) / 2,
        gap: 0,
        must_touch: true,
        min_overlap: rel_bbox.height(),
    };
    Some(place_relative_to(
        anchor, monitors, rel_bbox, attach, placed,
    ))
}
