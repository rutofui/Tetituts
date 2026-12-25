//! Heal a layout after devices or monitors change, and merge layouts from peers.

use super::docs_structurally_equal;
use super::placement::{
    global_monitor_rects, normalize_detected_monitors, opposite, place_after_all,
    place_beside_rightmost, place_relative_to, relative_bbox, shared_len, valid_stored_monitors,
    Attach, BBox, Placed, Placement, Relation,
};
use crate::layout::Side;
use crate::layout_doc::{DeviceRef, LayoutDevice, LayoutDoc, LayoutMonitor, UnplacedMonitor};
use crate::proto::{DeviceId, MonitorInfo};
use std::collections::{BTreeMap, BTreeSet};

type Detected = BTreeMap<DeviceId, Vec<MonitorInfo>>;

/// Whether two monitor lists have the same arrangement after a single uniform translation.
fn monitors_match_live(stored: &[LayoutMonitor], live: &[LayoutMonitor]) -> bool {
    fn normalized(monitors: &[LayoutMonitor], origin: BBox) -> Vec<(&str, i64, i64, u32, u32)> {
        let mut out: Vec<_> = monitors
            .iter()
            .map(|m| {
                (
                    m.id.as_str(),
                    i64::from(m.x) - origin.left,
                    i64::from(m.y) - origin.top,
                    m.w,
                    m.h,
                )
            })
            .collect();
        out.sort_unstable();
        out
    }
    if stored.len() != live.len() {
        return false;
    }
    match (relative_bbox(stored), relative_bbox(live)) {
        (Some(s), Some(l)) => normalized(stored, s) == normalized(live, l),
        (None, _) => live.is_empty(),
        (Some(_), None) => false,
    }
}

/// A shared edge from the saved layout, with the monitors on both ends.
struct TouchedEdge {
    side: Side,
    source: String,
    destination: String,
}

/// The first shared edge for each ordered pair of devices.
struct TouchedEdges(BTreeMap<(DeviceId, DeviceId), TouchedEdge>);

impl TouchedEdges {
    fn of(doc: &LayoutDoc, self_id: DeviceId) -> Self {
        let every_device: BTreeSet<DeviceId> = doc
            .devices
            .iter()
            .map(|d| d.device.resolve(self_id))
            .collect();
        let (geom, _) = doc.to_geometry(self_id, &every_device, &BTreeMap::new());
        let mut map = BTreeMap::new();
        for edge in geom.routes() {
            let Ok(src) = crate::layout_doc::hexid::decode::<32>(&edge.source().device) else {
                continue;
            };
            let Ok(dst) = crate::layout_doc::hexid::decode::<32>(&edge.destination().device) else {
                continue;
            };
            map.entry((src, dst)).or_insert_with(|| TouchedEdge {
                side: edge.side(),
                source: edge.source().monitor.clone(),
                destination: edge.destination().monitor.clone(),
            });
        }
        Self(map)
    }

    fn get(&self, parent: DeviceId, child: DeviceId) -> Option<&TouchedEdge> {
        self.0.get(&(parent, child))
    }

    fn relation(
        &self,
        (parent, parent_old): (DeviceId, BBox),
        (child, child_old): (DeviceId, BBox),
    ) -> Relation {
        let side = self.get(parent, child).map(|edge| edge.side);
        Relation::infer(parent_old, child_old, side)
    }
}

/// Monitor indices to try as the anchor on `side`: the monitor that shared the edge
/// if it is still present, then the outermost monitor closest to the interval `near`.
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
        let outer = match side {
            Side::Right => -r.right,
            Side::Left => r.left,
            Side::Bottom => -r.bottom,
            Side::Top => r.top,
        };
        let (from, to) = r.span(side);
        (outer, (near.0 - to).max(from - near.1).max(0))
    });
    if let Some(i) = outermost.filter(|i| !order.contains(i)) {
        order.push(i);
    }
    order
}

/// A device to arrange. `old_bbox` is absent for a device the layout did not contain.
struct DevSpec {
    id: DeviceId,
    monitors: Vec<LayoutMonitor>,
    rel_bbox: BBox,
    old_bbox: Option<BBox>,
    online: bool,
}

struct Survey {
    specs: Vec<DevSpec>,
    /// Devices whose detected monitors differ from the saved arrangement.
    changed: BTreeSet<DeviceId>,
    any_new_online: bool,
}

impl Survey {
    fn of(
        doc: &LayoutDoc,
        self_id: DeviceId,
        online: &BTreeSet<DeviceId>,
        detected: &Detected,
    ) -> Self {
        let mut specs = Vec::new();
        let mut seen = BTreeSet::new();
        let mut changed = BTreeSet::new();
        let mut any_new_online = false;

        for ld in &doc.devices {
            let dev = ld.device.resolve(self_id);
            if !seen.insert(dev) {
                continue;
            }
            let up = dev == self_id || online.contains(&dev);
            let stored = valid_stored_monitors(&ld.monitors);
            let old_bbox = saved_bbox(ld);
            let deliberately_unplaced = |id: &str| {
                doc.unplaced_monitors
                    .iter()
                    .any(|um| um.device.resolve(self_id) == dev && um.id == id)
            };
            let live = detected
                .get(&dev)
                .filter(|_| up)
                .map(|raw| {
                    let mut live = normalize_detected_monitors(raw);
                    live.retain(|m| {
                        stored.iter().any(|s| s.id == m.id) || !deliberately_unplaced(&m.id)
                    });
                    live
                })
                .filter(|live| !live.is_empty());
            if live
                .as_ref()
                .is_some_and(|live| !monitors_match_live(&stored, live))
            {
                changed.insert(dev);
            }
            let monitors = live.unwrap_or(stored);
            if let Some(rel_bbox) = relative_bbox(&monitors) {
                specs.push(DevSpec {
                    id: dev,
                    monitors,
                    rel_bbox,
                    old_bbox,
                    online: up,
                });
            }
        }

        let unplaced: BTreeSet<DeviceId> = doc.unplaced.iter().copied().collect();
        let mut candidates = online.clone();
        candidates.insert(self_id);
        for dev in candidates {
            if seen.contains(&dev) || unplaced.contains(&dev) {
                continue;
            }
            let Some(raw) = detected.get(&dev) else {
                continue;
            };
            let monitors = normalize_detected_monitors(raw);
            let Some(rel_bbox) = relative_bbox(&monitors) else {
                continue;
            };
            any_new_online = true;
            specs.push(DevSpec {
                id: dev,
                monitors,
                rel_bbox,
                old_bbox: None,
                online: true,
            });
        }

        Self {
            specs,
            changed,
            any_new_online,
        }
    }

    fn is_clean(
        &self,
        doc: &LayoutDoc,
        self_id: DeviceId,
        online: &BTreeSet<DeviceId>,
        detected: &Detected,
    ) -> bool {
        if self.any_new_online || !self.changed.is_empty() {
            return false;
        }
        let mut seen = BTreeSet::new();
        if !doc
            .devices
            .iter()
            .all(|ld| seen.insert(ld.device.resolve(self_id)))
        {
            return false;
        }
        let (geom, conflicts) = doc.to_geometry(self_id, online, detected);
        if !conflicts.is_empty() {
            return false;
        }
        let online_placed = self.specs.iter().filter(|s| s.online).count();
        let isolated = online_placed >= 2 && geom.routes().is_empty();
        !(isolated && doc.sync.as_ref().is_some_and(|s| s.auto))
    }
}

/// Bounding box of a saved device, ignoring monitors that can no longer be placed.
fn saved_bbox(ld: &LayoutDevice) -> Option<BBox> {
    let rel = relative_bbox(&valid_stored_monitors(&ld.monitors))?;
    Some(rel.translated(i64::from(ld.x), i64::from(ld.y)))
}

struct Arranger<'a> {
    doc: &'a LayoutDoc,
    self_id: DeviceId,
    survey: &'a Survey,
    edges: TouchedEdges,
    placed: Vec<Placed>,
}

impl<'a> Arranger<'a> {
    fn new(doc: &'a LayoutDoc, self_id: DeviceId, survey: &'a Survey) -> Self {
        Self {
            doc,
            self_id,
            survey,
            edges: TouchedEdges::of(doc, self_id),
            placed: Vec::new(),
        }
    }

    fn put(&mut self, device: DeviceId, at: Placement) {
        self.placed.push(Placed { device, at });
    }

    fn spec(&self, device: DeviceId) -> &'a DevSpec {
        self.survey
            .specs
            .iter()
            .find(|s| s.id == device)
            .expect("placed devices have a spec")
    }

    /// Relation to a placed device in the saved layout. `None` when either is new.
    fn relation(&self, parent: DeviceId, child: &DevSpec) -> Option<Relation> {
        let parent_old = self.spec(parent).old_bbox?;
        Some(
            self.edges
                .relation((parent, parent_old), (child.id, child.old_bbox?)),
        )
    }

    /// Rebuild the saved arrangement outward from the first online device,
    /// attaching the best-related remaining device each time.
    fn place_known_online(&mut self) {
        let specs = &self.survey.specs;
        let mut known = specs
            .iter()
            .filter_map(|s| s.old_bbox.filter(|_| s.online).map(|old| (s, old)));
        let Some((root, old)) = known.next() else {
            return;
        };
        let mut remaining: Vec<&DevSpec> = known.map(|(spec, _)| spec).collect();
        let at = Placement::at(&root.monitors, root.rel_bbox, old.left, old.top);
        self.put(root.id, at);

        while let Some((next, parent, relation)) = self.closest_pair(&remaining) {
            let child = remaining.remove(next);
            let at = self.attach_known(&self.placed[parent], child, relation);
            self.put(child.id, at);
        }
    }

    /// Indices of the remaining device and the placed parent that belong together most.
    fn closest_pair(&self, remaining: &[&DevSpec]) -> Option<(usize, usize, Relation)> {
        let pairs = remaining.iter().enumerate().flat_map(|(child, spec)| {
            (0..self.placed.len()).filter_map(move |parent| {
                let relation = self.relation(self.placed[parent].device, spec)?;
                Some((child, parent, relation))
            })
        });
        pairs.min_by_key(|(_, _, relation)| relation.rank())
    }

    fn attach_known(&self, parent: &Placed, child: &DevSpec, relation: Relation) -> Placement {
        let changed = &self.survey.changed;
        let must_touch = relation.touched
            || changed.contains(&parent.device)
            || changed.contains(&child.id)
            || relation.overlap_broken(parent.at.bbox);
        let gap = if must_touch { 0 } else { relation.gap };
        let attach = relation.attach(parent.at.bbox, gap, must_touch);
        must_touch
            .then(|| self.attach_to_monitor(parent, child, relation, attach.tangent))
            .flatten()
            // Fall back to the parent's bounding box when no monitor pair fits.
            .unwrap_or_else(|| {
                place_relative_to(
                    parent.at.bbox,
                    &child.monitors,
                    child.rel_bbox,
                    attach,
                    &self.placed,
                )
            })
    }

    /// Attach to one of the parent's MONITORS rather than its bounding box. This keeps
    /// a shared edge when the monitors no longer form a rectangle. Only accept a position
    /// that touches the parent on the same side without overlapping another device.
    fn attach_to_monitor(
        &self,
        parent: &Placed,
        child: &DevSpec,
        relation: Relation,
        tangent: i64,
    ) -> Option<Placement> {
        let side = relation.side;
        let (parent_old, child_old) = (relation.parent, relation.child);
        let parent_monitors = &self.spec(parent.device).monitors;
        let parent_rects = &parent.at.rects;
        let child_rects = global_monitor_rects(0, 0, &child.monitors);
        let touched = self.edges.get(parent.device, child.id);

        let (parent_span, child_span) = (parent_old.span(side), child_old.span(side));
        let parent_order = anchor_order(
            parent_monitors,
            parent_rects,
            touched.map(|t| t.source.as_str()),
            side,
            (tangent, tangent + (child_span.1 - child_span.0)),
        );
        let child_start = child.rel_bbox.span(side).0 - child_span.0;
        let child_order = anchor_order(
            &child.monitors,
            &child_rects,
            touched.map(|t| t.destination.as_str()),
            opposite(side),
            (child_start + parent_span.0, child_start + parent_span.1),
        );
        // If the monitor that shared the edge is gone, its old position still sets the
        // offset. A replacement that never shared the edge cannot.
        let old_span = |device, touched: Option<&str>, monitors: &[LayoutMonitor], i: usize| {
            touched
                .filter(|id| !monitors.iter().any(|m| m.id == *id))
                .and_then(|id| self.saved_monitor(device, id))
                .or_else(|| self.saved_monitor(device, &monitors[i].id))
                .map(|rect| rect.span(side))
        };

        for &p in &parent_order {
            for &c in &child_order {
                let parent_was = old_span(
                    parent.device,
                    touched.map(|t| t.source.as_str()),
                    parent_monitors,
                    p,
                )
                .unwrap_or(parent_span);
                let child_was = old_span(
                    child.id,
                    touched.map(|t| t.destination.as_str()),
                    &child.monitors,
                    c,
                )
                .unwrap_or(child_span);
                let attach = Attach {
                    side,
                    tangent: parent_rects[p].span(side).0 + (child_was.0 - parent_was.0),
                    gap: 0,
                    must_touch: true,
                    min_overlap: shared_len(parent_was, child_was).max(1),
                };
                let mut at = place_relative_to(
                    parent_rects[p],
                    &child.monitors,
                    child_rects[c],
                    attach,
                    &self.placed,
                );
                let touches = at
                    .rects
                    .iter()
                    .any(|c| parent_rects.iter().any(|p| p.touches(*c, side)));
                if touches && !at.collides(&self.placed) {
                    // The position was computed for one monitor. Report the whole device.
                    at.bbox = child.rel_bbox.translated(i64::from(at.x), i64::from(at.y));
                    return Some(at);
                }
            }
        }
        None
    }

    /// Position of one monitor in the saved layout.
    fn saved_monitor(&self, device: DeviceId, id: &str) -> Option<BBox> {
        let ld = self
            .doc
            .devices
            .iter()
            .find(|d| d.device.resolve(self.self_id) == device)?;
        let m = ld.monitors.iter().find(|m| m.id == id)?;
        global_monitor_rects(ld.x, ld.y, std::slice::from_ref(m)).pop()
    }

    /// Add newly detected devices to the right, this computer first and then by ID.
    fn place_new_online(&mut self) {
        let mut new: Vec<&DevSpec> = self
            .survey
            .specs
            .iter()
            .filter(|s| s.online && s.old_bbox.is_none())
            .collect();
        new.sort_by_key(|s| (s.id != self.self_id, s.id));
        for spec in new {
            let at = place_beside_rightmost(&spec.monitors, spec.rel_bbox, &self.placed)
                .unwrap_or_else(|| Placement::at(&spec.monitors, spec.rel_bbox, 0, 0));
            self.put(spec.id, at);
        }
    }

    /// Leave offline devices where they were unless an online display now covers them.
    fn place_offline(&mut self) {
        for spec in &self.survey.specs {
            let Some(old) = spec.old_bbox.filter(|_| !spec.online) else {
                continue;
            };
            let kept = Placement::at(&spec.monitors, spec.rel_bbox, old.left, old.top);
            let at = if kept.collides(&self.placed) {
                self.move_offline(spec)
            } else {
                kept
            };
            self.put(spec.id, at);
        }
    }

    fn move_offline(&self, spec: &DevSpec) -> Placement {
        let nearest = self
            .placed
            .iter()
            .filter_map(|p| Some((p.at.bbox, self.relation(p.device, spec)?)))
            .min_by_key(|(_, relation)| relation.rank());
        match nearest {
            Some((parent, relation)) => place_relative_to(
                parent,
                &spec.monitors,
                spec.rel_bbox,
                relation.attach(parent, 0, relation.touched),
                &self.placed,
            ),
            None => place_after_all(&spec.monitors, spec.rel_bbox, &self.placed),
        }
    }

    fn into_doc(self, online: &BTreeSet<DeviceId>, detected: &Detected) -> LayoutDoc {
        let positions: BTreeMap<DeviceId, (i32, i32)> = self
            .placed
            .iter()
            .map(|p| (p.device, (p.at.x, p.at.y)))
            .collect();
        let devices = self
            .survey
            .specs
            .iter()
            .filter_map(|spec| {
                let &(x, y) = positions.get(&spec.id)?;
                Some(LayoutDevice {
                    device: if spec.id == self.self_id {
                        DeviceRef::SelfDevice
                    } else {
                        DeviceRef::Peer(spec.id)
                    },
                    x,
                    y,
                    monitors: spec.monitors.clone(),
                })
            })
            .collect();
        let still_unplaced = |um: &&UnplacedMonitor| {
            let dev = um.device.resolve(self.self_id);
            let placed = positions.contains_key(&dev)
                && self.spec(dev).monitors.iter().any(|m| m.id == um.id);
            if placed {
                return false;
            }
            let up = dev == self.self_id || online.contains(&dev);
            // Forget a monitor only when its device is online and no longer reports it.
            !up || detected
                .get(&dev)
                .is_none_or(|monitors| monitors.iter().any(|m| m.id == um.id))
        };

        LayoutDoc {
            version: self.doc.version,
            devices,
            unplaced: self
                .doc
                .unplaced
                .iter()
                .copied()
                .filter(|d| !positions.contains_key(d))
                .collect(),
            unplaced_monitors: self
                .doc
                .unplaced_monitors
                .iter()
                .filter(still_unplaced)
                .cloned()
                .collect(),
            sync: self.doc.sync.clone(),
        }
    }
}

/// Heal and arrange a layout so that no displays overlap, newly detected online
/// devices are connected, and monitor changes preserve shared edges.
///
/// Returns `None` when the document is already clean.
pub fn smart_reconcile(
    doc: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
) -> Option<LayoutDoc> {
    let survey = Survey::of(doc, self_id, online, detected);
    if survey.specs.is_empty() || survey.is_clean(doc, self_id, online, detected) {
        return None;
    }

    // Order matters: each step treats the devices placed before it as fixed.
    let mut arranger = Arranger::new(doc, self_id, &survey);
    arranger.place_known_online();
    arranger.place_new_online();
    arranger.place_offline();

    let result = arranger.into_doc(online, detected);
    (!docs_structurally_equal(doc, &result)).then_some(result)
}

/// Merge an `incoming` layout with the local topology. In a star or chain, a peer may
/// not know some local devices, such as this computer or a third peer connected to it.
pub fn smart_merge_incoming(
    local: &LayoutDoc,
    incoming: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
) -> LayoutDoc {
    let mut merged = incoming.clone();
    add_missing_devices(&mut merged, local, self_id, online, detected);
    match smart_reconcile(&merged, self_id, online, detected) {
        Some(healed) => LayoutDoc {
            sync: incoming.sync.clone(),
            ..healed
        },
        None => merged,
    }
}

/// Add online local devices that `merged` does not mention, next to the device
/// they were closest to in the `local` layout.
fn add_missing_devices(
    merged: &mut LayoutDoc,
    local: &LayoutDoc,
    self_id: DeviceId,
    online: &BTreeSet<DeviceId>,
    detected: &Detected,
) {
    let mentioned: BTreeSet<DeviceId> = merged
        .devices
        .iter()
        .map(|d| d.device.resolve(self_id))
        .chain(merged.unplaced.iter().copied())
        .collect();
    let missing: Vec<&LayoutDevice> = local
        .devices
        .iter()
        .filter(|ld| {
            let dev = ld.device.resolve(self_id);
            (dev == self_id || online.contains(&dev)) && !mentioned.contains(&dev)
        })
        .collect();
    if missing.is_empty() {
        return;
    }

    let mut placed: Vec<Placed> = merged
        .devices
        .iter()
        .filter_map(|d| {
            Some(Placed {
                device: d.device.resolve(self_id),
                at: Placement {
                    x: d.x,
                    y: d.y,
                    bbox: saved_bbox(d)?,
                    rects: global_monitor_rects(d.x, d.y, &valid_stored_monitors(&d.monitors)),
                },
            })
        })
        .collect();
    let local_boxes: BTreeMap<DeviceId, BBox> = local
        .devices
        .iter()
        .filter_map(|d| Some((d.device.resolve(self_id), saved_bbox(d)?)))
        .collect();
    let edges = TouchedEdges::of(local, self_id);

    for ld in missing {
        let device = ld.device.resolve(self_id);
        let monitors = detected
            .get(&device)
            .map(|raw| normalize_detected_monitors(raw))
            .filter(|monitors| !monitors.is_empty())
            .unwrap_or_else(|| valid_stored_monitors(&ld.monitors));
        let Some(rel_bbox) = relative_bbox(&monitors) else {
            continue;
        };
        let nearest = placed
            .iter()
            .filter_map(|p| {
                let parent_old = *local_boxes.get(&p.device)?;
                let child_old = *local_boxes.get(&device)?;
                let relation = edges.relation((p.device, parent_old), (device, child_old));
                Some((p.at.bbox, relation))
            })
            .min_by_key(|(_, relation)| relation.rank());
        let at = match nearest {
            Some((parent, relation)) => place_relative_to(
                parent,
                &monitors,
                rel_bbox,
                relation.attach(parent, 0, true),
                &placed,
            ),
            None => {
                place_beside_rightmost(&monitors, rel_bbox, &placed).unwrap_or_else(|| Placement {
                    x: ld.x,
                    y: ld.y,
                    bbox: rel_bbox.translated(i64::from(ld.x), i64::from(ld.y)),
                    rects: global_monitor_rects(ld.x, ld.y, &monitors),
                })
            }
        };
        merged.devices.push(LayoutDevice {
            device: ld.device,
            x: at.x,
            y: at.y,
            monitors,
        });
        placed.push(Placed { device, at });
    }
}
