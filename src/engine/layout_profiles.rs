//! Adaptive layout profiles are local to the current application profile.
//! Snapshot geometry is a starting point, never a source of monitor availability,
//! permissions or synchronization rank.
use super::*;
use crate::proto::{MAX_LAYOUT_DEVICES, MAX_LAYOUT_UNPLACED_MONITORS};

use api::MAX_LAYOUT_PROFILES as CAPACITY;
type Key = BTreeMap<DeviceRef, BTreeSet<String>>;

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_MONITOR_ID_BYTES
}

// IDs are only unique within a device. Ignore enumeration order, primary,
// resolution, scale and desktop origin. The live OS supplies those on recall.
fn key(doc: &LayoutDoc) -> Option<Key> {
    if doc.devices.len() > MAX_LAYOUT_DEVICES
        || doc.unplaced.len() > MAX_LAYOUT_DEVICES
        || doc.unplaced_monitors.len() > MAX_LAYOUT_UNPLACED_MONITORS
    {
        return None;
    }
    let mut key = Key::new();
    for device in &doc.devices {
        let mut ids = BTreeSet::new();
        for mon in &device.monitors {
            if mon.w == 0 || mon.h == 0 || !valid_id(&mon.id) || !ids.insert(mon.id.clone()) {
                return None;
            }
        }
        if key.insert(device.device, ids).is_some() {
            return None;
        }
    }
    for mon in &doc.unplaced_monitors {
        if !valid_id(&mon.id) || !key.entry(mon.device).or_default().insert(mon.id.clone()) {
            return None;
        }
    }
    if !key.contains_key(&DeviceRef::SelfDevice)
        || key.len() > MAX_LAYOUT_DEVICES
        || key
            .values()
            .any(|ids| ids.is_empty() || ids.len() > MAX_MONITORS)
    {
        return None;
    }
    Some(key)
}

type Detected = BTreeMap<DeviceId, Vec<MonitorInfo>>;

fn with_live(mut key: Key, me: DeviceId, detected: &Detected) -> Option<Key> {
    // An offline peer keeps its last known monitors. An empty enumeration
    // during a dock transition is not a new display configuration.
    for (&id, monitors) in detected {
        let device = if id == me {
            DeviceRef::SelfDevice
        } else {
            DeviceRef::Peer(id)
        };
        if monitors.is_empty() || monitors.len() > MAX_MONITORS {
            return None;
        }
        let mut ids = BTreeSet::new();
        for m in monitors {
            if !valid_id(&m.id) || m.w == 0 || m.h == 0 || !ids.insert(m.id.clone()) {
                return None;
            }
        }
        key.insert(device, ids);
    }
    Some(key)
}

#[derive(Clone, Default)]
pub(super) struct Profiles {
    // Oldest first. Only the active document is ever sent to a peer.
    pub(super) saved: Vec<LayoutDoc>,
    restored: bool,
    pub(super) status: Option<api::LayoutProfileView>,
}

impl Profiles {
    pub(super) fn load(saved: Vec<LayoutDoc>, active: &LayoutDoc) -> Self {
        let mut profiles = Self::default();
        for doc in saved.iter().rev().take(CAPACITY).rev() {
            profiles.remember(doc);
        }
        // Migrate a pre-profile manual arrangement before the very first
        // startup reconciliation, even if the laptop is now undocked.
        if profiles.saved.is_empty() && !active.sync.as_ref().is_some_and(|s| s.auto) {
            profiles.remember(active);
        }
        profiles.update_status(active);
        profiles
    }

    fn index(&self, target: &Key) -> Option<usize> {
        self.saved
            .iter()
            .position(|doc| key(doc).as_ref() == Some(target))
    }

    fn remember(&mut self, doc: &LayoutDoc) {
        let Some(target) = key(doc) else { return };
        if let Some(i) = self.index(&target) {
            self.saved.remove(i);
        }
        if self.saved.len() == CAPACITY {
            self.saved.remove(0);
        }
        let mut snapshot = doc.clone();
        snapshot.sync = None;
        self.saved.push(snapshot);
    }

    pub(super) fn applied(&mut self, doc: &LayoutDoc, me: DeviceId, detected: &Detected) {
        self.restored = false;
        if let Some(ids) = key(doc) {
            if with_live(ids.clone(), me, detected) == Some(ids) {
                self.remember(doc);
            }
        }
    }

    // Only switch on an actual change of hardware. Repeated notifications,
    // reconnects and ordinary edits must not replay a stale snapshot.
    pub(super) fn switch(
        &mut self,
        current: &LayoutDoc,
        me: DeviceId,
        detected: &Detected,
    ) -> Option<LayoutDoc> {
        let old = key(current)?;
        let next = with_live(old.clone(), me, detected)?;
        if old == next {
            return None;
        }
        let found = self.index(&next).map(|i| self.saved.remove(i));
        // Capture the arrangement that actually won synchronization, including
        // edits made on a different computer while this one was offline.
        if old.keys().eq(next.keys()) {
            self.remember(current);
        }
        self.restored = found.is_some();
        if let Some(doc) = &found {
            if self.saved.len() == CAPACITY {
                self.saved.remove(0);
            }
            self.saved.push(doc.clone());
        }
        found
    }

    pub(super) fn received(
        &mut self,
        current: &LayoutDoc,
        incoming: &LayoutDoc,
        merged: &LayoutDoc,
        me: DeviceId,
        detected: &Detected,
    ) {
        if !layout_sync::docs_structurally_equal(current, merged) {
            self.restored = false;
        }
        // An incoming arrangement can arrive before this peer has locally
        // reflowed. Preserve the previous configuration in that case too.
        if let (Some(old), Some(new)) = (key(current), key(merged)) {
            if old != new && old.keys().eq(new.keys()) {
                self.remember(current);
            }
        }
        // Only a winning manual arrangement that matches the live hardware
        // may update a preference. Never save a translated stale message.
        if !incoming.sync.as_ref().is_some_and(|s| s.auto)
            && layout_sync::docs_structurally_equal(merged, incoming)
            && !self.restored
        {
            self.applied(merged, me, detected);
        }
    }

    // Snapshot production is frequent. Recompute profile status only at
    // commit time rather than scanning every saved layout on every frame.
    pub(super) fn update_status(&mut self, active: &LayoutDoc) {
        self.status = key(active).map(|ids| {
            let remembered = self.index(&ids).is_some();
            api::LayoutProfileView {
                count: self.saved.len(),
                remembered,
                restored: self.restored && remembered,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_doc::{LayoutDevice, LayoutMonitor};
    use crate::testkit::misc::monitor;

    const ME: DeviceId = [3; 32];
    const PEER: DeviceId = [4; 32];

    fn doc(id: &str, x: i32) -> LayoutDoc {
        LayoutDoc {
            devices: vec![LayoutDevice {
                device: DeviceRef::SelfDevice,
                x,
                y: 0,
                monitors: vec![LayoutMonitor {
                    id: id.into(),
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 600,
                }],
            }],
            ..LayoutDoc::empty()
        }
    }

    fn detected(id: &str) -> Detected {
        BTreeMap::from([(ME, vec![monitor(id, 0, 0, 800, 600, true)])])
    }

    #[test]
    fn migration_ignores_stale_rank_and_replaces_only_the_active_combination() {
        let mut first = doc("internal", 15);
        first.sync = Some(LayoutSyncMeta {
            revision: 100,
            origin: ME,
            auto: false,
            updated_at_ms: 5,
        });
        let mut profiles = Profiles::load(vec![], &first);
        assert_eq!(profiles.saved, [doc("internal", 15)]);
        profiles.applied(&doc("dock", 10), ME, &detected("dock"));
        profiles.applied(&doc("dock", 20), ME, &detected("dock"));
        profiles.applied(&doc("internal", 0), ME, &detected("dock"));
        assert_eq!(profiles.saved.len(), 2);
        assert_eq!(
            profiles.switch(&first, ME, &detected("dock")),
            Some(doc("dock", 20))
        );
        assert_eq!(
            profiles.switch(&doc("dock", 20), ME, &detected("internal")),
            Some(doc("internal", 15))
        );
    }

    #[test]
    fn disconnected_peer_keeps_its_ids_and_enumeration_order_does_not_switch_profiles() {
        let mut single = doc("a", 0);
        let mut peer = doc("a", 800).devices.remove(0);
        peer.device = DeviceRef::Peer(PEER);
        single.devices.push(peer);
        let mut extended = single.clone();
        extended.devices[0].monitors.push(LayoutMonitor {
            id: "b".into(),
            x: 800,
            y: 0,
            w: 800,
            h: 600,
        });
        extended.devices[1].x = 1600;
        let mut profiles = Profiles::load(vec![single.clone(), extended.clone()], &single);
        let mut live = detected("b");
        live.get_mut(&ME)
            .unwrap()
            .push(monitor("a", -800, 0, 800, 600, false));
        assert_eq!(profiles.switch(&single, ME, &live), Some(extended.clone()));
        live.get_mut(&ME).unwrap().reverse();
        live.get_mut(&ME).unwrap()[0].scale_milli = 1500;
        live.get_mut(&ME).unwrap()[1].w = 1200;
        assert_eq!(profiles.switch(&extended, ME, &live), None);
        live.insert(PEER, vec![monitor("changed", 0, 0, 800, 600, true)]);
        assert_eq!(profiles.switch(&single, ME, &live), None);
    }

    #[test]
    fn incomplete_or_ambiguous_enumerations_do_not_evict_good_profiles() {
        let old = doc("panel", 0);
        let mut profiles = Profiles::load(vec![doc("", 1), old.clone()], &old);
        let before = profiles.saved.clone();
        let m = monitor("dock", 0, 0, 800, 600, true);
        for list in [
            vec![],
            vec![m.clone(), m],
            vec![monitor("dock", 0, 0, 0, 600, true)],
        ] {
            assert_eq!(
                profiles.switch(&old, ME, &BTreeMap::from([(ME, list)])),
                None
            );
            assert_eq!(profiles.saved, before);
        }
    }

    #[test]
    fn history_is_bounded_and_usage_refreshes_recency() {
        let mut profiles = Profiles::default();
        for n in 0..CAPACITY {
            profiles.remember(&doc(&n.to_string(), 0));
        }
        let old = doc("2", 0);
        assert!(profiles.switch(&old, ME, &detected("0")).is_some());
        profiles.remember(&doc("new", 1));
        assert_eq!(profiles.saved.len(), CAPACITY);
        assert!(profiles.saved.contains(&doc("0", 0)));
        assert!(!profiles.saved.contains(&doc("1", 0)));
    }
}
