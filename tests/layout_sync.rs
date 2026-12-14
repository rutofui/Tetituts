//! Tes integrasi sinkronisasi tata letak otomatis & smart routing + pemulihan capture macOS.
#![cfg(feature = "net")]

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tetituts::engine::api::{
    EngineCommand as Cmd, EngineConfig, EngineEvent, LayoutDoc, LayoutSyncMeta, Reply,
};
use tetituts::engine::net::{BindMode, NetTuning};
use tetituts::engine::{start_with, EngineEnv};
use tetituts::identity::Identity;
use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutMonitor};
use tetituts::ports::{
    Adapters, Barrier, CaptureControl, CaptureMode, Captured, Chord, InputSource, OsPermissions,
    PermKind, PermState, PermStatus, SourceCaps,
};
use tetituts::proto::{DeviceId, Perms};
use tetituts::testkit::misc::monitor;
use tetituts::testkit::net::*;
use tetituts::testkit::{ManualClock, ManualSession, MemoryClipboard, NoPower, RecordingSink};

const WAIT: Duration = Duration::from_secs(6);
const QUIET: Duration = Duration::from_millis(300);

fn pair_layout(a: &TestPeer, b: &TestPeer) {
    pair_with(
        a,
        b,
        PairOpts {
            host_perms: control(),
            guest_perms: control(),
            make_controller: true,
            ..Default::default()
        },
    );
}

#[test]
fn sender_grant_alone_cannot_replace_local_layout() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    pair(&a, &b, control(), true);
    wait_session(&a, &b);
    assert!(poll_until(WAIT, || canonical(&a).devs.len() == 2));
    let Reply::Layout { mut doc, .. } = a.call_ok(Cmd::GetLayout) else {
        panic!()
    };
    doc.devices[1].x = -3500;
    a.call_ok(Cmd::ApplyLayout(doc));
    assert!(never(QUIET, || canonical(&b)
        .sync
        .is_some_and(|m| !m.auto && m.origin == a.id)));
}

fn control() -> Perms {
    Perms {
        control: true,
        ..Perms::default()
    }
}

type CanonDev = (DeviceId, i32, i32, Vec<(String, i32, i32, u32, u32)>);

struct CanonLayout {
    devs: Vec<CanonDev>,
    routes: usize,
    conflicts: usize,
    sync: Option<LayoutSyncMeta>,
}

fn canonical(peer: &TestPeer) -> CanonLayout {
    let Reply::Layout {
        doc,
        routes,
        conflicts,
        ..
    } = peer.call_ok(Cmd::GetLayout)
    else {
        panic!("expected Reply::Layout");
    };
    let mut devs: Vec<CanonDev> = doc
        .devices
        .into_iter()
        .map(|d| {
            let mons = d
                .monitors
                .into_iter()
                .map(|m| (m.id, m.x, m.y, m.w, m.h))
                .collect();
            (d.device.resolve(peer.id), d.x, d.y, mons)
        })
        .collect();
    devs.sort_by_key(|d| d.0);
    CanonLayout {
        devs,
        routes: routes.len(),
        conflicts: conflicts.len(),
        sync: doc.sync,
    }
}

fn never(window: Duration, mut cond: impl FnMut() -> bool) -> bool {
    !poll_until(window, &mut cond)
}

#[test]
fn initial_auto_placement_and_sync_between_two_devices() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    pair_layout(&a, &b);
    wait_session(&a, &b);

    assert!(
        poll_until(WAIT, || {
            let ca = canonical(&a);
            let cb = canonical(&b);
            ca.devs.len() == 2
                && cb.devs.len() == 2
                && ca.conflicts == 0
                && cb.conflicts == 0
                && ca.routes >= 1
                && cb.routes >= 1
                && ca.devs == cb.devs
                && ca.sync.as_ref().is_some_and(|s| s.auto)
                && cb.sync == ca.sync
        }),
        "A dan B harus otomatis menyusun & menyinkronkan tata letak"
    );

    let baseline = canonical(&a).devs;
    assert!(never(QUIET, || canonical(&a).devs != baseline
        || canonical(&b).devs != baseline));
}

#[test]
fn manual_apply_layout_syncs_bidirectionally() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    pair_layout(&a, &b);
    wait_session(&a, &b);

    assert!(poll_until(WAIT, || {
        let ca = canonical(&a);
        let cb = canonical(&b);
        ca.devs.len() == 2 && ca.devs == cb.devs
    }));

    // A menerapkan tata letak eksplisit: B di KIRI A.
    let doc_left = LayoutDoc {
        devices: vec![
            LayoutDevice {
                device: DeviceRef::SelfDevice,
                x: 0,
                y: 0,
                monitors: vec![LayoutMonitor {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            },
            LayoutDevice {
                device: DeviceRef::Peer(b.id),
                x: -1920,
                y: 0,
                monitors: vec![LayoutMonitor {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            },
        ],
        ..LayoutDoc::empty()
    };
    let Reply::Layout { doc: edit_base, .. } = b.call_ok(Cmd::GetLayout) else {
        panic!("expected layout");
    };
    a.call_ok(Cmd::ApplyLayout(doc_left));

    assert!(
        poll_until(WAIT, || {
            let ca = canonical(&a);
            let cb = canonical(&b);
            let b_entry = cb.devs.iter().find(|d| d.0 == b.id);
            let a_entry = cb.devs.iter().find(|d| d.0 == a.id);
            ca.devs == cb.devs
                && cb.conflicts == 0
                && cb.sync.as_ref().is_some_and(|s| !s.auto)
                && b_entry.is_some_and(|d| d.1 == -1920 && d.2 == 0)
                && a_entry.is_some_and(|d| d.1 == 0 && d.2 == 0)
        }),
        "ApplyLayout dari A harus tersinkron ke B"
    );

    // Sekarang B memindahkan A ke ATAS B dan menerapkan dari sisi B.
    let rev_before = canonical(&b).sync.map_or(0, |s| s.revision);
    let doc_above = LayoutDoc {
        devices: vec![
            LayoutDevice {
                device: DeviceRef::SelfDevice,
                x: 0,
                y: 0,
                monitors: vec![LayoutMonitor {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            },
            LayoutDevice {
                device: DeviceRef::Peer(a.id),
                x: 0,
                y: -1080,
                monitors: vec![LayoutMonitor {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            },
        ],
        ..LayoutDoc::empty()
    };
    let Reply::Layout { doc: latest, .. } = b.call_ok(Cmd::GetLayout) else {
        panic!("expected layout");
    };
    let mut same_revision = latest.clone();
    same_revision.devices[0].x += 1;
    let mut legacy = latest.clone();
    legacy.sync = None;
    let source_before = a.store.persisted().layout;
    for base in [edit_base, same_revision, legacy] {
        let error = b
            .call(Cmd::ApplyLayoutIfCurrent {
                base,
                base_detected: None,
                doc: doc_above.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code, "layout_conflict");
        assert_eq!(b.store.persisted().layout.as_ref(), Some(&latest));
    }
    assert!(never(QUIET, || a.store.persisted().layout != source_before));
    b.call_ok(Cmd::ApplyLayoutIfCurrent {
        base: latest,
        base_detected: None,
        doc: doc_above,
    });

    assert!(
        poll_until(WAIT, || {
            let ca = canonical(&a);
            let cb = canonical(&b);
            let a_entry = ca.devs.iter().find(|d| d.0 == a.id);
            let b_entry = ca.devs.iter().find(|d| d.0 == b.id);
            ca.devs == cb.devs
                && ca.conflicts == 0
                && ca
                    .sync
                    .as_ref()
                    .is_some_and(|s| !s.auto && s.revision > rev_before)
                && a_entry.is_some_and(|d| d.1 == 0 && d.2 == -1080)
                && b_entry.is_some_and(|d| d.1 == 0 && d.2 == 0)
        }),
        "ApplyLayout dari B harus tersinkron balik ke A"
    );
}

#[test]
fn changing_only_detected_monitors_conflicts_with_an_open_editor() {
    // No peers or placed devices: a monitor hotplug updates detection without
    // changing the legacy layout document or its sync metadata.
    let p = TestPeer::new("solo");
    let Reply::Layout {
        doc: base,
        detected,
        ..
    } = p.call_ok(Cmd::GetLayout)
    else {
        panic!("expected layout");
    };
    let writes = p.store.save_layout_calls();
    p.monitors
        .set(vec![monitor("replacement", 0, 0, 2560, 1440, true)]);
    let state = p.expect_state("detected monitor changed", |s| {
        s.layout.detected != detected
    });
    assert_eq!(state.layout.doc, base);
    let err = p
        .call(Cmd::ApplyLayoutIfCurrent {
            base: base.clone(),
            base_detected: Some(detected),
            doc: base.clone(),
        })
        .unwrap_err();
    assert_eq!(err.code, "layout_conflict");
    assert_eq!(p.store.save_layout_calls(), writes);
    p.call_ok(Cmd::ApplyLayoutIfCurrent {
        base: base.clone(),
        base_detected: Some(state.layout.detected),
        doc: base,
    });
}

#[test]
fn offline_editor_commits_converge_after_reconnect() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    pair_layout(&a, &b);
    wait_session(&a, &b);
    assert!(poll_until(WAIT, || {
        let ca = canonical(&a);
        ca.devs.len() == 2 && ca.devs == canonical(&b).devs
    }));
    for (p, other) in [(&a, &b), (&b, &a)] {
        p.call_ok(Cmd::SetPeerOptions {
            peer: other.id,
            auto_connect: false,
            swap_ctrl_cmd: false,
        });
    }
    a.call_ok(Cmd::Disconnect { peer: b.id });
    for (p, position) in [(&a, -1920), (&b, 3840)] {
        p.expect_state("offline", |s| s.peers.iter().all(|peer| !peer.online));
        let Reply::Layout {
            doc: base,
            detected,
            ..
        } = p.call_ok(Cmd::GetLayout)
        else {
            panic!("expected layout");
        };
        let mut doc = base.clone();
        doc.devices
            .iter_mut()
            .find(|d| d.device != DeviceRef::SelfDevice)
            .unwrap()
            .x = position;
        p.call_ok(Cmd::ApplyLayoutIfCurrent {
            base,
            base_detected: Some(detected),
            doc,
        });
    }
    let choices = [canonical(&a), canonical(&b)];
    assert_ne!(choices[0].devs, choices[1].devs);
    a.call_ok(Cmd::Connect { peer: b.id });
    b.call_ok(Cmd::Connect { peer: a.id });
    wait_session(&a, &b);
    assert!(poll_until(WAIT, || {
        let ca = canonical(&a);
        let cb = canonical(&b);
        ca.devs == cb.devs
            && ca.sync == cb.sync
            && choices
                .iter()
                .any(|c| c.devs == ca.devs && c.sync == ca.sync)
    }));
}

#[test]
fn star_topology_three_devices_converge_without_loop() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    let c = TestPeer::new("C");

    pair_layout(&a, &b);
    wait_session(&a, &b);
    pair_layout(&b, &c);
    wait_session(&b, &c);

    assert!(
        poll_until(Duration::from_secs(8), || {
            let ca = canonical(&a);
            let cb = canonical(&b);
            let cc = canonical(&c);
            ca.devs.len() == 3
                && cb.devs.len() == 3
                && cc.devs.len() == 3
                && ca.conflicts == 0
                && cb.conflicts == 0
                && cc.conflicts == 0
                && cb.routes >= 2
                && ca.devs == cb.devs
                && cb.devs == cc.devs
        }),
        "3 perangkat dalam topologi bintang A-B-C harus konvergen tanpa konflik"
    );

    let settled = canonical(&b).devs;
    assert!(never(QUIET, || {
        canonical(&a).devs != settled
            || canonical(&b).devs != settled
            || canonical(&c).devs != settled
    }));
}

#[test]
fn monitor_change_triggers_smart_reflow_and_sync() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    pair_layout(&a, &b);
    wait_session(&a, &b);

    assert!(poll_until(WAIT, || {
        let ca = canonical(&a);
        let cb = canonical(&b);
        ca.devs.len() == 2 && ca.devs == cb.devs
    }));

    // Atur tata letak deterministik: A di (0, 0), B di (1920, 0) tepat di kanan A.
    let initial = LayoutDoc {
        devices: vec![
            LayoutDevice {
                device: DeviceRef::SelfDevice,
                x: 0,
                y: 0,
                monitors: vec![LayoutMonitor {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            },
            LayoutDevice {
                device: DeviceRef::Peer(b.id),
                x: 1920,
                y: 0,
                monitors: vec![LayoutMonitor {
                    id: "m0".into(),
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                }],
            },
        ],
        ..LayoutDoc::empty()
    };
    a.call_ok(Cmd::ApplyLayout(initial));
    assert!(poll_until(WAIT, || canonical(&b).devs == canonical(&a).devs));

    // Monitor A melebar menjadi 2560x1440: B harus bergeser ke x=2560 tanpa bertumpuk, dan tersinkron ke B.
    a.monitors.set(vec![monitor("m0", 0, 0, 2560, 1440, true)]);

    assert!(
        poll_until(WAIT, || {
            let ca = canonical(&a);
            let cb = canonical(&b);
            let a_at_b = cb.devs.iter().find(|d| d.0 == a.id);
            let b_at_b = cb.devs.iter().find(|d| d.0 == b.id);
            ca.conflicts == 0
                && cb.conflicts == 0
                && ca.routes >= 1
                && cb.routes >= 1
                && ca.devs == cb.devs
                && a_at_b.is_some_and(|d| d.3.first().is_some_and(|m| m.3 == 2560 && m.4 == 1440))
                && b_at_b.is_some_and(|d| d.1 == 2560)
        }),
        "perubahan resolusi A harus menggeser B secara cerdas dan tersinkron ke B"
    );
}

struct TogglePerms {
    granted: Arc<AtomicBool>,
}

impl OsPermissions for TogglePerms {
    fn status(&self) -> PermStatus {
        if self.granted.load(Ordering::Acquire) {
            PermStatus::uniform(PermState::Granted)
        } else {
            PermStatus {
                post_events: PermState::Granted,
                listen_events: PermState::Denied,
                accessibility: PermState::Granted,
                local_network: PermState::Granted,
                bluetooth: PermState::Granted,
                pasteboard: PermState::Granted,
            }
        }
    }

    fn request(&self, _which: PermKind) -> io::Result<()> {
        Ok(())
    }
}

struct DummyCapCtrl;

impl CaptureControl for DummyCapCtrl {
    fn set_mode(&self, _mode: CaptureMode) -> io::Result<()> {
        Ok(())
    }
    fn set_barriers(&self, _rev: u32, _barriers: &[Barrier]) -> io::Result<()> {
        Ok(())
    }
    fn release(&self, _activation: Option<u64>, _at: Option<(i32, i32)>) -> io::Result<()> {
        Ok(())
    }
    fn warp(&self, _x: i32, _y: i32) -> io::Result<()> {
        Ok(())
    }
    fn any_held(&self) -> io::Result<bool> {
        Ok(false)
    }
    fn set_chord(&self, _chord: &Chord) -> io::Result<()> {
        Ok(())
    }
    fn set_watchdog(&self, _max: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
    fn stop(self: Box<Self>) {}
}

struct RecoverableSource {
    granted: Arc<AtomicBool>,
    starts: Arc<AtomicU32>,
    _tx_keep: Mutex<Option<SyncSender<Captured>>>,
}

impl InputSource for RecoverableSource {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            pointer_observe: true,
            barriers: false,
        }
    }

    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        if !self.granted.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "input monitoring denied",
            ));
        }
        *self._tx_keep.lock().unwrap() = Some(events);
        Ok(Box::new(DummyCapCtrl))
    }
}

fn next_matching(rx: &Receiver<EngineEvent>, mut pred: impl FnMut(&EngineEvent) -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(200)) {
            if pred(&ev) {
                return true;
            }
        }
    }
    false
}

#[test]
fn capture_start_failed_permission_denied_auto_recovers_on_grant() {
    let granted = Arc::new(AtomicBool::new(false));
    let starts = Arc::new(AtomicU32::new(0));
    let clock = Arc::new(ManualClock::new());

    let adapters = Adapters {
        sink: Box::new(RecordingSink::new()),
        source: Box::new(RecoverableSource {
            granted: granted.clone(),
            starts: starts.clone(),
            _tx_keep: Mutex::new(None),
        }),
        monitors: Box::new(tetituts::testkit::FixedMonitors::single()),
        clipboard: Box::new(MemoryClipboard::new()),
        session: Box::new(ManualSession::new()),
        permissions: Box::new(TogglePerms {
            granted: granted.clone(),
        }),
        power: Box::new(NoPower),
        ble: None,
    };

    let mut cfg = EngineConfig::new(
        "MacBook",
        0,
        "perm-recover",
        std::env::temp_dir().join("tetituts-perm-test-r"),
        std::env::temp_dir().join("tetituts-perm-test-c"),
    );
    cfg.controller = true;
    let env = EngineEnv {
        clock: clock.clone(),
        net: NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..NetTuning::default()
        },
        ..EngineEnv::default()
    };

    let (handle, rx) = start_with(
        cfg,
        Identity::generate().expect("id"),
        adapters,
        Box::new(MemoryStore::default()),
        env,
    )
    .expect("start_with");

    assert!(
        next_matching(&rx, |ev| matches!(
            ev,
            EngineEvent::Notice { code, message }
                if *code == "capture_berhenti" && message.contains("Input Monitoring")
        )),
        "kegagalan izin saat start harus memunculkan notice ramah pengguna"
    );
    assert!(starts.load(Ordering::Acquire) >= 1);
    let before_grant = starts.load(Ordering::Acquire);

    // Pengguna mengaktifkan izin di Pengaturan Sistem; polling OS otomatis memulai ulang capture.
    granted.store(true, Ordering::Release);
    clock.advance(Duration::from_secs(3));

    assert!(
        poll_until(WAIT, || {
            clock.advance(Duration::from_millis(200));
            starts.load(Ordering::Acquire) > before_grant
        }),
        "capture harus pulih dan dicoba ulang otomatis saat izin Pemantauan Input diberikan"
    );

    let _ = handle.call(Cmd::Shutdown);
}

fn active_doc(peer: &TestPeer) -> LayoutDoc {
    let Reply::Layout { doc, .. } = peer.call_ok(Cmd::GetLayout) else {
        panic!("layout")
    };
    doc
}

fn set_neighbor(peer: &TestPeer, neighbor: DeviceId, x: i32) {
    let mut doc = active_doc(peer);
    let own = doc
        .devices
        .iter()
        .find(|d| d.device == DeviceRef::SelfDevice)
        .unwrap();
    let (px, py) = (own.x, own.y);
    let other = doc
        .devices
        .iter_mut()
        .find(|d| d.device == DeviceRef::Peer(neighbor))
        .unwrap();
    other.x = px + x;
    other.y = py;
    peer.call_ok(Cmd::ApplyLayout(doc));
}

fn neighbor_is(
    peer: &TestPeer,
    laptop: DeviceId,
    neighbor: DeviceId,
    x: i32,
    ids: &[&str],
) -> bool {
    let state = canonical(peer);
    let Some(a) = state.devs.iter().find(|d| d.0 == laptop) else {
        return false;
    };
    let Some(b) = state.devs.iter().find(|d| d.0 == neighbor) else {
        return false;
    };
    state.conflicts == 0
        && state.routes > 0
        && b.1 - a.1 == x
        && a.3.len() == ids.len()
        && ids.iter().all(|id| a.3.iter().any(|m| m.0 == *id))
}

#[test]
fn adaptive_profiles_recall_laptop_external_and_extended_on_both_peers() {
    let a = TestPeer::new("laptop");
    let b = TestPeer::new("desktop");
    pair_layout(&a, &b);
    wait_session(&a, &b);
    let both = |x, ids: &[&str]| {
        poll_until(WAIT, || {
            neighbor_is(&a, a.id, b.id, x, ids)
                && neighbor_is(&b, a.id, b.id, x, ids)
                && canonical(&a).sync == canonical(&b).sync
        })
    };
    assert!(poll_until(WAIT, || canonical(&a).devs.len() == 2
        && canonical(&a).devs == canonical(&b).devs));
    let builtin = monitor("m0", 0, 0, 1920, 1080, true);
    let external = monitor("dock", 0, 0, 1920, 1080, true);
    let extended = monitor("dock", 1920, 0, 1920, 1080, false);
    set_neighbor(&a, b.id, 1920);
    assert!(both(1920, &["m0"]));
    // Equal dimensions, distinct hardware. The first visit uses Smart Layout.
    a.monitors.set(vec![external.clone()]);
    assert!(both(1920, &["dock"]));
    set_neighbor(&a, b.id, -1920);
    assert!(both(-1920, &["dock"]));
    a.monitors.set(vec![builtin.clone(), extended.clone()]);
    assert!(both(-1920, &["m0", "dock"]));
    // Edit from the other computer. Its own monitor also has the ID m0.
    set_neighbor(&b, a.id, -3840);
    assert!(both(3840, &["m0", "dock"]));
    let revision = canonical(&a).sync.unwrap().revision;
    for _ in 0..2 {
        a.monitors.set(vec![external.clone()]);
        assert!(both(-1920, &["dock"]));
        a.monitors.set(vec![builtin.clone()]);
        assert!(both(1920, &["m0"]));
        a.monitors.set(vec![extended.clone(), builtin.clone()]);
        assert!(both(3840, &["m0", "dock"]));
    }
    assert_eq!(canonical(&a).sync.unwrap().revision, revision);
    for p in [&a, &b] {
        let Reply::Layout {
            profile: Some(status),
            ..
        } = p.call_ok(Cmd::GetLayout)
        else {
            panic!("profile")
        };
        assert!(status.remembered && status.restored, "{status:?}");
        assert_eq!(status.count, 3);
    }
    // A saved arrangement must follow the current desktop geometry rather
    // than restoring yesterday's pixel coordinates or creating another entry.
    let mut resized = monitor("m0", 0, 0, 2560, 1440, true);
    resized.scale_milli = 1250;
    a.monitors.set(vec![resized]);
    assert!(both(2560, &["m0"]));
    assert_eq!(a.store.persisted().layout_profiles.len(), 3);
    assert_eq!(b.store.persisted().layout_profiles.len(), 3);
    let before = (a.store.save_layout_calls(), b.store.save_layout_calls());
    assert!(never(QUIET, || before
        != (a.store.save_layout_calls(), b.store.save_layout_calls())));
}

#[test]
fn adaptive_profiles_restart_undocked_and_failed_save_preserve_offsets() {
    let identity = Identity::generate().unwrap();
    let laptop = TestPeer::start(PeerOpts::new("laptop").identity(clone_identity(&identity)));
    let single = |id: &str, x| LayoutDoc {
        devices: vec![LayoutDevice {
            device: DeviceRef::SelfDevice,
            x,
            y: 0,
            monitors: vec![LayoutMonitor {
                id: id.into(),
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }],
        }],
        ..LayoutDoc::empty()
    };
    laptop.call_ok(Cmd::ApplyLayout(single("m0", 42)));
    laptop
        .monitors
        .set(vec![monitor("dock", 0, 0, 1920, 1080, true)]);
    assert!(poll_until(WAIT, || active_doc(&laptop).devices[0].monitors
        [0]
    .id == "dock"));
    laptop.call_ok(Cmd::ApplyLayout(single("dock", -71)));
    let saved = laptop.store.persisted();
    assert_eq!(saved.layout_profiles.len(), 2);
    laptop.store.fail_next_save();
    assert!(laptop.call(Cmd::ApplyLayout(single("dock", 88))).is_err());
    assert_eq!(laptop.store.persisted(), saved);
    assert_eq!(active_doc(&laptop).devices[0].x, -71);
    laptop.shutdown();
    let restarted = TestPeer::start(PeerOpts::new("laptop").identity(identity).persisted(saved));
    assert_eq!(active_doc(&restarted).devices, single("m0", 42).devices);
    restarted
        .monitors
        .set(vec![monitor("dock", 0, 0, 1920, 1080, true)]);
    assert!(poll_until(WAIT, || active_doc(&restarted).devices
        == single("dock", -71).devices));
}
