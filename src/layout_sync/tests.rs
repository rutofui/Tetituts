use super::*;
use crate::layout::Side;
use crate::layout_doc::route_views;
use crate::proto::MonitorInfo;
use std::collections::BTreeMap;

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
