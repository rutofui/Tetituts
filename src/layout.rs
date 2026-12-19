//! Shared logical monitor geometry for the layout editor and input router.

use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MonitorId {
    pub device: String,
    pub monitor: String,
}

/// A rectangle in global logical units with exclusive right and bottom bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

impl Rect {
    fn checked_bounds(self) -> Option<Bounds> {
        if self.width <= 0 || self.height <= 0 {
            return None;
        }
        Some(Bounds {
            left: self.x,
            top: self.y,
            right: self.x.checked_add(self.width)?,
            bottom: self.y.checked_add(self.height)?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Bounds {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Availability {
    Online,
    Offline,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Monitor {
    pub id: MonitorId,
    /// The last placed rectangle is retained while the monitor is offline.
    /// A monitor awaiting placement has no rectangle.
    pub rect: Option<Rect>,
    pub availability: Availability,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// The shared interval along the edge in global logical units, `[start, end)`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Segment {
    pub start: i64,
    pub end: i64,
}

/// An integer position relative to the destination monitor's top-left corner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: i64,
    pub y: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectedEdge {
    source: MonitorId,
    destination: MonitorId,
    side: Side,
    boundary: i64,
    segment: Segment,
    target: Bounds,
}

impl DirectedEdge {
    pub fn source(&self) -> &MonitorId {
        &self.source
    }

    pub fn destination(&self) -> &MonitorId {
        &self.destination
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// The global X coordinate for a left or right edge, or Y for top or bottom.
    pub fn boundary(&self) -> i64 {
        self.boundary
    }

    pub fn segment(&self) -> Segment {
        self.segment
    }

    /// Maps the global position along this edge to a point inside the destination.
    /// The shared segments have identical lengths in global logical units, so
    /// proportional mapping preserves the offset along the shared interval.
    pub fn entry_point(&self, position: i64) -> Option<Point> {
        if !(self.segment.start..self.segment.end).contains(&position) {
            return None;
        }
        let target = self.target;
        Some(match self.side {
            Side::Left => Point {
                x: target.right - target.left - 1,
                y: position - target.top,
            },
            Side::Right => Point {
                x: 0,
                y: position - target.top,
            },
            Side::Top => Point {
                x: position - target.left,
                y: target.bottom - target.top - 1,
            },
            Side::Bottom => Point {
                x: position - target.left,
                y: 0,
            },
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LayoutError {
    DuplicateMonitor(MonitorId),
    InvalidRectangle(MonitorId),
    Overlap(MonitorId, MonitorId),
}

#[derive(Debug)]
pub struct Geometry {
    monitors: Vec<Monitor>,
    routes: Vec<DirectedEdge>,
    // Contacts with a saved offline display are useful for feedback only.
    // Never expose them as routes or install capture barriers for them.
    pub(crate) offline_contacts: Vec<DirectedEdge>,
}

impl Geometry {
    pub fn new(monitors: Vec<Monitor>) -> Result<Self, LayoutError> {
        let mut ids = BTreeSet::new();
        let mut placed = Vec::new();
        for monitor in &monitors {
            if !ids.insert(&monitor.id) {
                return Err(LayoutError::DuplicateMonitor(monitor.id.clone()));
            }
            if let Some(rect) = monitor.rect {
                let bounds = rect
                    .checked_bounds()
                    .ok_or_else(|| LayoutError::InvalidRectangle(monitor.id.clone()))?;
                placed.push((monitor, bounds));
            }
        }

        // Mirrored IDs share a routing surface. Prefer an online monitor, then
        // the first ID lexically, while keeping every monitor in the editor data.
        placed.sort_unstable_by_key(|&(monitor, bounds)| {
            (
                &monitor.id.device,
                bounds,
                monitor.availability == Availability::Offline,
                &monitor.id.monitor,
            )
        });
        placed.dedup_by(|(a, a_bounds), (b, b_bounds)| {
            a.id.device == b.id.device && a_bounds == b_bounds
        });

        let mut routes = Vec::new();
        let mut offline_contacts = Vec::new();
        // ponytail: pairwise scan for desktop monitor counts. Index bounds if maps grow.
        for (index, &(source, a)) in placed.iter().enumerate() {
            for &(destination, b) in &placed[index + 1..] {
                let horizontal = shared(a.left, a.right, b.left, b.right);
                let vertical = shared(a.top, a.bottom, b.top, b.bottom);
                if horizontal.is_some() && vertical.is_some() {
                    return Err(LayoutError::Overlap(
                        source.id.clone(),
                        destination.id.clone(),
                    ));
                }
                if source.id.device == destination.id.device {
                    continue;
                }

                // A positive cross-device contact is exterior to both devices.
                // A third monitor covering the other side would overlap one of them.
                let (side, reverse_side, boundary, segment) = if a.left == b.right {
                    (Side::Left, Side::Right, a.left, vertical)
                } else if a.right == b.left {
                    (Side::Right, Side::Left, a.right, vertical)
                } else if a.top == b.bottom {
                    (Side::Top, Side::Bottom, a.top, horizontal)
                } else if a.bottom == b.top {
                    (Side::Bottom, Side::Top, a.bottom, horizontal)
                } else {
                    continue;
                };
                if let Some(segment) = segment {
                    let routes = if source.availability == Availability::Offline
                        || destination.availability == Availability::Offline
                    {
                        &mut offline_contacts
                    } else {
                        &mut routes
                    };
                    routes.push(DirectedEdge {
                        source: source.id.clone(),
                        destination: destination.id.clone(),
                        side,
                        boundary,
                        segment,
                        target: b,
                    });
                    routes.push(DirectedEdge {
                        source: destination.id.clone(),
                        destination: source.id.clone(),
                        side: reverse_side,
                        boundary,
                        segment,
                        target: a,
                    });
                }
            }
        }

        routes.sort_unstable_by(|a, b| {
            (&a.source, a.side, a.segment, &a.destination).cmp(&(
                &b.source,
                b.side,
                b.segment,
                &b.destination,
            ))
        });
        Ok(Self {
            monitors,
            routes,
            offline_contacts,
        })
    }

    /// Includes every input monitor in its original order.
    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors
    }

    /// Includes routes between online monitors in order by source identity,
    /// side, and segment. Adapter capabilities can further restrict availability.
    pub fn routes(&self) -> &[DirectedEdge] {
        &self.routes
    }
}

fn shared(a_start: i64, a_end: i64, b_start: i64, b_end: i64) -> Option<Segment> {
    let start = a_start.max(b_start);
    let end = a_end.min(b_end);
    (start < end).then_some(Segment { start, end })
}

const NORM_MAX: u64 = 65535;

/// Maps `0..=span-1` onto `0..=65535`, rounding to nearest. `coord` outside
/// the range is clamped. A span of 0 or 1 yields 0. This is the only
/// conversion used by the router and every platform adapter.
pub fn normalize(coord: i32, span: u32) -> u16 {
    if span <= 1 {
        return 0;
    }
    let last = u64::from(span) - 1;
    let coord = i64::from(coord).clamp(0, last as i64) as u64;
    ((coord * NORM_MAX + last / 2) / last) as u16
}

/// Inverse of [`normalize`]: maps `0..=65535` onto `0..=span-1`, rounding to
/// nearest. A span of 0 or 1 yields 0. For `span <= 65536`,
/// `denormalize(normalize(c, s), s) == c` for every `c` in `0..s`.
pub fn denormalize(norm: u16, span: u32) -> i32 {
    if span <= 1 {
        return 0;
    }
    let last = u64::from(span) - 1;
    ((u64::from(norm) * last + NORM_MAX / 2) / NORM_MAX).min(i32::MAX as u64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_boundaries() {
        assert_eq!(denormalize(u16::MAX, u32::MAX), i32::MAX);
        for span in [0, 1] {
            for c in [i32::MIN, -1, 0, 1, i32::MAX] {
                assert_eq!(normalize(c, span), 0);
            }
            for n in [0, 1, 65535] {
                assert_eq!(denormalize(n, span), 0);
            }
        }
        for span in [2, 7680, 65536, 100_000, 1 << 30] {
            let last = (span - 1) as i32;
            assert_eq!(normalize(0, span), 0);
            assert_eq!(normalize(last, span), 65535);
            assert_eq!(denormalize(0, span), 0);
            assert_eq!(denormalize(65535, span), last);
            assert_eq!(normalize(-5, span), 0);
            assert_eq!(normalize(i32::MIN, span), 0);
            let mut prev = 0;
            for n in (0..=65535u32).step_by(7).chain([65535]) {
                let d = denormalize(n as u16, span);
                assert!((0..=last).contains(&d) && d >= prev);
                prev = d;
            }
            let mut prev = 0;
            for c in (0..=last).step_by((span / 5000).max(1) as usize) {
                let n = normalize(c, span);
                assert!(n >= prev);
                prev = n;
            }
        }
        assert_eq!(normalize(5, 2), 65535);
        assert_eq!(normalize(1, 2), 65535);
        assert_eq!(denormalize(32767, 2), 0);
        assert_eq!(denormalize(32768, 2), 1);
        assert_eq!(normalize(i32::MAX, 100), 65535);
    }

    #[test]
    fn normalize_round_trips() {
        for span in [
            2, 3, 5, 100, 640, 1366, 1920, 2560, 3840, 7680, 40000, 65535, 65536,
        ] {
            for c in 0..span as i32 {
                assert_eq!(
                    denormalize(normalize(c, span), span),
                    c,
                    "span {span} c {c}"
                );
            }
        }
    }

    fn monitor(device: &str, name: &str, x: i64, y: i64, width: i64, height: i64) -> Monitor {
        Monitor {
            id: MonitorId {
                device: device.into(),
                monitor: name.into(),
            },
            rect: Some(Rect {
                x,
                y,
                width,
                height,
            }),
            availability: Availability::Online,
        }
    }

    #[test]
    fn partial_contact_maps_both_directions_and_excludes_ends() {
        let source = monitor("a", "display", -120, -80, 120, 100);
        let portrait = monitor("b", "display", 0, -100, 60, 160);
        let geometry = Geometry::new(vec![source, portrait]).unwrap();
        let [right, left] = geometry.routes() else {
            panic!("expected two directions");
        };

        assert_eq!(right.side(), Side::Right);
        assert_eq!(right.boundary(), 0);
        assert_eq!(
            right.segment(),
            Segment {
                start: -80,
                end: 20
            }
        );
        assert_eq!(right.entry_point(-81), None);
        assert_eq!(right.entry_point(-80), Some(Point { x: 0, y: 20 }));
        assert_eq!(right.entry_point(19), Some(Point { x: 0, y: 119 }));
        assert_eq!(right.entry_point(20), None);
        assert_eq!(left.side(), Side::Left);
        assert_eq!(left.entry_point(-70), Some(Point { x: 119, y: 10 }));
    }

    #[test]
    fn vertical_contact_maps_into_portrait_display() {
        let upper = monitor("a", "landscape", -20, -50, 100, 50);
        let lower = monitor("b", "portrait", 40, 0, 60, 90);
        let geometry = Geometry::new(vec![upper, lower]).unwrap();
        let [down, up] = geometry.routes() else {
            panic!("expected vertical routes");
        };

        assert_eq!(down.side(), Side::Bottom);
        assert_eq!(down.boundary(), 0);
        assert_eq!(down.segment(), Segment { start: 40, end: 80 });
        assert_eq!(down.entry_point(79), Some(Point { x: 39, y: 0 }));
        assert_eq!(up.side(), Side::Top);
        assert_eq!(up.entry_point(40), Some(Point { x: 60, y: 49 }));
    }

    #[test]
    fn corner_touch_and_gap_produce_no_routes() {
        let a = monitor("a", "one", 0, 0, 50, 50);
        let corner = monitor("b", "one", 50, 50, 50, 50);
        let gap = monitor("c", "one", 51, 0, 50, 49);
        let geometry = Geometry::new(vec![a, corner, gap]).unwrap();

        assert!(geometry.routes().is_empty());
    }

    #[test]
    fn same_device_seam_leaves_only_exposed_cross_device_segments() {
        let a = monitor("a", "one", 0, 0, 100, 100);
        let a_side = monitor("a", "two", 100, 0, 50, 40);
        let b = monitor("b", "one", 100, 40, 50, 30);
        let c = monitor("c", "one", 100, 70, 50, 30);
        let geometry =
            Geometry::new(vec![a.clone(), a_side.clone(), b.clone(), c.clone()]).unwrap();
        let reordered = Geometry::new(vec![c, b, a_side, a.clone()]).unwrap();
        assert_eq!(geometry.routes(), reordered.routes());

        let right: Vec<_> = geometry
            .routes()
            .iter()
            .filter(|edge| edge.source() == &a.id)
            .collect();
        assert_eq!(right.len(), 2);
        assert_eq!(right[0].destination().device, "b");
        assert_eq!(right[0].segment(), Segment { start: 40, end: 70 });
        assert_eq!(right[0].entry_point(70), None);
        assert_eq!(right[1].destination().device, "c");
        assert_eq!(
            right[1].segment(),
            Segment {
                start: 70,
                end: 100
            }
        );
        assert_eq!(right[1].entry_point(70), Some(Point { x: 0, y: 0 }));
    }

    #[test]
    fn offline_positions_and_unplaced_monitors_are_preserved() {
        let a = monitor("a", "one", 0, 0, 50, 50);
        let mut b = monitor("b", "one", 50, 0, 50, 50);
        b.availability = Availability::Offline;
        let mut unplaced = monitor("b", "two", 0, 0, 50, 50);
        unplaced.rect = None;
        let monitors = vec![a, b, unplaced];
        let geometry = Geometry::new(monitors.clone()).unwrap();

        assert_eq!(geometry.monitors(), monitors);
        assert!(geometry.routes().is_empty());
        let mut reconnected = monitors;
        reconnected[1].availability = Availability::Online;
        assert_eq!(Geometry::new(reconnected).unwrap().routes().len(), 2);
    }

    #[test]
    fn coextensive_monitors_share_one_surface_and_prefer_online_identity() {
        let mut offline = monitor("a", "first", 0, 0, 50, 50);
        offline.availability = Availability::Offline;
        let selected = monitor("a", "second", 0, 0, 50, 50);
        let other = monitor("a", "third", 0, 0, 50, 50);
        let adjacent = monitor("b", "one", 50, 0, 50, 50);
        let monitors = vec![other, offline, adjacent, selected.clone()];
        let geometry = Geometry::new(monitors.clone()).unwrap();
        let reversed = Geometry::new(monitors.iter().rev().cloned().collect()).unwrap();

        assert_eq!(geometry.monitors(), monitors);
        assert_eq!(geometry.routes(), reversed.routes());
        let [right, left] = geometry.routes() else {
            panic!("expected one route in each direction");
        };
        assert_eq!(right.source(), &selected.id);
        assert_eq!(left.destination(), &selected.id);

        let overlap = monitor("b", "mirror", 0, 0, 50, 50);
        let mut conflicting = monitors;
        conflicting.push(overlap.clone());
        assert_eq!(
            Geometry::new(conflicting).unwrap_err(),
            LayoutError::Overlap(selected.id, overlap.id)
        );
    }

    #[test]
    fn validates_overlaps_sizes_bounds_and_scoped_identities() {
        let a = monitor("a", "one", 0, 0, 50, 50);
        let mut b = monitor("b", "one", 49, 49, 50, 50);
        b.availability = Availability::Offline;
        assert_eq!(
            Geometry::new(vec![a.clone(), b.clone()]).unwrap_err(),
            LayoutError::Overlap(a.id.clone(), b.id)
        );

        let same_device = monitor("a", "two", 49, 49, 50, 50);
        assert_eq!(
            Geometry::new(vec![a.clone(), same_device.clone()]).unwrap_err(),
            LayoutError::Overlap(a.id.clone(), same_device.id)
        );

        assert_eq!(
            Geometry::new(vec![a.clone(), a.clone()]).unwrap_err(),
            LayoutError::DuplicateMonitor(a.id)
        );

        for invalid in [
            monitor("b", "one", 0, 0, 0, 40),
            monitor("b", "one", 0, 0, 40, -1),
            monitor("b", "one", i64::MAX, 0, 1, 1),
            monitor("b", "one", 0, i64::MAX, 1, 1),
        ] {
            let id = invalid.id.clone();
            assert_eq!(
                Geometry::new(vec![invalid]).unwrap_err(),
                LayoutError::InvalidRectangle(id)
            );
        }
    }

    #[test]
    fn entry_mapping_handles_extreme_logical_coordinates() {
        let a = monitor("a", "one", i64::MIN, i64::MIN, i64::MAX, i64::MAX);
        let b = monitor("b", "one", -1, -2, i64::MAX, i64::MAX);
        let geometry = Geometry::new(vec![a, b]).unwrap();
        let [right, left] = geometry.routes() else {
            panic!("expected two directions at the far edge");
        };
        assert_eq!(right.segment(), Segment { start: -2, end: -1 });
        assert_eq!(right.entry_point(-2), Some(Point { x: 0, y: 0 }));
        assert_eq!(
            left.entry_point(-2),
            Some(Point {
                x: i64::MAX - 1,
                y: i64::MAX - 1
            })
        );
    }
}
