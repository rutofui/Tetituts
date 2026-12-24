use super::*;
use crate::clipboard::{Payload as CPayload, Reject};
use crate::ports::ClipboardBackend;
use crate::testkit::ws14::{full_perms, Event, NodeId, Sim};

const FOCUS: LeasePurpose = LeasePurpose::Focus;

fn star(n: usize) -> (Sim, NodeId, Vec<NodeId>) {
    let mut s = Sim::new();
    let h = s.add("hub");
    let ts: Vec<NodeId> = (0..n).map(|i| s.add(&format!("t{i}"))).collect();
    for &t in &ts {
        s.link(h, t);
    }
    (s, h, ts)
}

fn file_star(n: usize) -> (Sim, NodeId, Vec<NodeId>) {
    let (mut s, h, peers) = star(n);
    let perms = Perms {
        files_send: true,
        files_receive: true,
        ..full_perms()
    };
    for &peer in &peers {
        s.set_perms(h, peer, perms, perms);
    }
    (s, h, peers)
}

/// Hub berfokus ke `t` dan `t` memegang lease Focus dari hub.
fn focus_on(s: &mut Sim, h: NodeId, t: NodeId) {
    let id = s.id(t);
    s.focus(h, FocusView::Peer(id));
    s.lease(t, Some((h, FOCUS)));
}

fn offers_to(s: &Sim, to: NodeId) -> Vec<(u64, bool, ClipPayload, DeviceId)> {
    s.sent_to(to)
        .into_iter()
        .filter_map(|m| match m {
            Message::ClipOffer {
                version,
                origin,
                explicit,
                payload,
            } => Some((*version, *explicit, payload.clone(), origin.id)),
            _ => None,
        })
        .collect()
}

fn offered_texts(s: &Sim, to: NodeId) -> Vec<String> {
    offers_to(s, to)
        .into_iter()
        .filter_map(|(_, _, p, _)| match p {
            ClipPayload::Text(t) => Some(t),
            _ => None,
        })
        .collect()
}

fn is_announce(m: &Message) -> bool {
    matches!(m, Message::ClipAnnounce { .. })
}
fn is_fetch(m: &Message) -> bool {
    matches!(m, Message::ClipFetch { .. })
}
fn is_offer(m: &Message) -> bool {
    matches!(m, Message::ClipOffer { .. })
}
fn is_data(m: &Message) -> bool {
    matches!(m, Message::ClipData { .. })
}
fn is_result(m: &Message, ok: bool) -> bool {
    matches!(m, Message::ClipResult { applied, .. } if *applied == ok)
}
fn publish_pending(s: &Sim) -> bool {
    s.events.iter().any(|e| matches!(e, Event::Publish { .. }))
}
fn run_until_publish(s: &mut Sim) {
    while !publish_pending(s) {
        assert!(s.step(), "tidak ada Publish");
    }
}
fn publishes(s: &Sim, n: NodeId) -> usize {
    s.nodes[n]
        .outputs
        .iter()
        .filter(|o| matches!(o, Output::Publish(_)))
        .count()
}

// ---------------------------------------------------------------- 1

#[test]
fn rapid_copies_only_latest_applied() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_text(a, "satu");
    s.copy_text(a, "dua");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("dua"));
    assert!(!offered_texts(&s, b).contains(&"satu".to_owned()));
    assert_eq!(publishes(&s, b), 1);

    // Hasil fetch lama yang terlambat tidak menimpa yang baru.
    s.copy_text(a, "tiga");
    assert!(s.step_where(
        |e| matches!(e, Event::Msg { to, msg: Message::ClipAnnounce { .. }, .. } if *to == h)
    ));
    s.events.push_back(Event::Msg {
        from: a,
        to: h,
        msg: Message::ClipData {
            version: 2,
            text: "basi".into(),
        },
    });
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("tiga"));
    assert!(!offered_texts(&s, b).contains(&"basi".to_owned()));
}

#[test]
fn late_fetch_result_of_older_announce_is_discarded() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_text(a, "satu");
    // announce v1 diproses hub -> fetch v1 terkirim
    assert!(s.step());
    s.copy_text(a, "dua");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("dua"));
    assert_eq!(offered_texts(&s, b), ["dua"]);
}

// ---------------------------------------------------------------- 2 dan 14

#[test]
fn local_copy_between_publish_and_write_text_not_overwritten() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "dari-hub");
    run_until_publish(&mut s);
    s.copy_text(b, "lokal");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("lokal"));
    assert!(s.nodes[b].handle.writes().is_empty());
    assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
    assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 0);
}

#[test]
fn token_changes_right_before_write_changed_does_not_overwrite() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "dari-hub");
    run_until_publish(&mut s);
    // Perubahan eksternal yang belum dilaporkan pemantau: hanya token yang berubah.
    s.nodes[b].handle.external_set_text("sela");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("sela"));
    assert!(s.nodes[b].handle.writes().is_empty());
    assert!(s.nodes[b].statuses.contains(&ClipboardStatus::Failed));
    assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
}

#[test]
fn local_copy_while_staging_files_cancels_without_publish() {
    let (mut s, h, t) = file_star(1);
    let b = t[0];
    s.hold_files = true;
    focus_on(&mut s, h, b);
    s.copy_files(h, vec!["/tmp/ws14-a".into()]);
    s.run();
    let offer = match offers_to(&s, b).as_slice() {
        [(_, false, ClipPayload::Files { offer }, _)] => *offer,
        other => panic!("tawaran berkas diharapkan: {other:?}"),
    };
    let hid = s.id(h);
    assert!(s.nodes[b].sync.expects_files(hid, offer));
    s.copy_text(b, "lokal");
    assert!(!s.nodes[b].sync.expects_files(hid, offer));
    s.run();
    assert!(s.nodes[b].cancelled.contains(&(Endpoint::Peer(hid), offer)));
    // files_ready yang terlambat diabaikan.
    let o = {
        let env = Env {
            now: s.now,
            token: s.nodes[b].clip.change_token(),
        };
        s.nodes[b].sync.files_ready(hid, offer, env)
    };
    assert!(o.is_empty());
    assert_eq!(publishes(&s, b), 0);
    assert_eq!(s.text(b).as_deref(), Some("lokal"));
    assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
}

// ---------------------------------------------------------------- 3

#[test]
fn copy_then_focus_moves_before_announce_arrives() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, a);
    s.copy_text(a, "terlambat");
    // pindah fokus sebelum pengumuman tiba di hub
    focus_on(&mut s, h, b);
    s.lease(a, None);
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("terlambat"));
    assert_eq!(s.text(h), None);
    assert_eq!(offers_to(&s, a).len(), 0);
}

#[test]
fn focus_move_offers_latest_to_new_target() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, a);
    s.copy_text(a, "isi");
    s.run();
    assert_eq!(s.text(b), None);
    focus_on(&mut s, h, b);
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("isi"));
}

// ---------------------------------------------------------------- 4

#[test]
fn echo_applied_content_is_not_announced_back() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_text(a, "pantul");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("pantul"));
    assert!(s.nodes[b].handle.writes().len() == 1);
    assert_eq!(s.count_sent(b, h, is_announce), 0);
    // Fokus kembali ke A: isi terbaru berasal dari A -> tidak ada lingkaran.
    focus_on(&mut s, h, a);
    s.run();
    assert_eq!(offers_to(&s, a).len(), 0);
    assert_eq!(s.count_all(is_announce), 1);
}

#[test]
fn echo_at_hub_local_apply_not_reannounced() {
    let (mut s, h, t) = star(1);
    let a = t[0];
    s.copy_text(a, "ke-hub");
    s.run();
    assert_eq!(s.text(h).as_deref(), Some("ke-hub"));
    assert_eq!(s.count_sent(h, a, is_announce), 0);
    assert!(s.nodes[h].handle.writes().len() == 1);
    // Hub berfokus ke A lalu kembali: sumbernya A sendiri -> tidak dikirim balik.
    focus_on(&mut s, h, a);
    s.run();
    assert_eq!(offers_to(&s, a).len(), 0);
}

// ---------------------------------------------------------------- 5

#[test]
fn text_of_exactly_one_mib_is_forwarded() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    let big = "a".repeat(MAX_CLIP_TEXT_BYTES);
    s.copy_text(a, &big);
    s.run();
    assert_eq!(s.text(b).map(|t| t.len()), Some(MAX_CLIP_TEXT_BYTES));
    assert!(s.count_all(is_data) == 1);
}

#[test]
fn text_over_one_mib_reports_too_large_without_data() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    let big = "a".repeat(MAX_CLIP_TEXT_BYTES + 1);
    s.copy_text(a, &big);
    s.run();
    assert!(s.nodes[a].statuses.contains(&ClipboardStatus::TooLarge));
    assert_eq!(s.count_all(is_data), 0);
    assert_eq!(s.text(b), None);
    // Jalur baca (ukuran tak diketahui saat umumkan): sumber menolak mengirim.
    let hub = [1u8; 32];
    let mut c = ClipSync::new(
        [9; 32],
        "me".into(),
        ClipCaps {
            text: true,
            files: true,
        },
    );
    let env = Env {
        now: Instant::now(),
        token: 7,
    };
    c.peer_up(
        hub,
        PeerInfo {
            name: "hub".into(),
            role: Role::Controller,
            session: 1,
            mine: full_perms(),
            theirs: full_perms(),
            caps: Caps::CLIP_TEXT,
        },
        Env { token: 6, ..env },
    );
    let meta = ClipMeta {
        token: 7,
        kind: Some(ClipKind::Text { bytes: 0 }),
        sensitive: false,
        ours: false,
    };
    let announced = c.on_local_change(meta, env);
    assert!(matches!(
        announced.as_slice(),
        [Output::Send(_, Message::ClipAnnounce { version: 1, .. })]
    ));
    let fetch = c.on_message(hub, &Message::ClipFetch { version: 1 }, env);
    assert_eq!(fetch, vec![Output::ReadLocal { version: 1 }]);
    let read = ClipRead {
        token: 7,
        content: ClipContent::Text("b".repeat(MAX_CLIP_TEXT_BYTES + 1)),
        sensitive: false,
        ours: false,
    };
    let out = c.on_local_read(1, read, env);
    assert_eq!(out, vec![Output::Status(ClipboardStatus::TooLarge)]);
}

// ---------------------------------------------------------------- 6

#[test]
fn b_to_c_via_hub_keeps_hub_as_source_and_b_as_origin() {
    let (mut s, h, t) = star(2);
    let (b, c) = (t[0], t[1]);
    focus_on(&mut s, h, c);
    s.copy_text(b, "dari-b");
    s.run();
    assert_eq!(s.text(c).as_deref(), Some("dari-b"));
    let hid = s.id(h);
    let publication = s.nodes[c]
        .outputs
        .iter()
        .find_map(|o| match o {
            Output::Publish(p) => Some(p.clone()),
            _ => None,
        })
        .expect("Publish");
    assert_eq!(publication.source, hid);
    let offers = offers_to(&s, c);
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].3, s.id(b));
    let name = s.sent_to(c).into_iter().find_map(|m| match m {
        Message::ClipOffer { origin, .. } => Some(origin.name.clone()),
        _ => None,
    });
    assert_eq!(name.as_deref(), Some("t0"));
}

#[test]
fn long_origin_name_is_truncated_and_valid() {
    let mut s = Sim::new();
    let h = s.add("hub");
    let long = "é".repeat(60);
    let b = s.add(&long);
    let c = s.add("c");
    s.link(h, b);
    s.link(h, c);
    focus_on(&mut s, h, c);
    s.copy_text(b, "x");
    s.run();
    assert_eq!(s.text(c).as_deref(), Some("x"));
    let name = s.sent_to(c).into_iter().find_map(|m| match m {
        Message::ClipOffer { origin, .. } => Some(origin.name.clone()),
        _ => None,
    });
    let name = name.unwrap();
    assert!(name.len() <= MAX_NAME_BYTES && long.starts_with(&name));
}

// ---------------------------------------------------------------- 7

#[test]
fn same_version_from_two_origins_both_accepted_with_distinct_out_versions() {
    let (mut s, h, t) = star(3);
    let (b, c, d) = (t[0], t[1], t[2]);
    focus_on(&mut s, h, d);
    s.copy_text(b, "dari-b");
    s.run();
    s.copy_text(c, "dari-c");
    s.run();
    // Kedua asal memakai versi 1 miliknya.
    let versions: Vec<u64> = s
        .sent
        .iter()
        .filter_map(|x| match &x.msg.0 {
            Message::ClipAnnounce { version, .. } => Some(*version),
            _ => None,
        })
        .collect();
    assert_eq!(versions, [1, 1]);
    let out: Vec<u64> = offers_to(&s, d).iter().map(|o| o.0).collect();
    assert_eq!(out, [1, 2]);
    assert_eq!(offered_texts(&s, d), ["dari-b", "dari-c"]);
    assert_eq!(s.text(d).as_deref(), Some("dari-c"));
}

// ---------------------------------------------------------------- 8

#[test]
fn ordinary_peer_offer_needs_explicit_and_write_permission() {
    // Peer biasa (bukan pengendali): tawaran otomatis selalu ditolak; tawaran
    // eksplisit hanya diterima bila perangkat ini memberinya izin tulis.
    for (explicit, files, write) in [
        (false, false, true),
        (true, false, false),
        (true, true, false),
    ] {
        let mut s = Sim::new();
        let h = s.add("hub");
        let a = s.add("a");
        s.link_with(
            h,
            a,
            Perms {
                clip_write: write,
                ..full_perms()
            },
            full_perms(),
        );
        let offer_id = [9u8; 16];
        let payload = if files {
            ClipPayload::Files { offer: offer_id }
        } else {
            ClipPayload::Text("palsu".into())
        };
        s.events.push_back(Event::Msg {
            from: a,
            to: h,
            msg: Message::ClipOffer {
                version: 1,
                origin: Origin {
                    id: [77; 32],
                    name: "orang-lain".into(),
                },
                explicit,
                payload,
            },
        });
        s.run();
        assert_eq!(s.text(h), None);
        assert_eq!(publishes(&s, h), 0);
        assert_eq!(s.count_sent(h, a, |m| is_result(m, false)), 1);
        if files {
            assert!(s.nodes[h]
                .cancelled
                .contains(&(Endpoint::Peer(s.id(a)), offer_id)));
        }
    }
}

// ---------------------------------------------------------------- mesh

fn mesh(n: usize) -> (Sim, Vec<NodeId>) {
    let mut s = Sim::new();
    let nodes: Vec<NodeId> = (0..n).map(|i| s.add(&format!("m{i}"))).collect();
    for i in 0..n {
        for j in i + 1..n {
            s.link_mesh(nodes[i], nodes[j]);
        }
    }
    (s, nodes)
}

#[test]
fn mesh_copy_reaches_every_peer_without_controller_or_focus() {
    let (mut s, m) = mesh(3);
    s.copy_text(m[1], "dari-b");
    s.run();
    for n in [m[0], m[2]] {
        assert_eq!(s.text(n).as_deref(), Some("dari-b"));
        assert_eq!(publishes(&s, n), 1);
    }
    // Penerima tidak mengumumkan ulang isi yang diterimanya.
    assert_eq!(s.count_all(is_announce), 2);
    assert_eq!(s.count_all(is_offer), 0);
    // Salinan berikutnya, dari perangkat lain, menang di semua perangkat.
    s.copy_text(m[2], "dari-c");
    s.run();
    for n in [m[0], m[1]] {
        assert_eq!(s.text(n).as_deref(), Some("dari-c"));
    }
}

#[test]
fn mesh_crossed_copies_converge_and_the_next_copy_wins() {
    for reverse in [false, true] {
        let (mut s, m) = mesh(2);
        let (a, b) = (m[0], m[1]);
        let order = if reverse { [b, a] } else { [a, b] };
        for node in order {
            s.copy_text(node, if node == a { "left" } else { "right" });
        }
        s.run();
        assert_eq!(s.text(a), s.text(b));
        assert_eq!(s.text(b).as_deref(), Some("right"));
        assert_eq!(publishes(&s, a) + publishes(&s, b), 1);
        assert_eq!(s.count_all(is_announce), 2);
        assert_eq!(s.nodes[b].statuses.last(), Some(&ClipboardStatus::Idle));
        s.copy_text(a, "after the collision");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("after the collision"));
    }
}

#[test]
fn mesh_crossed_copy_after_receiving_an_announcement_is_newer() {
    let (mut s, m) = mesh(2);
    let (a, b) = (m[0], m[1]);
    s.copy_text(b, "before");
    assert!(s.step_where(|e| matches!(e, Event::Msg { msg, .. } if is_announce(msg))));
    s.copy_text(a, "after");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("after"));
    assert_eq!(s.text(a), s.text(b));
}

#[test]
fn mesh_crossed_copies_do_not_override_an_unobserved_os_change() {
    let (mut s, m) = mesh(2);
    let (a, b) = (m[0], m[1]);
    s.copy_text(a, "a");
    s.copy_text(b, "b");
    for _ in 0..2 {
        assert!(s.step_where(|e| matches!(e, Event::Msg { msg, .. } if is_announce(msg))));
    }
    s.nodes[a].handle.external_set_text("unobserved");
    s.run();
    assert_eq!(s.text(a).as_deref(), Some("unobserved"));
    assert_eq!(s.count_sent(a, b, is_data), 0);
    s.notify(a);
    s.run();
    assert_eq!(s.text(b), s.text(a));
}

#[test]
fn a_new_recipient_does_not_get_an_offline_copy_on_the_first_poll() {
    let mut s = Sim::new();
    let (a, b, c) = (s.add("a"), s.add("b"), s.add("c"));
    s.link_mesh(a, b);
    s.nodes[a].handle.external_set_text("before C connected");
    s.link_mesh(a, c);
    s.notify(a);
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("before C connected"));
    assert_eq!(s.count_sent(a, c, is_announce), 0);
    assert_eq!(s.text(c), None);
    s.send_to(a, c).unwrap();
    s.run();
    assert_eq!(s.text(c), s.text(a));
    s.copy_text(a, "new for both");
    s.run();
    assert_eq!(s.text(b), s.text(a));
    assert_eq!(s.text(c), s.text(a));
}

#[test]
fn focus_never_forwards_a_copy_from_before_this_connection() {
    for relayed in [false, true] {
        let (mut s, h, peers) = star(1);
        let source = if relayed { peers[0] } else { h };
        s.copy_text(source, "before new recipient");
        s.run();
        let recipient = s.add("new");
        s.link(h, recipient);
        focus_on(&mut s, h, recipient);
        s.run();
        assert!(offers_to(&s, recipient).is_empty());
        assert_eq!(s.text(recipient), None);
        s.copy_text(source, "fresh");
        s.run();
        assert_eq!(s.text(recipient).as_deref(), Some("fresh"));
    }
}

#[test]
fn a_clipboard_grant_never_shares_a_previous_copy_without_a_new_send() {
    let (mut s, h, peers) = star(1);
    let sender = peers[0];
    let denied = Perms {
        clip_read: false,
        ..full_perms()
    };
    s.set_perms(h, sender, full_perms(), denied);
    s.copy_text(sender, "before permission");
    s.run();
    s.set_perms(h, sender, full_perms(), full_perms());
    s.run();
    assert_eq!(s.count_sent(sender, h, is_announce), 0);
    assert_eq!(s.text(h), None);
    s.copy_text(sender, "after permission");
    s.run();
    assert_eq!(s.text(h).as_deref(), Some("after permission"));
}

#[cfg(feature = "net")]
#[test]
fn live_availability_kind_losses_only_cancel_the_affected_clipboard_work() {
    let (mut s, hub, peers) = file_star(1);
    let target = peers[0];
    let source = s.id(hub);
    s.hold_files = true;
    focus_on(&mut s, hub, target);
    s.copy_files(hub, vec!["/tmp/availability".into()]);
    s.run();
    let offer = match offers_to(&s, target).as_slice() {
        [(_, false, ClipPayload::Files { offer }, _)] => *offer,
        other => panic!("missing file offer: {other:?}"),
    };
    let env = env_of(&s, target);
    let sync = &mut s.nodes[target].sync;
    assert!(sync
        .update_peer_caps(source, Caps::CLIP_FILES, env)
        .is_empty());
    assert!(sync.expects_files(source, offer));
    let canceled = sync.update_peer_caps(source, Caps::CLIP_TEXT, env);
    assert!(!sync.expects_files(source, offer));
    assert!(canceled.contains(&Output::CancelFiles {
        peer: Endpoint::Peer(source),
        offer
    }));
    assert_eq!(
        canceled
            .iter()
            .filter(
                |o| matches!(o,Output::Send(p,Message::ClipResult{applied:false,..}) if *p==source)
            )
            .count(),
        1
    );
    assert!(sync
        .update_peer_caps(source, Caps::CLIP_FILES | Caps::CLIP_TEXT, env)
        .is_empty());
    assert!(sync.files_ready(source, offer, env).is_empty());
    assert_eq!(sync.lease, Some((source, FOCUS)));
    assert_eq!(publishes(&s, target), 0);
}

#[cfg(feature = "net")]
#[test]
fn live_availability_restoring_text_keeps_version_limits_and_drops_stale_writes() {
    let (mut c, env, p) = wd_setup();
    let all = wd_info().caps;
    assert!(c.update_peer_caps(HUB_ID, Caps::CLIP_TEXT, env).is_empty());
    assert!(c
        .publish_result(p.prepared, Err(PublishFailure::Busy), env)
        .is_empty());
    assert!(c.retry.is_some());
    let canceled = c.update_peer_caps(HUB_ID, Caps::CLIP_FILES, env);
    assert!(wd_result(&canceled, false));
    assert!(c.retry.is_none());
    let mut offer = Message::ClipOffer {
        version: 2,
        origin: Origin {
            id: HUB_ID,
            name: "hub".into(),
        },
        explicit: false,
        payload: ClipPayload::Text("already rejected".into()),
    };
    assert!(wd_result(&c.on_message(HUB_ID, &offer, env), false));
    assert!(c.update_peer_caps(HUB_ID, all, env).is_empty());
    assert!(wd_result(&c.on_message(HUB_ID, &offer, env), false));
    assert!(c.tick(env).is_empty());
    if let Message::ClipOffer { version, .. } = &mut offer {
        *version += 1;
    }
    assert!(matches!(
        c.on_message(HUB_ID, &offer, env).as_slice(),
        [Output::Publish(_)]
    ));
    let (mut c, env, p) = wd_setup();
    c.update_peer_caps(HUB_ID, Caps::CLIP_FILES, env);
    c.update_peer_caps(HUB_ID, all, env);
    assert_withdrawn_ok(&mut c, &p, env);
}

#[cfg(feature = "net")]
#[test]
fn live_availability_old_mesh_requests_and_announcements_stay_spent_after_a_grant() {
    let (mut s, m) = mesh(2);
    let (a, b) = (m[0], m[1]);
    s.copy_text(a, "previously announced");
    assert!(s.step_where(|e| matches!(e, Event::Msg { msg, .. } if is_announce(msg))));
    let peer = s.id(b);
    let env = env_of(&s, a);
    let caps = s.nodes[a].sync.peers[&peer].info.caps;
    for c in [caps.difference(Caps::CLIP_TEXT), caps] {
        let out = s.nodes[a].sync.update_peer_caps(peer, c, env);
        s.emit(a, out);
    }
    s.run();
    assert_eq!(s.count_sent(a, b, is_data), 0);
    assert_eq!(s.text(b), None);
    let sync = &mut s.nodes[a].sync;
    let mut msg = Message::ClipAnnounce {
        version: 1,
        kind: ClipKind::Text { bytes: 5 },
    };
    sync.update_peer_caps(peer, caps.difference(Caps::CLIP_TEXT), env);
    assert!(sync.on_message(peer, &msg, env).is_empty());
    sync.update_peer_caps(peer, caps, env);
    assert!(sync.on_message(peer, &msg, env).is_empty());
    if let Message::ClipAnnounce { version, .. } = &mut msg {
        *version += 1;
    }
    assert!(sync
        .on_message(peer, &msg, env)
        .iter()
        .any(|o| matches!(o, Output::Send(_, Message::ClipFetch { version: 2 }))));
}

#[test]
fn new_file_access_preserves_the_existing_text_route() {
    let (mut s, h, peers) = star(1);
    let t = peers[0];
    s.copy_text(h, "permitted");
    let files = Perms {
        files_send: true,
        files_receive: true,
        ..full_perms()
    };
    s.set_perms(h, t, files, files);
    focus_on(&mut s, h, t);
    s.run();
    assert_eq!(s.text(t).as_deref(), Some("permitted"));
}

#[test]
fn mesh_fetch_belongs_to_the_session_that_received_the_announcement() {
    let (mut s, m) = mesh(2);
    let (a, b) = (m[0], m[1]);
    s.copy_text(a, "old session");
    assert!(s.step_where(|e| matches!(e, Event::Msg { msg, .. } if is_announce(msg))));
    s.relink(a, b);
    s.run();
    assert_eq!(s.text(b), None);
    assert_eq!(s.count_sent(a, b, is_data), 0);
    s.copy_text(a, "new session");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("new session"));
}

#[test]
fn mesh_respects_permissions_pause_and_sensitive_content() {
    let (mut s, m) = mesh(3);
    // m0 tidak mengizinkan m1 menulis clipboard-nya.
    s.set_perms(
        m[0],
        m[1],
        Perms {
            clip_write: false,
            ..full_perms()
        },
        full_perms(),
    );
    s.pause(m[2], true);
    s.copy_text(m[1], "x");
    s.run();
    assert_eq!(s.text(m[0]), None);
    assert_eq!(s.text(m[2]), None);
    assert_eq!(s.count_sent(m[1], m[0], is_announce), 0);
    assert!(!s.nodes[m[1]].statuses.contains(&ClipboardStatus::Failed));
}

#[test]
fn mesh_files_are_not_pushed_but_explicit_send_works_from_any_device() {
    let (mut s, m) = mesh(2);
    let files = Perms {
        files_send: true,
        files_receive: true,
        ..full_perms()
    };
    s.set_perms(m[0], m[1], files, files);
    s.copy_files(m[1], vec!["/tmp/ws14-mesh".into()]);
    s.run();
    assert_eq!(s.count_all(is_announce), 0);
    assert_eq!(s.count_all(is_offer), 0);
    s.send_to(m[1], m[0]).unwrap();
    s.run();
    assert_eq!(s.count_sent(m[0], m[1], |x| is_result(x, true)), 1);

    s.copy_text(m[0], "teks");
    s.run();
    assert_eq!(s.text(m[1]).as_deref(), Some("teks"));
}

#[test]
fn mesh_send_after_receiving_an_offer_does_not_send_stale_text() {
    let (mut s, m) = mesh(4);
    let (a, b, c, d) = (m[0], m[1], m[2], m[3]);
    let files = Perms {
        files_send: true,
        files_receive: true,
        ..full_perms()
    };
    s.set_perms(a, b, files, files);
    s.copy_text(d, "foo");
    s.run();
    assert_eq!(s.text(a).as_deref(), Some("foo"));
    // B mengirim berkas eksplisit ke A: clipboard A bukan lagi "foo".
    s.copy_files(b, vec!["/tmp/ws14-mesh".into()]);
    s.run();
    s.send_to(b, a).unwrap();
    s.run();
    assert_eq!(s.count_sent(a, b, |x| is_result(x, true)), 1);
    assert_eq!(s.send_to(a, c), Err(SendError::NothingToSend));
    assert_eq!(s.count_sent(a, c, is_offer), 0);
}

#[test]
fn mesh_source_stays_idle_and_failed_fetch_is_retried() {
    let (mut s, m) = mesh(2);
    s.copy_text(m[0], "x");
    s.run();
    // Peer mesh menerapkan sendiri tanpa ClipResult: sumber tidak "Sending".
    assert!(!s.nodes[m[0]].statuses.contains(&ClipboardStatus::Sending));
    // Fetch yang tak terjawab boleh diulang pada pemicu berikutnya.
    s.copy_text(m[0], "y");
    s.step_where(|e| matches!(e, Event::Msg { msg, .. } if is_announce(msg)));
    s.drop_where(|e| matches!(e, Event::Msg { msg, .. } if is_fetch(msg)));
    s.run();
    s.advance(FETCH_TIMEOUT);
    s.tick(m[1]);
    s.focus(m[1], FocusView::Peer(s.id(m[0])));
    s.focus(m[1], FocusView::Local);
    s.run();
    assert_eq!(s.text(m[1]).as_deref(), Some("y"));
}

#[test]
fn held_content_sent_explicitly_is_not_announced_or_served() {
    // T: target hub H (mesh) dan setara dengan B (mesh).
    let mut s = Sim::new();
    s.mesh = true;
    let (h, t, b) = (s.add("hub"), s.add("t"), s.add("b"));
    s.link(h, t);
    s.link_mesh(t, b);
    s.nodes[t].handle.external_set_text("tertahan");
    let meta = s.nodes[t].clip.peek().unwrap();
    let o = s.nodes[t].sync.record_local_change(meta, None, false);
    s.emit(t, o);
    s.send_to(t, b).unwrap();
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("tertahan"));
    assert_eq!(s.count_sent(t, h, |_| true), 0);
    let no_read = Perms {
        clip_read: false,
        ..full_perms()
    };
    s.set_perms(h, t, full_perms(), no_read);
    s.set_perms(h, t, full_perms(), full_perms());
    s.run();
    assert_eq!(s.count_sent(t, h, is_announce), 0);
    // Peer berizin baca yang menebak versinya tidak dilayani.
    let v = s.nodes[t].sync.local_version;
    let (hid, env) = (
        s.id(h),
        Env {
            now: s.now,
            token: s.nodes[t].clip.change_token(),
        },
    );
    let o = s.nodes[t]
        .sync
        .on_message(hid, &Message::ClipFetch { version: v }, env);
    assert!(o.is_empty());
}

#[test]
fn held_content_sent_by_controller_does_not_follow_focus() {
    let mut s = Sim::new();
    s.mesh = true;
    let (h, b, c) = (s.add("hub"), s.add("b"), s.add("c"));
    s.link(h, b);
    s.link(h, c);
    s.nodes[h].handle.external_set_text("tertahan");
    let meta = s.nodes[h].clip.peek().unwrap();
    let o = s.nodes[h].sync.record_local_change(meta, None, false);
    s.emit(h, o);
    s.send_to(h, b).unwrap();
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("tertahan"));
    focus_on(&mut s, h, c);
    s.run();
    assert_eq!(s.count_sent(h, c, is_offer), 0);
    assert_eq!(s.text(c), None);
    s.copy_text(h, "baru");
    s.run();
    assert_eq!(s.text(c).as_deref(), Some("baru"));
}

#[test]
fn no_controller_focus_change_sends_no_automatic_offer() {
    // Pointer bersama tanpa pengendali: fokus bisa pindah ke peer, tetapi tawaran
    // otomatis hanya milik pengendali.
    let (mut s, m) = mesh(2);
    s.copy_text(m[0], "x");
    s.run();
    s.focus(m[0], FocusView::Peer(s.id(m[1])));
    s.focus(m[1], FocusView::Peer(s.id(m[0])));
    s.run();
    assert_eq!(s.count_all(is_offer), 0);
    assert!(!s.nodes[m[0]].statuses.contains(&ClipboardStatus::Failed));
}

#[test]
fn mesh_controllers_do_not_resend_text_when_the_pointer_moves() {
    let (mut s, m) = mesh(2);
    let (a, b) = (m[0], m[1]);
    for peer in [a, b] {
        s.nodes[peer].sync.set_controller(true);
    }
    s.copy_text(a, "before crossing");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("before crossing"));
    focus_on(&mut s, a, b);
    s.run();
    s.copy_text(a, "while remote");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("while remote"));
    assert_eq!(publishes(&s, b), 2);
    assert_eq!(s.count_sent(a, b, is_offer), 0);
    assert_eq!(s.count_sent(b, a, |m| is_result(m, false)), 0);
    assert!(!s.nodes[a].statuses.contains(&ClipboardStatus::Failed));

    s.send_to(a, b).unwrap();
    s.run();
    assert_eq!(s.count_sent(b, a, |m| is_result(m, true)), 1);
}

#[test]
fn mesh_focus_during_fetch_does_not_start_a_second_write() {
    let mut s = Sim::new();
    s.mesh = true;
    let (a, b) = (s.add("hub"), s.add("target"));
    s.link(a, b);
    s.copy_text(a, "once");
    focus_on(&mut s, a, b);
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("once"));
    assert_eq!(publishes(&s, b), 1);
    assert_eq!(s.count_sent(a, b, is_offer), 0);
    assert_eq!(s.count_sent(a, b, is_announce), 1);
}

#[test]
fn mesh_explicit_offer_after_announce_is_not_stale() {
    let (mut s, m) = mesh(2);
    s.copy_text(m[0], "satu");
    s.run();
    s.copy_text(m[0], "dua");
    s.run();
    // Kirim eksplisit memakai deret versi yang sama dengan pengumuman.
    s.send_to(m[0], m[1]).unwrap();
    s.run();
    assert_eq!(s.count_sent(m[1], m[0], |x| is_result(x, false)), 0);
    assert_eq!(s.count_sent(m[1], m[0], |x| is_result(x, true)), 1);
    assert_eq!(s.text(m[1]).as_deref(), Some("dua"));
}

#[test]
fn mesh_hub_gets_target_copy_at_once_and_still_relays_on_focus() {
    let mut s = Sim::new();
    s.mesh = true;
    let h = s.add("hub");
    let b = s.add("b");
    let c = s.add("c");
    s.link(h, b);
    s.link(h, c);
    // Pointer hub sedang di B saat B menyalin: hub langsung menerimanya.
    focus_on(&mut s, h, b);
    s.copy_text(b, "dari-b");
    s.run();
    assert_eq!(s.text(h).as_deref(), Some("dari-b"));
    // B dan C tidak berpasangan: C menerimanya lewat hub saat fokus pindah.
    focus_on(&mut s, h, c);
    s.run();
    assert_eq!(s.text(c).as_deref(), Some("dari-b"));
    assert_eq!(publishes(&s, b), 0);
}

#[test]
fn mesh_is_not_used_with_peers_that_do_not_advertise_it() {
    // Peer versi lama (tanpa CLIP_MESH): perilaku hub lama tetap berlaku.
    let mut s = Sim::new();
    let (x, y) = (s.add("x"), s.add("y"));
    s.link(x, y);
    s.copy_text(x, "lama");
    s.run();
    assert_eq!(s.text(y), None);
    assert_eq!(s.count_all(is_announce), 0);
    assert_eq!(s.send_to(y, x), Err(SendError::NotController));
}

// ---------------------------------------------------------------- 9, 10

#[test]
fn explicit_send_during_broadcast_reaches_only_that_peer() {
    let (mut s, h, t) = star(3);
    let (b, c, d) = (t[0], t[1], t[2]);
    let (bid, cid) = (s.id(b), s.id(c));
    s.focus(
        h,
        FocusView::Broadcast {
            members: vec![bid, cid],
        },
    );
    s.copy_text(h, "siaran");
    s.run();
    assert_eq!(s.sent.len(), 0);
    s.send_to(h, b).unwrap();
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("siaran"));
    let o = offers_to(&s, b);
    assert_eq!(o.len(), 1);
    assert!(o[0].1, "eksplisit");
    assert!(s.sent_to(c).is_empty());
    assert!(s.sent_to(d).is_empty());
    assert_eq!(s.text(c), None);
}

#[test]
fn explicit_files_during_broadcast_only_that_peer() {
    let (mut s, h, t) = file_star(2);
    let (b, c) = (t[0], t[1]);
    let (bid, cid) = (s.id(b), s.id(c));
    s.focus(
        h,
        FocusView::Broadcast {
            members: vec![bid, cid],
        },
    );
    s.copy_files(h, vec!["/tmp/ws14-x".into()]);
    s.run();
    assert!(s.sent.is_empty());
    s.send_to(h, c).unwrap();
    s.run();
    assert_eq!(offers_to(&s, c).len(), 1);
    assert!(s.sent_to(b).is_empty());
    assert!(matches!(s.nodes[c].handle.content(), ClipContent::Files(_)));
}

#[test]
fn announce_during_broadcast_is_not_offered_anywhere() {
    let (mut s, h, t) = star(2);
    let (b, c) = (t[0], t[1]);
    let (bid, cid) = (s.id(b), s.id(c));
    s.focus(
        h,
        FocusView::Broadcast {
            members: vec![bid, cid],
        },
    );
    s.copy_text(b, "siaran");
    s.run();
    assert_eq!(s.count_all(is_announce), 1);
    assert_eq!(s.count_all(is_fetch), 0);
    assert_eq!(s.count_all(is_offer), 0);
    assert_eq!(s.text(c), None);
    assert_eq!(s.text(h), None);
    // Siaran berakhir: fokus kembali ke C memicu tawaran biasa.
    focus_on(&mut s, h, c);
    s.run();
    assert_eq!(s.text(c).as_deref(), Some("siaran"));
}

// ---------------------------------------------------------------- 11

#[test]
fn target_without_focus_lease_accepts_explicit_only() {
    let (mut s, h, t) = star(1);
    let d = t[0];
    let did = s.id(d);
    s.focus(h, FocusView::Peer(did)); // tanpa lease di tujuan
    s.copy_text(h, "tanpa-lease");
    s.run();
    assert_eq!(s.text(d), None);
    assert_eq!(s.count_sent(d, h, |m| is_result(m, false)), 1);
    s.send_to(h, d).unwrap();
    s.run();
    assert_eq!(s.text(d).as_deref(), Some("tanpa-lease"));
    // Lease Broadcast juga bukan lease Focus.
    s.lease(d, Some((h, LeasePurpose::Broadcast { monitor: 0 })));
    s.copy_text(h, "lagi");
    s.run();
    assert_eq!(s.text(d).as_deref(), Some("tanpa-lease"));
}

// ---------------------------------------------------------------- 12

#[test]
fn hub_restart_accepts_first_version_of_new_session() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_text(a, "satu");
    s.copy_text(a, "dua");
    s.run();
    assert_eq!(offers_to(&s, b).last().unwrap().0, 1);
    s.restart(h);
    focus_on(&mut s, h, b);
    s.copy_text(a, "setelah-restart");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("setelah-restart"));
    let offers = offers_to(&s, b);
    // versi keluar hub mulai lagi dari 1 pada sesi baru dan tetap diterima
    assert_eq!(offers.last().unwrap().0, 1);
    assert_eq!(s.nodes[b].handle.writes().len(), 2);
}

#[test]
fn late_clip_data_of_old_session_is_ignored() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_text(a, "lama");
    // announce -> ClipFetch -> baca lokal -> ClipData tertahan di jaringan
    assert!(s.step() && s.step() && s.step());
    assert!(s.events.iter().any(|e| matches!(
        e,
        Event::Msg {
            msg: Message::ClipData { .. },
            ..
        }
    )));
    s.relink(h, a);
    focus_on(&mut s, h, b);
    s.run();
    assert_eq!(s.text(b), None, "isi sesi lama tidak boleh diteruskan");
    assert_eq!(offers_to(&s, b).len(), 0);
}

#[test]
fn late_files_ready_of_old_session_is_ignored() {
    let (mut s, h, t) = file_star(1);
    let b = t[0];
    s.hold_files = true;
    focus_on(&mut s, h, b);
    s.copy_files(h, vec!["/tmp/ws14-f".into()]);
    s.run();
    let (hid, offer) = match offers_to(&s, b).as_slice() {
        [(_, _, ClipPayload::Files { offer }, origin)] => (s.id(h), (*offer, *origin).0),
        other => panic!("{other:?}"),
    };
    assert!(s.nodes[b].sync.expects_files(hid, offer));
    s.relink(h, b);
    assert!(!s.nodes[b].sync.expects_files(hid, offer));
    let env = Env {
        now: s.now,
        token: s.nodes[b].clip.change_token(),
    };
    assert!(s.nodes[b].sync.files_ready(hid, offer, env).is_empty());
    assert!(s.nodes[b].cancelled.iter().any(|(_, o)| *o == offer));
    assert_eq!(publishes(&s, b), 0);
}

#[test]
fn late_publish_result_of_old_session_is_ignored() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "tertunda");
    run_until_publish(&mut s);
    s.relink(h, b);
    let results_before = s.count_sent(b, h, |m| matches!(m, Message::ClipResult { .. }));
    let statuses_before = s.nodes[b].statuses.len();
    s.run();
    // Penulisan OS sudah terjadi, tetapi tidak ada ClipResult/Status untuk sesi lama.
    assert_eq!(
        s.count_sent(b, h, |m| matches!(m, Message::ClipResult { .. })),
        results_before
    );
    assert_eq!(s.nodes[b].statuses.len(), statuses_before);
}

// ---------------------------------------------------------------- 13

#[test]
fn sensitive_content_is_not_announced() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.nodes[a].handle.external_set_text("kata-sandi");
    s.nodes[a].handle.set_sensitive(true);
    s.notify(a);
    s.run();
    assert!(s.sent.is_empty());
    assert_eq!(s.text(b), None);
    // Hub: salinan sensitif membatalkan isi lama (bukan lagi isi clipboard).
    s.copy_text(a, "biasa");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("biasa"));
    s.nodes[h].handle.external_set_text("rahasia-hub");
    s.nodes[h].handle.set_sensitive(true);
    s.notify(h);
    focus_on(&mut s, h, a);
    s.run();
    assert_eq!(offers_to(&s, a).len(), 0);
}

// ---------------------------------------------------------------- 15

#[test]
fn per_pair_permissions_are_enforced_on_both_legs() {
    // kaki sumber -> hub: hub tidak mengizinkan A menulis
    let mut s = Sim::new();
    let h = s.add("hub");
    let a = s.add("a");
    let b = s.add("b");
    let mut deny_write = full_perms();
    deny_write.clip_write = false;
    s.link_with(h, a, deny_write, full_perms());
    s.link(h, b);
    focus_on(&mut s, h, b);
    s.copy_text(a, "x");
    s.run();
    assert_eq!(s.count_all(is_fetch), 0);
    assert_eq!(s.text(b), None);

    // sumber tidak mengizinkan hub membaca: tidak diumumkan
    let mut s = Sim::new();
    let h = s.add("hub");
    let a = s.add("a");
    let b = s.add("b");
    let mut deny_read = full_perms();
    deny_read.clip_read = false;
    s.link_with(h, a, full_perms(), deny_read);
    s.link(h, b);
    focus_on(&mut s, h, b);
    s.copy_text(a, "x");
    s.run();
    assert_eq!(s.count_all(is_announce), 0);

    // kaki hub -> tujuan: hub tidak mengizinkan B membaca, atau B tidak mengizinkan hub menulis
    for (hub_mine, tgt_mine) in [
        (
            Perms {
                clip_read: false,
                ..full_perms()
            },
            full_perms(),
        ),
        (
            full_perms(),
            Perms {
                clip_write: false,
                ..full_perms()
            },
        ),
    ] {
        let mut s = Sim::new();
        let h = s.add("hub");
        let a = s.add("a");
        let b = s.add("b");
        s.link(h, a);
        s.link_with(h, b, hub_mine, tgt_mine);
        focus_on(&mut s, h, b);
        s.copy_text(a, "x");
        s.run();
        assert_eq!(s.count_all(is_offer), 0);
        assert_eq!(s.text(b), None);
        assert_eq!(s.send_to(h, b), Err(SendError::Permission));
    }
}

#[test]
fn target_denies_when_its_own_write_permission_is_off() {
    // Hub mengira diizinkan, tujuan menegakkan izin lokalnya sendiri.
    let mut s = Sim::new();
    let h = s.add("hub");
    let b = s.add("b");
    s.link_with(h, b, full_perms(), full_perms());
    focus_on(&mut s, h, b);
    // izin lokal B dicabut tetapi informasi hub belum diperbarui
    let hid = s.id(h);
    let env = Env {
        now: s.now,
        token: 1,
    };
    let o = s.nodes[b].sync.peer_updated(
        hid,
        Perms {
            clip_write: false,
            ..full_perms()
        },
        full_perms(),
        env,
    );
    s.emit(b, o);
    s.copy_text(h, "x");
    s.run();
    assert_eq!(s.text(b), None);
    assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
}

#[test]
fn pause_blocks_every_stage() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.pause(a, true);
    s.copy_text(a, "x");
    s.run();
    assert!(s.sent.is_empty());
    s.pause(a, false);
    s.pause(h, true);
    s.copy_text(a, "y");
    s.run();
    assert_eq!(s.count_all(is_fetch), 0);
    assert_eq!(s.send_to(h, b), Err(SendError::Paused));
    s.pause(h, false);
    s.pause(b, true);
    s.copy_text(h, "z");
    s.run();
    assert_eq!(s.text(b), None);
    s.pause(b, false);
    s.copy_text(h, "ok");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("ok"));
}

#[test]
fn revoking_permission_releases_only_owned_token() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "milik-tetituts");
    s.run();
    assert_eq!(s.text(b).as_deref(), Some("milik-tetituts"));
    let token = s.nodes[b].handle.token();
    s.set_perms(
        h,
        b,
        full_perms(),
        Perms {
            clip_write: false,
            ..full_perms()
        },
    );
    s.run();
    assert_eq!(s.nodes[b].released, [token]);
    assert_eq!(s.text(b), None);

    // Pengguna menyalin sendiri sebelum pencabutan: isinya tidak dihapus.
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "milik-tetituts");
    s.run();
    s.copy_text(b, "milik-pengguna");
    s.set_perms(
        h,
        b,
        full_perms(),
        Perms {
            clip_write: false,
            ..full_perms()
        },
    );
    s.run();
    assert!(s.nodes[b].released.is_empty());
    assert_eq!(s.text(b).as_deref(), Some("milik-pengguna"));
}

fn peer_info_for_hub(s: &Sim, h: NodeId, session: u64, clip_write: bool) -> PeerInfo {
    PeerInfo {
        name: s.nodes[h].name.clone(),
        role: Role::Controller,
        session,
        mine: Perms {
            clip_write,
            ..full_perms()
        },
        theirs: full_perms(),
        caps: ClipSync::hello_caps(s.nodes[h].caps),
    }
}

fn env_of(s: &Sim, n: NodeId) -> Env {
    Env {
        now: s.now,
        token: s.nodes[n].clip.change_token(),
    }
}

#[test]
fn perm_revoked_while_disconnected_releases_on_reconnect() {
    for user_copied in [false, true] {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "milik-tetituts");
        s.run();
        let token = s.nodes[b].handle.token();
        let hid = s.id(h);
        let env = env_of(&s, b);
        let o = s.nodes[b].sync.peer_down(hid, env);
        s.emit(b, o);
        if user_copied {
            s.copy_text(b, "milik-pengguna");
            s.run();
        }
        // Pencabutan tidak sampai saat terputus; peer_up membawa izin terbaru.
        let info = peer_info_for_hub(&s, h, 999, false);
        let env = env_of(&s, b);
        let o = s.nodes[b].sync.peer_up(hid, info, env);
        s.emit(b, o);
        s.run();
        if user_copied {
            assert!(s.nodes[b].released.is_empty());
            assert_eq!(s.text(b).as_deref(), Some("milik-pengguna"));
        } else {
            assert_eq!(s.nodes[b].released, [token]);
            assert_eq!(s.text(b), None);
        }
    }
}

#[test]
fn perm_revoked_for_disconnected_peer_releases_immediately() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "milik-tetituts");
    s.run();
    let token = s.nodes[b].handle.token();
    let hid = s.id(h);
    let env = env_of(&s, b);
    let o = s.nodes[b].sync.peer_down(hid, env);
    s.emit(b, o);
    let mine = Perms {
        clip_write: false,
        ..full_perms()
    };
    let env = env_of(&s, b);
    let o = s.nodes[b].sync.peer_updated(hid, mine, full_perms(), env);
    s.emit(b, o);
    s.run();
    assert_eq!(s.nodes[b].released, [token]);
    assert_eq!(s.text(b), None);
}

#[test]
fn perm_revoked_during_inflight_write_releases_and_reports_not_applied() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "x-inflight");
    run_until_publish(&mut s);
    s.set_perms(
        h,
        b,
        full_perms(),
        Perms {
            clip_write: false,
            ..full_perms()
        },
    );
    s.run();
    assert_eq!(s.text(b), None);
    assert_eq!(s.nodes[b].released.len(), 1);
    assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 0);
    assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
    assert!(!s.nodes[b].statuses.contains(&ClipboardStatus::Applied));
}

#[test]
fn pause_during_inflight_write_releases_written_content() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "x-pause");
    run_until_publish(&mut s);
    s.pause(b, true);
    s.run();
    assert_eq!(s.text(b), None);
    assert_eq!(s.nodes[b].released.len(), 1);
    assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 0);
    s.pause(b, false);
    s.run();
    assert_eq!(s.text(b), None);
}

#[test]
fn revoking_trust_releases_owned_token_and_ignores_peer() {
    let (mut s, h, t) = star(1);
    let b = t[0];
    focus_on(&mut s, h, b);
    s.copy_text(h, "isi");
    s.run();
    let token = s.nodes[b].handle.token();
    s.revoke(b, h);
    s.run();
    assert_eq!(s.nodes[b].released, [token]);
    assert_eq!(s.text(b), None);
    // Pesan dari peer yang dicabut diabaikan.
    let before = s.nodes[b].outputs.len();
    s.events.push_back(Event::Msg {
        from: h,
        to: b,
        msg: Message::ClipOffer {
            version: 9,
            origin: Origin {
                id: s.id(h),
                name: "hub".into(),
            },
            explicit: true,
            payload: ClipPayload::Text("x".into()),
        },
    });
    s.run();
    assert_eq!(s.nodes[b].outputs.len(), before);
}

#[test]
fn revoking_source_peer_drops_its_latest() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    s.copy_text(a, "x");
    s.run();
    s.revoke(h, a);
    focus_on(&mut s, h, b);
    s.run();
    assert_eq!(s.text(b), None);
}

#[test]
fn send_to_error_cases() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    let z = s.add("z");
    assert_eq!(s.send_to(a, h), Err(SendError::NotController));
    assert_eq!(s.send_to(h, z), Err(SendError::UnknownPeer));
    assert_eq!(s.send_to(h, b), Err(SendError::NothingToSend));
    s.copy_text(a, "x");
    s.run();
    assert_eq!(s.send_to(h, a), Err(SendError::NothingToSend));
    assert!(s.send_to(h, b).is_ok());
    // Unsupported: tujuan tanpa dukungan berkas.
    let mut s = Sim::new();
    let h = s.add("hub");
    let d = s.add_with_caps(
        "d",
        ClipCaps {
            text: true,
            files: false,
        },
    );
    s.link(h, d);
    s.copy_files(h, vec!["/tmp/ws14-u".into()]);
    assert_eq!(s.send_to(h, d), Err(SendError::Unsupported));
}

// ---------------------------------------------------------------- lain-lain

#[test]
fn hub_local_focus_applies_peer_copy_and_other_flows() {
    let (mut s, h, t) = star(1);
    let a = t[0];
    // fokus Local (bawaan): salinan A diterapkan di hub
    s.copy_text(a, "ke-hub");
    s.run();
    assert_eq!(s.text(h).as_deref(), Some("ke-hub"));
    // fokus ke A: salinan hub (bukan gema) ditawarkan ke A
    focus_on(&mut s, h, a);
    s.copy_text(h, "dari-hub");
    s.run();
    assert_eq!(s.text(a).as_deref(), Some("dari-hub"));
}

#[test]
fn files_flow_peer_to_peer_and_to_hub() {
    let (mut s, h, t) = file_star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_files(a, vec!["/tmp/ws14-1".into(), "/tmp/ws14-2".into()]);
    s.run();
    assert!(matches!(s.nodes[b].handle.content(), ClipContent::Files(_)));
    assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 1);
    // ke hub (fokus Local)
    s.focus(h, FocusView::Local);
    s.run();
    assert!(matches!(s.nodes[h].handle.content(), ClipContent::Files(_)));
}

#[test]
fn a_delayed_file_offer_uses_the_original_job_deadline() {
    for (elapsed, accepted) in [
        (FILE_IDLE - Duration::from_millis(1), true),
        (FILE_IDLE, false),
    ] {
        let (mut sim, hub, peers) = file_star(1);
        let dst = peers[0];
        sim.hold_files = true;
        focus_on(&mut sim, hub, dst);
        sim.copy_files(hub, vec!["/tmp/ws14-expiry".into()]);
        assert!(sim
            .events
            .iter()
            .any(|event| matches!(event, Event::NeedFiles { .. })));

        sim.advance(elapsed);
        sim.run();
        assert_eq!(offers_to(&sim, dst).len(), usize::from(accepted));
        assert_eq!(sim.nodes[hub].cancelled.len(), usize::from(!accepted));
        if !accepted {
            assert_eq!(
                sim.nodes[hub].statuses.last(),
                Some(&ClipboardStatus::Failed)
            );
        }
    }
}

#[cfg(feature = "net")]
#[test]
fn offering_a_file_does_not_reset_its_preparation_timer() {
    let (mut sim, hub, peers) = file_star(1);
    let dst = peers[0];
    sim.hold_files = true;
    focus_on(&mut sim, hub, dst);
    sim.copy_files(hub, vec!["/tmp/ws14-deadline".into()]);
    let started = sim.now;
    sim.advance(FILE_IDLE / 2);
    sim.run();
    let offer = match offers_to(&sim, dst).as_slice() {
        [(_, _, ClipPayload::Files { offer }, _)] => *offer,
        other => panic!("{other:?}"),
    };
    let env = Env {
        now: started + FILE_IDLE,
        token: sim.nodes[hub].clip.change_token(),
    };
    let expired = sim.nodes[hub].sync.expire_files(env);
    assert!(expired.contains(&Output::CancelFiles {
        peer: Endpoint::Peer(sim.id(dst)),
        offer
    }));
    assert!(sim.nodes[hub].sync.expire_files(env).is_empty());
}

#[test]
fn focus_away_cancels_unfinished_nonexplicit_file_offer() {
    let (mut s, h, t) = file_star(2);
    let (b, c) = (t[0], t[1]);
    s.hold_files = true;
    focus_on(&mut s, h, b);
    s.copy_files(h, vec!["/tmp/ws14-z".into()]);
    s.run();
    let offer = match offers_to(&s, b).as_slice() {
        [(_, _, ClipPayload::Files { offer }, _)] => *offer,
        other => panic!("{other:?}"),
    };
    focus_on(&mut s, h, c);
    assert!(s.nodes[h]
        .cancelled
        .contains(&(Endpoint::Peer(s.id(b)), offer)));
    // B melepas lease sehingga staging dibuang dan sumber diberi tahu.
    s.lease(b, None);
    assert!(!s.nodes[b].sync.expects_files(s.id(h), offer));
}

#[test]
fn fetch_timeout_reports_a_stalled_reply() {
    let (mut s, h, t) = star(2);
    let (a, b) = (t[0], t[1]);
    focus_on(&mut s, h, b);
    s.copy_text(a, "x");
    assert!(s.step()); // announce diterima, ClipFetch dikirim
    s.drop_where(|e| {
        matches!(
            e,
            Event::Msg {
                msg: Message::ClipFetch { .. },
                ..
            }
        )
    });
    s.tick(h);
    assert!(!s.nodes[h].statuses.contains(&ClipboardStatus::TimedOut));
    s.advance(FETCH_TIMEOUT);
    s.tick(h);
    assert!(s.nodes[h].statuses.contains(&ClipboardStatus::TimedOut));
    s.run();
    assert_eq!(s.text(b), None);
}

#[test]
fn busy_clipboard_retries_on_tick_then_fails() {
    let a = [1u8; 32];
    let mut c = ClipSync::new(
        [9; 32],
        "me".into(),
        ClipCaps {
            text: true,
            files: true,
        },
    );
    let env = Env {
        now: Instant::now(),
        token: 5,
    };
    c.peer_up(
        a,
        PeerInfo {
            name: "hub".into(),
            role: Role::Controller,
            session: 1,
            mine: full_perms(),
            theirs: full_perms(),
            caps: ClipSync::hello_caps(ClipCaps {
                text: true,
                files: true,
            }),
        },
        env,
    );
    c.on_target_lease_changed(Some((a, FOCUS)), env);
    let offer = Message::ClipOffer {
        version: 1,
        origin: Origin {
            id: a,
            name: "hub".into(),
        },
        explicit: false,
        payload: ClipPayload::Text("teks".into()),
    };
    let p = match c.on_message(a, &offer, env).as_slice() {
        [Output::Publish(p)] => p.clone(),
        other => panic!("{other:?}"),
    };
    assert!(c
        .publish_result(p.prepared, Err(PublishFailure::Busy), env)
        .is_empty());
    let again = c.tick(env);
    assert_eq!(again.len(), 1);
    assert!(matches!(&again[0], Output::Publish(q) if q.prepared == p.prepared));
    for _ in 0..(MAX_BUSY_RETRIES - 2) {
        c.publish_result(p.prepared, Err(PublishFailure::Busy), env);
        assert_eq!(c.tick(env).len(), 1);
    }
    let last = c.publish_result(p.prepared, Err(PublishFailure::Busy), env);
    assert!(last.contains(&Output::Status(ClipboardStatus::Failed)));
    assert!(last.iter().any(|o| matches!(
        o,
        Output::Send(_, Message::ClipResult { applied: false, .. })
    )));
    assert!(c.tick(env).is_empty());
}

#[test]
fn busy_retry_stops_when_user_copied_meanwhile() {
    let a = [1u8; 32];
    let mut c = ClipSync::new(
        [9; 32],
        "me".into(),
        ClipCaps {
            text: true,
            files: true,
        },
    );
    let env = Env {
        now: Instant::now(),
        token: 5,
    };
    c.peer_up(
        a,
        PeerInfo {
            name: "hub".into(),
            role: Role::Controller,
            session: 1,
            mine: full_perms(),
            theirs: full_perms(),
            caps: Caps::CLIP_TEXT,
        },
        env,
    );
    c.on_target_lease_changed(Some((a, FOCUS)), env);
    let offer = Message::ClipOffer {
        version: 1,
        origin: Origin {
            id: a,
            name: "hub".into(),
        },
        explicit: false,
        payload: ClipPayload::Text("teks".into()),
    };
    let p = match c.on_message(a, &offer, env).as_slice() {
        [Output::Publish(p)] => p.clone(),
        other => panic!("{other:?}"),
    };
    c.publish_result(p.prepared, Err(PublishFailure::Busy), env);
    let meta = ClipMeta {
        token: 6,
        kind: Some(ClipKind::Text { bytes: 1 }),
        sensitive: false,
        ours: false,
    };
    c.on_local_change(meta, Env { token: 6, ..env });
    let out = c.tick(env);
    assert!(!out.iter().any(|o| matches!(o, Output::Publish(_))));
    assert!(out.contains(&Output::Status(ClipboardStatus::Failed)));
}

#[test]
fn hello_caps_and_prime() {
    assert_eq!(
        ClipSync::hello_caps(ClipCaps {
            text: true,
            files: false
        }),
        Caps::CLIP_TEXT
    );
    assert_eq!(
        ClipSync::hello_caps(ClipCaps {
            text: false,
            files: true
        }),
        Caps::CLIP_FILES
    );
    assert_eq!(ClipSync::hello_caps(ClipCaps::default()), Caps::empty());
    let (mut s, h, t) = star(1);
    let a = t[0];
    focus_on(&mut s, h, a);
    // prime: isi awal tidak diumumkan; token sama diabaikan
    s.nodes[h].handle.external_set_text("awal");
    let meta = s.nodes[h].clip.peek().unwrap();
    s.nodes[h].sync.prime(meta);
    s.notify(h);
    s.run();
    assert!(s.sent.is_empty());
}

#[cfg(feature = "net")]
#[test]
fn status_converts_to_engine_status() {
    use crate::engine::api::ClipboardStatus as A;
    assert_eq!(A::from(ClipboardStatus::TooLarge), A::TooLarge);
    assert_eq!(A::from(ClipboardStatus::Idle), A::Idle);
}

// ---------------------------------------------------------------- 16

#[test]
fn secret_text_never_appears_in_debug_output() {
    const SECRET: &str = "RAHASIA-ws14-7f3a9c1e";
    let raw = Message::ClipData {
        version: 1,
        text: SECRET.into(),
    };
    assert!(
        format!("{raw:?}").contains(SECRET),
        "kontrol: Debug mentah memuat teks"
    );

    let mut s = Sim::new();
    let h = s.add("hub");
    let a = s.add("a");
    let b = s.add("b");
    let c = s.add("c");
    s.link(h, a);
    s.link(h, b);
    s.link(h, c);
    // peer -> hub -> peer (otomatis), hub lokal, eksplisit, ditolak, dipalsukan, dijeda
    focus_on(&mut s, h, b);
    s.copy_text(a, SECRET);
    s.run();
    assert_eq!(s.text(b).as_deref(), Some(SECRET));
    s.copy_text(h, SECRET);
    s.run();
    s.send_to(h, c).unwrap();
    s.run();
    s.events.push_back(Event::Msg {
        from: a,
        to: h,
        msg: Message::ClipOffer {
            version: 1,
            origin: Origin {
                id: [5; 32],
                name: "palsu".into(),
            },
            explicit: true,
            payload: ClipPayload::Text(SECRET.into()),
        },
    });
    s.run();
    s.focus(h, FocusView::Local);
    s.copy_text(a, SECRET);
    s.pause(h, true);
    s.copy_text(a, SECRET);
    let _ = s.send_to(h, c);
    s.run();
    s.revoke(h, a);
    // Publikasi, Offer, Payload, galat
    let pubn = s.nodes[b]
        .outputs
        .iter()
        .find_map(|o| match o {
            Output::Publish(p) => Some(p.clone()),
            _ => None,
        })
        .unwrap();
    let mut dump = s.debug_dump();
    dump.push(format!("{pubn:?}"));
    dump.push(format!("{:?}", CPayload::Text(SECRET.into())));
    dump.push(format!(
        "{:?}",
        Offer {
            source: [1; 32],
            session: 1,
            version: 1,
            explicit: false,
            payload: CPayload::Text(SECRET.into())
        }
    ));
    for e in [
        SendError::NotController,
        SendError::UnknownPeer,
        SendError::NothingToSend,
        SendError::Permission,
        SendError::Paused,
        SendError::Unsupported,
    ] {
        dump.push(format!("{e:?}"));
    }
    for r in [
        Reject::Untrusted,
        Reject::NoFocus,
        Reject::Permission,
        Reject::Paused,
        Reject::TooLarge,
        Reject::Stale,
        Reject::Session,
        Reject::Exhausted,
    ] {
        dump.push(format!("{r:?}"));
    }
    for f in [
        PublishFailure::Changed,
        PublishFailure::Busy,
        PublishFailure::Failed,
    ] {
        dump.push(format!("{f:?}"));
    }
    assert!(dump.len() > 30);
    for line in &dump {
        assert!(!line.contains(SECRET), "bocor: {line}");
    }
    // Teks yang SAMA tidak hanya disensor: ukuran tetap terlihat.
    assert!(dump.iter().any(|l| l.contains("bytes")));
}

// ---- Perbaikan 2: penarikan tulisan, langsung pada ClipSync

const HUB_ID: DeviceId = [1; 32];

fn wd_perms(w: bool) -> Perms {
    Perms {
        clip_read: true,
        clip_write: w,
        ..Perms::default()
    }
}

fn wd_info() -> PeerInfo {
    PeerInfo {
        name: "hub".into(),
        role: Role::Controller,
        session: 1,
        mine: wd_perms(true),
        theirs: wd_perms(true),
        caps: ClipSync::hello_caps(ClipCaps {
            text: true,
            files: true,
        }),
    }
}

/// Tujuan dengan lease Focus dari hub yang baru menerima ClipOffer: satu Publish.
fn wd_setup() -> (ClipSync, Env, Publication) {
    let mut c = ClipSync::new(
        [9; 32],
        "me".into(),
        ClipCaps {
            text: true,
            files: true,
        },
    );
    let env = Env {
        now: Instant::now(),
        token: 5,
    };
    c.peer_up(HUB_ID, wd_info(), env);
    c.on_target_lease_changed(Some((HUB_ID, LeasePurpose::Focus)), env);
    let offer = Message::ClipOffer {
        version: 1,
        origin: Origin {
            id: HUB_ID,
            name: "hub".into(),
        },
        explicit: false,
        payload: ClipPayload::Text("teks".into()),
    };
    let p = match c.on_message(HUB_ID, &offer, env).as_slice() {
        [Output::Publish(p)] => p.clone(),
        other => panic!("{other:?}"),
    };
    (c, env, p)
}

fn wd_result(o: &[Output], applied: bool) -> bool {
    o.iter().any(|o| {
        matches!(o, Output::Send(to, Message::ClipResult { applied: a, .. })
            if *to == HUB_ID && *a == applied)
    })
}

/// Hasil `Ok` dari tulisan yang ditarik: dilepas, tidak diterapkan.
fn assert_withdrawn_ok(c: &mut ClipSync, p: &Publication, env: Env) {
    let o = c.publish_result(p.prepared, Ok(42), env);
    assert!(o.contains(&Output::Release { token: 42 }), "{o:?}");
    assert!(!o.contains(&Output::Status(ClipboardStatus::Applied)));
    assert!(wd_result(&o, false) && !wd_result(&o, true), "{o:?}");
    assert_eq!(c.clip.owned_token(), None);
    assert!(c.retry.is_none() && c.inflight.is_empty());
}

#[test]
fn late_busy_cannot_replace_a_newer_retry() {
    let (mut c, env, old) = wd_setup();
    let offer = Message::ClipOffer {
        version: 2,
        origin: Origin {
            id: HUB_ID,
            name: "hub".into(),
        },
        explicit: false,
        payload: ClipPayload::Text("baru".into()),
    };
    let [Output::Publish(new)] = &c.on_message(HUB_ID, &offer, env)[..] else {
        panic!()
    };
    let busy = Err(PublishFailure::Busy);
    assert!(c.publish_result(new.prepared, busy, env).is_empty());
    let failed = c.publish_result(old.prepared, busy, env);
    assert_eq!(
        failed,
        vec![Output::Send(
            HUB_ID,
            Message::ClipResult {
                version: 1,
                applied: false
            }
        )]
    );
    // Versi duplikat ditolak dan tidak boleh menghapus retry yang sah.
    assert!(wd_result(&c.on_message(HUB_ID, &offer, env), false));
    assert_eq!(c.tick(env), vec![Output::Publish(new.clone())]);
    assert!(c.tick(env).is_empty());
}

#[test]
fn busy_retry_pending_then_pause_fails_without_orphan_inflight() {
    let (mut c, env, p) = wd_setup();
    assert!(c
        .publish_result(p.prepared, Err(PublishFailure::Busy), env)
        .is_empty());
    let o = c.set_paused(true, env);
    assert!(
        c.retry.is_none() && c.inflight.is_empty(),
        "entri inflight yatim"
    );
    assert!(wd_result(&o, false), "{o:?}");
    assert!(o.contains(&Output::Status(ClipboardStatus::Failed)));
    let mut rest = c.tick(env);
    rest.extend(c.set_paused(false, env));
    rest.extend(c.tick(env));
    assert!(!rest.iter().any(|o| matches!(o, Output::Publish(_))));
    assert!(c.retry.is_none() && c.inflight.is_empty());
}

#[test]
fn pause_then_unpause_before_result_still_releases() {
    let (mut c, env, p) = wd_setup();
    c.set_paused(true, env);
    c.set_paused(false, env);
    assert_withdrawn_ok(&mut c, &p, env);
}

#[test]
fn revoke_then_reconnect_before_result_releases() {
    let (mut c, env, p) = wd_setup();
    c.revoke(HUB_ID, env);
    c.peer_up(HUB_ID, wd_info(), env);
    assert_withdrawn_ok(&mut c, &p, env);
}

#[test]
fn write_permission_off_then_on_before_result_releases() {
    let (mut c, env, p) = wd_setup();
    c.peer_updated(HUB_ID, wd_perms(false), wd_perms(true), env);
    c.peer_updated(HUB_ID, wd_perms(true), wd_perms(true), env);
    assert_withdrawn_ok(&mut c, &p, env);
}

// ---- Perbaikan 3: ClipResult/Status hanya ke sesi yang sama dan peer yang masih dipercaya

fn n_send(o: &[Output]) -> usize {
    o.iter().filter(|o| matches!(o, Output::Send(..))).count()
}

fn n_publish(o: &[Output]) -> usize {
    o.iter().filter(|o| matches!(o, Output::Publish(_))).count()
}

#[test]
fn busy_retry_of_old_session_not_failed_into_new_session() {
    let (mut c, env, p) = wd_setup();
    assert!(c
        .publish_result(p.prepared, Err(PublishFailure::Busy), env)
        .is_empty());
    c.peer_down(HUB_ID, env);
    c.peer_up(
        HUB_ID,
        PeerInfo {
            session: 2,
            ..wd_info()
        },
        env,
    );
    let o = c.tick(env);
    assert_eq!(n_send(&o), 0, "ClipResult sesi lama ke sesi baru: {o:?}");
    assert!(!o.contains(&Output::Status(ClipboardStatus::Failed)));
    assert_eq!(n_publish(&o), 0);
    assert!(c.retry.is_none() && c.inflight.is_empty());
}

#[test]
fn write_permission_off_while_disconnected_then_reconnect_releases() {
    let (mut c, env, p) = wd_setup();
    c.peer_down(HUB_ID, env);
    c.peer_updated(HUB_ID, wd_perms(false), wd_perms(true), env);
    c.peer_up(
        HUB_ID,
        PeerInfo {
            session: 2,
            ..wd_info()
        },
        env,
    );
    let o = c.publish_result(p.prepared, Ok(42), env);
    assert!(o.contains(&Output::Release { token: 42 }), "{o:?}");
    assert!(!o.contains(&Output::Status(ClipboardStatus::Applied)));
    assert_eq!(c.clip.owned_token(), None);
}

#[test]
fn busy_then_revoke_drops_silently() {
    let (mut c, env, p) = wd_setup();
    assert!(c
        .publish_result(p.prepared, Err(PublishFailure::Busy), env)
        .is_empty());
    let mut all = c.revoke(HUB_ID, env);
    assert!(c.retry.is_none() && c.inflight.is_empty());
    all.extend(c.peer_up(HUB_ID, wd_info(), env));
    all.extend(c.tick(env));
    assert_eq!(n_send(&all), 0, "{all:?}");
    assert_eq!(n_publish(&all), 0, "{all:?}");
}

#[test]
fn busy_peer_down_then_pause_drops_silently() {
    let (mut c, env, p) = wd_setup();
    assert!(c
        .publish_result(p.prepared, Err(PublishFailure::Busy), env)
        .is_empty());
    let mut all = c.peer_down(HUB_ID, env);
    all.extend(c.set_paused(true, env));
    assert!(c.retry.is_none() && c.inflight.is_empty());
    assert_eq!(n_send(&all), 0, "{all:?}");
}

#[test]
fn revoke_or_permission_off_of_other_peer_keeps_write() {
    const OTHER: DeviceId = [2; 32];
    let (mut c, env, p) = wd_setup();
    let other = PeerInfo {
        name: "lain".into(),
        ..wd_info()
    };
    c.peer_up(OTHER, other, env);
    c.peer_updated(OTHER, wd_perms(false), wd_perms(true), env);
    c.revoke(OTHER, env);
    let o = c.publish_result(p.prepared, Ok(42), env);
    assert!(
        o.contains(&Output::Status(ClipboardStatus::Applied)),
        "{o:?}"
    );
    assert!(wd_result(&o, true), "{o:?}");
    assert!(!o.iter().any(|o| matches!(o, Output::Release { .. })));
    assert_eq!(c.clip.owned_token(), Some(42));
}

#[test]
fn new_session_without_peer_down_drops_staged_files_silently() {
    let (mut c, env, _) = wd_setup();
    let perms = Perms {
        files_send: true,
        files_receive: true,
        ..wd_perms(true)
    };
    c.peer_updated(HUB_ID, perms, perms, env);
    let offer = Message::ClipOffer {
        version: 2,
        origin: Origin {
            id: HUB_ID,
            name: "hub".into(),
        },
        explicit: false,
        payload: ClipPayload::Files { offer: [7; 16] },
    };
    c.on_message(HUB_ID, &offer, env);
    assert!(c.expects_files(HUB_ID, [7; 16]));
    let o = c.peer_up(
        HUB_ID,
        PeerInfo {
            session: 2,
            ..wd_info()
        },
        env,
    );
    assert!(!c.expects_files(HUB_ID, [7; 16]));
    assert_eq!(n_send(&o), 0, "ClipResult sesi lama ke sesi baru: {o:?}");
    assert!(o.iter().any(|o| matches!(o, Output::CancelFiles { .. })));
}

fn s2() -> PeerInfo {
    PeerInfo {
        session: 2,
        ..wd_info()
    }
}

/// Tulisan berjalan ditarik, sesi baru tanpa peer_down, lalu Ok: dilepas tanpa ClipResult.
#[test]
fn withdrawn_then_new_session_ok_released_silently() {
    let (mut c, env, p) = wd_setup();
    c.set_paused(true, env);
    c.set_paused(false, env);
    c.peer_up(HUB_ID, s2(), env);
    let o = c.publish_result(p.prepared, Ok(42), env);
    assert_eq!(o, vec![Output::Release { token: 42 }], "{o:?}");
    assert_eq!(c.clip.owned_token(), None);
}

/// Izin tulis mati hanya terlihat lewat peer_up, lalu hidup lagi sebelum Ok: tetap dilepas.
#[test]
fn perm_off_seen_only_at_peer_up_withdraws_inflight() {
    let (mut c, env, p) = wd_setup();
    c.peer_down(HUB_ID, env);
    let off = PeerInfo {
        mine: wd_perms(false),
        ..s2()
    };
    c.peer_up(HUB_ID, off, env);
    c.peer_updated(HUB_ID, wd_perms(true), wd_perms(true), env);
    let o = c.publish_result(p.prepared, Ok(42), env);
    assert!(o.contains(&Output::Release { token: 42 }), "{o:?}");
}

fn ongoing_mesh_fetch() -> (Sim, NodeId, NodeId) {
    let (mut s, peers) = mesh(2);
    let (from, to) = (peers[0], peers[1]);
    s.copy_text(from, "remote");
    while !s.events.iter().any(|ev| {
        matches!(
            ev,
            Event::Msg {
                msg: Message::ClipData { .. },
                ..
            }
        )
    }) {
        assert!(s.step());
    }
    (s, from, to)
}

fn sample_fetch(s: &mut Sim, from: NodeId, to: NodeId, age: Duration) -> Vec<Output> {
    let env = Env {
        now: s.now,
        token: s.nodes[to].clip.change_token(),
    };
    let source = s.id(from);
    s.nodes[to].sync.tick_with_progress(env, |peer, version| {
        assert_eq!(peer, source);
        assert_eq!(version, 1);
        Some(env.now - age)
    })
}

#[test]
fn progress_for_the_requested_text_keeps_a_slow_fetch_alive() {
    let (mut s, from, to) = ongoing_mesh_fetch();
    for _ in 0..15 {
        s.advance(Duration::from_secs(4));
        assert!(sample_fetch(&mut s, from, to, Duration::from_secs(1)).is_empty());
    }
    s.run();
    assert_eq!(s.text(to).as_deref(), Some("remote"));
    assert_eq!(s.nodes[to].handle.writes().len(), 1);
}

#[test]
fn stalled_and_overlong_text_replies_expire_and_late_data_is_discarded() {
    for (elapsed, age) in [
        (FETCH_TIMEOUT * 3, FETCH_TIMEOUT),
        (MAX_FETCH_DURATION, Duration::ZERO),
    ] {
        let (mut s, from, to) = ongoing_mesh_fetch();
        s.advance(elapsed);
        assert_eq!(
            sample_fetch(&mut s, from, to, age),
            [Output::Status(ClipboardStatus::TimedOut)]
        );
        assert!(sample_fetch(&mut s, from, to, Duration::ZERO).is_empty());
        s.run();
        assert!(s.nodes[to].handle.writes().is_empty());
    }
}

#[test]
fn slow_incoming_text_never_overwrites_a_new_local_copy() {
    let (mut s, from, to) = ongoing_mesh_fetch();
    s.advance(FETCH_TIMEOUT * 2);
    assert!(sample_fetch(&mut s, from, to, Duration::ZERO).is_empty());
    s.copy_text(to, "newer local");
    s.run();
    assert_eq!(s.text(to).as_deref(), Some("newer local"));
    assert!(s.nodes[to].handle.writes().is_empty());
}
