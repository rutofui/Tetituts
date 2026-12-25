//! Automatic layout synchronization and smart edge routing.
//!
//! This module is PURE and does not need the `net` feature. It compiles with `layout`
//! and `layout_doc`, so tests are deterministic and need no I/O or network.
//! `reconcile` arranges devices using the geometry in `placement`.

mod placement;
mod reconcile;

pub use reconcile::{smart_merge_incoming, smart_reconcile};

use crate::layout_doc::{
    DeviceRef, LayoutDevice, LayoutDoc, LayoutMonitor, LayoutSyncMeta, UnplacedMonitor,
};
use crate::proto::{
    DeviceId, LayoutDeviceWire, LayoutMonitorWire, Message, UnplacedMonitorWire,
    MAX_LAYOUT_DEVICES, MAX_LAYOUT_UNPLACED_MONITORS, MAX_MONITORS, MAX_MONITOR_ID_BYTES,
};
use std::collections::BTreeSet;

/// Strict total order that decides which layout wins when devices synchronize,
/// so that any number of devices converge without loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LayoutRank {
    pub tier: u8,
    pub primary: u64,
    pub secondary: u64,
    pub tertiary: u64,
    pub origin: DeviceId,
}

/// Rank a layout for synchronization conflicts:
/// - `tier = 3`: explicit user layout (`revision > 0 && !auto`)
/// - `tier = 2`: manual layout saved before sync metadata existed (`sync: None` or `revision == 0 && !auto`, with devices)
/// - `tier = 1`: automatic layout (`auto == true`, with devices)
/// - `tier = 0`: empty or not placed yet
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

/// Compare two layouts by structure, ignoring `sync` metadata.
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

/// Convert a local layout (`DeviceRef::SelfDevice`) to `Message::LayoutSync`
/// with canonical device IDs and the K-2 field limits.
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

/// Convert `Message::LayoutSync` from the network to a local layout, mapping this
/// device's own ID back to `DeviceRef::SelfDevice`.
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

#[cfg(test)]
mod tests;
