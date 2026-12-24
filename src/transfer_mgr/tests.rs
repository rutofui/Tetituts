use super::*;
use crate::proto::{decode, encode, MAX_MSG_BYTES};
use crate::transfer_manifest::{self, EntryKind, ManifestEntry};

const ME: DeviceId = [1; 32];
const B: DeviceId = [2; 32];
const C: DeviceId = [3; 32];
const OFFER: OfferId = [7; 16];

fn all_perms() -> Perms {
    Perms {
        control: true,
        broadcast: true,
        clip_read: true,
        clip_write: true,
        files_send: true,
        files_receive: true,
    }
}

fn env(perms: Perms, route: RouteClass, controller: bool) -> PeerEnv {
    PeerEnv {
        connected: true,
        perms,
        route,
        peer_is_controller: controller,
        lease_active: false,
    }
}

fn mgr() -> TransferMgr {
    TransferMgr::new(
        Origin {
            id: ME,
            name: "me".into(),
        },
        Limits::default(),
    )
}

/// Mgr dengan B (pengendali/hub bagi kita) dan C tersambung, semua izin.
fn mgr_with(peers: &[(DeviceId, bool)]) -> (TransferMgr, Instant) {
    let now = Instant::now();
    let mut m = mgr();
    for (p, controller) in peers {
        m.set_peer(now, *p, env(all_perms(), RouteClass::Fast, *controller));
    }
    (m, now)
}

fn fw(path: &str, size: u64) -> EntryWire {
    EntryWire {
        path: path.into(),
        kind: EntryKindWire::File,
        size,
    }
}

fn dw(path: &str) -> EntryWire {
    EntryWire {
        path: path.into(),
        kind: EntryKindWire::Directory,
        size: 0,
    }
}

fn offer_to(dest: DeviceId, origin: DeviceId, entries: Vec<EntryWire>) -> Message {
    let files = entries
        .iter()
        .filter(|e| e.kind == EntryKindWire::File)
        .count();
    Message::TransferOffer {
        offer: OFFER,
        origin: Origin {
            id: origin,
            name: "o".into(),
        },
        destination: dest,
        purpose: Purpose::Drop,
        entries,
        hashes: vec![[9; 32]; files],
    }
}

fn msgs(effects: &[Effect], peer: DeviceId) -> Vec<Message> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send { peer: p, msg } if *p == peer => Some(msg.clone()),
            _ => None,
        })
        .collect()
}

fn states(effects: &[Effect]) -> Vec<TransferState> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Emit(EngineEvent::Transfer { state, .. }) => Some(state.clone()),
            _ => None,
        })
        .collect()
}

fn count(effects: &[Effect], f: impl Fn(&Effect) -> bool) -> usize {
    effects.iter().filter(|e| f(e)).count()
}

fn is_cleanup(e: &Effect) -> bool {
    matches!(e, Effect::Cleanup { .. })
}

/// Generasi percobaan terkini tawaran `OFFER` (yang dilaporkan pekerja terkini).
fn cur(m: &TransferMgr) -> u64 {
    m.xfers.get(&OFFER).expect("ada").flags.attempt
}

fn view(m: &TransferMgr) -> TransferView {
    m.views().into_iter().next().expect("ada tampilan")
}

fn state_of(m: &TransferMgr, offer: OfferId) -> TransferState {
    m.views()
        .into_iter()
        .find(|v| v.offer == offer)
        .expect("ada")
        .state
}

fn start_receive(effects: &[Effect]) -> Option<(bool, JobFlags)> {
    effects.iter().find_map(|e| match e {
        Effect::StartReceive { resume, flags, .. } => Some((*resume, flags.clone())),
        _ => None,
    })
}

fn publish_of(effects: &[Effect]) -> Option<Vec<(u32, PublishAction)>> {
    effects.iter().find_map(|e| match e {
        Effect::Publish { actions, .. } => Some(actions.clone()),
        _ => None,
    })
}

/// Terima tawaran masuk dari B sampai `Accepted`; kembalikan efek akhir.
fn receive_until_accepted(
    m: &mut TransferMgr,
    now: Instant,
    entries: Vec<EntryWire>,
    pos: Option<(u32, u64)>,
) {
    m.set_auto_accept(true);
    let e = m.on_message(now, B, &offer_to(ME, B, entries));
    assert!(start_receive(&e).is_some(), "{e:?}");
    let e = m.receiver_ready(now, OFFER, cur(m), Ok(pos));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer { accept: true, .. }]
    ));
}

fn validated(entries: &[(&str, EntryKind, u64)]) -> ValidatedManifest {
    transfer_manifest::validate(
        entries
            .iter()
            .map(|(p, k, s)| ManifestEntry {
                path: (*p).into(),
                kind: *k,
                size: *s,
            })
            .collect(),
    )
    .unwrap()
}

/// Keluar: SendFiles sampai `Offered` terkirim.
fn send_until_offered(m: &mut TransferMgr, now: Instant, size: u64) -> Vec<Effect> {
    send_purpose_until_offered(m, now, size, Purpose::Drop)
}

fn send_purpose_until_offered(
    m: &mut TransferMgr,
    now: Instant,
    size: u64,
    purpose: Purpose,
) -> Vec<Effect> {
    let e = m.send_files(now, OFFER, B, B, vec![PathBuf::from("/x/a.txt")], purpose);
    assert!(matches!(e[0], Effect::BuildManifest { .. }), "{e:?}");
    m.manifest_ready(
        now,
        OFFER,
        ManifestOutcome::Ready {
            manifest: validated(&[("a.txt", EntryKind::File, size)]),
            hashes: vec![[9; 32]],
        },
    )
}

// ------------------------------------------------------------ alur keluar

fn preparing(prepared: u32) -> Message {
    Message::TransferPreparing {
        offer: OFFER,
        prepared,
    }
}

#[test]
fn destination_setup_cannot_skip_acceptance_or_claim_an_unstarted_replay() {
    let done = Message::TransferDone {
        offer: OFFER,
        entries: vec![(0, EntryOutcome::Published { renamed: None })],
    };
    let verified = Message::TransferVerified { offer: OFFER };
    for setup in [false, true] {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 1);
        if setup {
            m.on_message(now, B, &preparing(0));
        }
        assert!(m.on_message(now, B, &verified).is_empty());
        assert!(m.on_message(now, B, &done).is_empty());
        m.peer_gone(now, B);
        assert_eq!(view(&m).state, TransferState::Suspended);
        assert!(view(&m).destination_progress.is_none());
        m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
        assert!(m.on_message(now, B, &done).is_empty());
        assert!(m.on_message(now, B, &verified).is_empty());
        assert_eq!(view(&m).state, TransferState::Offered);
        m.on_message(now, B, &answer(OFFER, true, Some((0, 0)), None));
        m.peer_gone(now, B);
        m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
        m.on_message(now, B, &verified);
        assert_eq!(view(&m).state, TransferState::Verified);
        m.on_message(now, B, &done);
        assert!(matches!(view(&m).state, TransferState::Done { .. }));
    }
}

#[test]
fn destination_setup_is_scoped_to_the_manifest_peer_and_attempt() {
    let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
    send_until_offered(&mut m, now, 8);
    let accepted = now + ANSWER_TIMEOUT - Duration::from_secs(1);
    assert!(m.on_message(accepted, C, &preparing(0)).is_empty());
    assert!(m.on_message(accepted, B, &preparing(2)).is_empty());
    assert_eq!(view(&m).state, TransferState::Offered);
    assert_eq!(m.xfers[&OFFER].deadline, Some(now + ANSWER_TIMEOUT));
    let e = m.on_message(accepted, B, &preparing(0));
    assert_eq!(states(&e), vec![TransferState::Accepted]);
    assert!(!e.iter().any(|e| matches!(e, Effect::StartSend { .. })));
    let v = view(&m);
    assert_eq!(v.done, 0);
    assert_eq!(v.destination_progress.unwrap().total, 1);
    assert!(m.progress(accepted, OFFER, cur(&m), 8).is_empty());
    assert!(m.on_message(accepted, B, &preparing(0)).is_empty());
    let late = accepted + SETUP_IDLE - Duration::from_secs(1);
    m.on_message(late, B, &preparing(1));
    assert_eq!(view(&m).destination_progress.unwrap().prepared, 1);
    assert_eq!(m.xfers[&OFFER].deadline, Some(late + SETUP_IDLE));
    for n in [1, 0, 2] {
        assert!(m
            .on_message(late + Duration::from_secs(1), B, &preparing(n))
            .is_empty());
        assert_eq!(m.xfers[&OFFER].deadline, Some(late + SETUP_IDLE));
    }
    // The valid data connection may overtake the answer on the control stream.
    assert_eq!(m.claim_data_connection(late, B, OFFER), Ok(DataRole::Send));
    assert_eq!(
        m.claim_data_connection(late, B, OFFER),
        Err(DataReject::AlreadyClaimed)
    );
    let e = m.on_message(late, B, &answer(OFFER, true, Some((0, 0)), None));
    assert_eq!(count(&e, |e| matches!(e, Effect::StartSend { .. })), 1);
    assert!(view(&m).destination_progress.is_none());
    assert!(m.on_message(late, B, &preparing(1)).is_empty());
    assert!(m.xfers[&OFFER].deadline.is_none());
    m.progress(late, OFFER, cur(&m), 4);
    assert_eq!(view(&m).state, TransferState::Running);
}

#[test]
fn destination_setup_deadlines_hold_even_when_the_timer_is_late() {
    for first in [false, true] {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 8);
        let at = now + Duration::from_secs(56);
        let end = if first {
            now + ANSWER_TIMEOUT
        } else {
            m.on_message(at, B, &preparing(0));
            at + SETUP_IDLE
        };
        assert_eq!(
            m.claim_data_connection(end, B, OFFER),
            Err(DataReject::Expired)
        );
        let e = m.on_message(end, B, &preparing(1));
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(
            view(&m).state,
            TransferState::Failed {
                why: if first { "no_answer" } else { "setup_timeout" }.into(),
            }
        );
        assert!(view(&m).destination_progress.is_none());
        assert!(m
            .on_message(end, B, &answer(OFFER, true, Some((0, 0)), None))
            .is_empty());
    }
    let (mut m, now) = mgr_with(&[(B, false)]);
    m.set_auto_accept(true);
    let e = m.on_message(
        now,
        B,
        &offer_to(ME, B, (0..10).map(|i| fw(&i.to_string(), 0)).collect()),
    );
    let (_, flags) = start_receive(&e).unwrap();
    assert_eq!(msgs(&e, B), vec![preparing(0)]);
    assert!(m
        .receiver_preparing(now, OFFER, flags.attempt + 1, 2)
        .is_empty());
    assert!(m.on_message(now, B, &preparing(3)).is_empty());
    assert_eq!(
        m.claim_data_connection(now, B, OFFER),
        Err(DataReject::BadState)
    );
    for i in 1..=5 {
        let t = now + Duration::from_secs(i * 45);
        let e = m.receiver_preparing(t, OFFER, flags.attempt, i as u32);
        assert_eq!(msgs(&e, B), vec![preparing(i as u32)]);
    }
    assert_eq!(m.xfers[&OFFER].deadline, Some(now + SETUP_LIMIT));
    let e = m.receiver_preparing(now + SETUP_LIMIT, OFFER, flags.attempt, 6);
    assert!(flags.is_cancelled());
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(
        view(&m).state,
        TransferState::Failed {
            why: "setup_timeout".into()
        }
    );
    assert!(m
        .receiver_ready(now + SETUP_LIMIT, OFFER, flags.attempt, Ok(None))
        .is_empty());
}

#[test]
fn destination_setup_relay_forwards_only_the_receivers_progress_and_final_decision() {
    for success in [false, true] {
        let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
        m.on_message(
            now,
            B,
            &offer_to(C, B, vec![fw("a", 10), fw("b", 0), dw("c")]),
        );
        let at = now + ANSWER_TIMEOUT - Duration::from_secs(2);
        assert!(m.on_message(at, B, &preparing(0)).is_empty());
        let e = m.on_message(at, C, &preparing(0));
        assert_eq!(msgs(&e, B), vec![preparing(0)]);
        assert!(msgs(&e, C).is_empty());
        assert!(!e.iter().any(|e| matches!(e, Effect::StartRelay { .. })));
        assert!(m.on_message(at, C, &preparing(1)).is_empty());
        let t = at + PROGRESS_INTERVAL;
        assert_eq!(
            msgs(&m.on_message(t, C, &preparing(2)), B),
            vec![preparing(2)]
        );
        let reply = if success {
            answer(OFFER, true, Some((0, 0)), None)
        } else {
            answer(OFFER, false, None, Some(RejectReason::NoSpace))
        };
        let e = m.on_message(at + Duration::from_secs(40), C, &reply);
        assert_eq!(msgs(&e, B), vec![reply]);
        assert!(view(&m).destination_progress.is_none());
        assert_eq!(
            count(&e, |e| matches!(e, Effect::StartRelay { .. })),
            usize::from(success)
        );
        if !success {
            assert_eq!(
                view(&m).state,
                TransferState::Failed {
                    why: "no_space".into()
                }
            );
        }
    }
}

#[test]
fn destination_setup_keeps_clipboard_deadlines_and_revocation_in_force() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_purpose_until_offered(&mut m, now, 4, Purpose::Clipboard);
    let deadline = m.xfers[&OFFER].deadline;
    assert!(m
        .on_message(now + Duration::from_secs(1), B, &preparing(1))
        .is_empty());
    assert_eq!(m.xfers[&OFFER].deadline, deadline);
    assert!(view(&m).destination_progress.is_none());

    for revoke in [false, true] {
        let (mut m, now) = mgr_with(&[(B, false)]);
        m.set_auto_accept(true);
        let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 0)]));
        let (_, flags) = start_receive(&e).unwrap();
        let e = if revoke {
            m.peer_revoked(now, B)
        } else {
            m.cancel(now, OFFER)
        };
        assert!(flags.is_cancelled());
        assert!(view(&m).destination_progress.is_none());
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(m
            .receiver_preparing(now, OFFER, flags.attempt, 1)
            .is_empty());
        assert!(m
            .receiver_ready(now, OFFER, flags.attempt, Ok(None))
            .is_empty());
        assert_eq!(m.active_count(), 0);
    }
}

#[test]
fn fresh_offer_cannot_be_completed_before_verification() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 100);
    let effects = m.on_message(
        now,
        B,
        &Message::TransferDone {
            offer: OFFER,
            entries: vec![],
        },
    );
    assert!(effects.is_empty());
    assert_eq!(state_of(&m, OFFER), TransferState::Offered);
}

#[test]
fn incomplete_or_duplicate_results_never_report_a_successful_send() {
    let saved = EntryOutcome::Published { renamed: None };
    for entries in [
        vec![(0, saved.clone())],
        vec![(0, saved.clone()), (0, saved.clone())],
        vec![(0, saved.clone()), (2, saved.clone())],
    ] {
        let (mut m, now) = mgr_with(&[(B, false)]);
        m.send_files(
            now,
            OFFER,
            B,
            B,
            vec!["/a".into(), "/b".into()],
            Purpose::Drop,
        );
        m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[("a", EntryKind::File, 1), ("b", EntryKind::File, 1)]),
                hashes: vec![[9; 32]; 2],
            },
        );
        m.on_message(now, B, &answer(OFFER, true, Some((0, 0)), None));
        m.on_message(now, B, &Message::TransferVerified { offer: OFFER });
        let e = m.on_message(
            now,
            B,
            &Message::TransferDone {
                offer: OFFER,
                entries,
            },
        );
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "verify_failed".into()
            }
        );
        assert_eq!(count(&e, is_cleanup), 1);
    }
}

#[test]
fn reconnect_at_the_retention_deadline_cannot_restart_the_sender() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 10);
    m.peer_gone(now, B);
    assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
    let expiry = now + Duration::from_secs(m.limits.suspend_retain_secs);
    let effects = m.set_peer(expiry, B, env(all_perms(), RouteClass::Fast, false));
    assert_eq!(count(&effects, is_cleanup), 1);
    assert_eq!(m.active_count(), 0);
    assert!(!msgs(&effects, B)
        .iter()
        .any(|msg| matches!(msg, Message::TransferOffer { .. })));
}

#[test]
fn repeated_offer_at_the_retention_deadline_cannot_restart_the_receiver() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    let entries = vec![fw("f", 10)];
    receive_until_accepted(&mut m, now, entries.clone(), Some((0, 0)));
    m.peer_gone(now, B);
    m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
    assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
    let expiry = now + Duration::from_secs(m.limits.suspend_retain_secs);
    let effects = m.on_message(expiry, B, &offer_to(ME, B, entries));
    assert!(start_receive(&effects).is_none());
    assert_eq!(count(&effects, is_cleanup), 1);
    assert_eq!(m.active_count(), 0);
    assert!(msgs(&effects, B).contains(&Message::TransferCancel {
        offer: OFFER,
        why: CancelReason::Timeout,
    }));
}

#[test]
fn retained_drag_reply_survives_eviction_of_its_history_row() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    let mut drag = offer_to(ME, B, vec![fw("drag", 1)]);
    if let Message::TransferOffer { purpose, .. } = &mut drag {
        *purpose = Purpose::Drag;
    }
    m.on_message(now, B, &drag);
    m.answer(now, OFFER, false);
    for i in 0..MAX_XFERS_PER_PEER {
        let id = [100 + i as u8; 16];
        let mut next = offer_to(ME, B, vec![fw("other", 1)]);
        if let Message::TransferOffer { offer, .. } = &mut next {
            *offer = id;
        }
        m.on_message(now, B, &next);
        m.answer(now, id, false);
    }
    assert!(m.offer_record(&OFFER).is_none());
    assert!(m.known_drag(now, B, OFFER));
    assert!(!m.known_drag(now, B, [100; 16]));
    let effects = m.on_message(now, B, &drag);
    assert_eq!(
        msgs(&effects, B),
        vec![answer(OFFER, false, None, Some(RejectReason::Declined))]
    );
    assert!(m.offer_record(&OFFER).is_none());
    let expiry = now + Duration::from_secs(m.limits.suspend_retain_secs);
    assert!(!m.known_drag(expiry, B, OFFER));
}

#[test]
fn review_token_expires_with_the_offer() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.on_message(now, B, &offer_to(ME, B, vec![fw("first", 10)]));
    let old = view(&m).review.unwrap();
    assert!(m.review_matches(OFFER, &old.token));
    m.answer(now, OFFER, false);
    assert!(!m.review_matches(OFFER, &old.token));
    // The declined offer remains idempotent until the retention period ends.
    let now = now + Duration::from_secs(m.limits.suspend_retain_secs) + VIEW_RETAIN;
    m.tick(now);
    m.on_message(now, B, &offer_to(ME, B, vec![fw("second", 10)]));
    let next = view(&m).review.unwrap();
    assert_ne!(old.token, next.token);
    assert!(!m.review_matches(OFFER, &old.token));
    assert_eq!(next.entries, vec![("second".into(), 10)]);
}

#[test]
fn alur_keluar_lengkap_sampai_done() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    let e = send_until_offered(&mut m, now, 100);
    let sent = msgs(&e, B);
    let Message::TransferOffer {
        origin,
        destination,
        entries,
        hashes,
        ..
    } = &sent[0]
    else {
        panic!("{sent:?}")
    };
    assert_eq!((origin.id, *destination), (ME, B));
    assert_eq!((entries.len(), hashes.len()), (1, 1));
    assert_eq!(state_of(&m, OFFER), TransferState::Offered);
    // Data boleh tiba sebelum jawaban (parkir), sekali pakai.
    assert_eq!(m.claim_data_connection(now, B, OFFER), Ok(DataRole::Send));
    assert_eq!(
        m.claim_data_connection(now, B, OFFER),
        Err(DataReject::AlreadyClaimed)
    );
    let e = m.on_message(
        now,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 40)),
            why: None,
        },
    );
    let Some(Effect::StartSend { resume, route, .. }) =
        e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
    else {
        panic!("{e:?}")
    };
    assert_eq!((*resume, *route), (Some((0, 40)), RouteClass::Fast));
    assert_eq!(view(&m).done, 40);
    let e = m.progress(now, OFFER, cur(&m), 100);
    assert_eq!(states(&e), vec![TransferState::Running]);
    let e = m.on_message(now, B, &Message::TransferVerified { offer: OFFER });
    assert_eq!(states(&e), vec![TransferState::Verified]);
    let done = Message::TransferDone {
        offer: OFFER,
        entries: vec![(
            0,
            EntryOutcome::Published {
                renamed: Some("a (2).txt".into()),
            },
        )],
    };
    let e = m.on_message(now, B, &done);
    assert_eq!(count(&e, is_cleanup), 1);
    let TransferState::Done { entries } = state_of(&m, OFFER) else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].entry, "a.txt");
    assert_eq!(m.active_count(), 0);
}

#[test]
fn keluar_tanpa_izin_atau_peer_mati_hanya_notice() {
    let now = Instant::now();
    let mut m = mgr();
    let e = m.send_files(now, OFFER, B, B, vec!["/a".into()], Purpose::Drop);
    assert!(matches!(
        &e[..],
        [Effect::Emit(EngineEvent::Notice {
            code: "files_peer_offline",
            ..
        })]
    ));
    let perms = Perms {
        files_send: false,
        ..all_perms()
    };
    m.set_peer(now, B, env(perms, RouteClass::Fast, false));
    let e = m.send_files(now, OFFER, B, B, vec!["/a".into()], Purpose::Drop);
    assert!(matches!(
        &e[..],
        [Effect::Emit(EngineEvent::Notice {
            code: "files_no_permission",
            ..
        })]
    ));
    assert!(m.views().is_empty());
}

#[test]
fn jawaban_menolak_mengakhiri_dengan_cleanup() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 10);
    let e = m.on_message(
        now,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: false,
            resume: None,
            why: Some(RejectReason::NoSpace),
        },
    );
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Failed {
            why: "no_space".into()
        }
    );
    assert_eq!(m.active_count(), 0);
}

#[test]
fn source_change_reports_a_specific_cancellation() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 10);
    m.on_message(
        now,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        },
    );
    let e = m.data_failed(now, OFFER, cur(&m), DataFailure::SourceChanged);
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::SourceChanged
        }]
    );
    assert!(matches!(
        e.iter().find(|e| is_cleanup(e)),
        Some(Effect::Cleanup {
            reason: CleanupReason::SourceChanged,
            ..
        })
    ));
    assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
    // Hasil pekerja manifest dengan sumber berubah: tidak pernah ditawarkan.
    let e = m.send_files(now, [8; 16], B, B, vec!["/b".into()], Purpose::Drop);
    assert!(matches!(e[0], Effect::BuildManifest { .. }));
    let e = m.manifest_ready(now, [8; 16], ManifestOutcome::SourceChanged);
    assert!(msgs(&e, B).is_empty());
    assert_eq!(count(&e, is_cleanup), 1);
}

// ------------------------------------------------------------ alur masuk

#[test]
fn ws4_k2_data_idle_only_advancing_bytes_refresh_deadline() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.set_auto_accept(true);
    let mut manifest = offer_to(ME, B, vec![fw("a.txt", 100)]);
    if let Message::TransferOffer { purpose, .. } = &mut manifest {
        *purpose = Purpose::Clipboard;
    }
    let effects = m.on_message(now, B, &manifest);
    let flags = start_receive(&effects).unwrap().1;
    m.receiver_ready(now, OFFER, flags.attempt, Ok(Some((0, 0))));
    let at = |s| now + Duration::from_secs(s);
    m.progress(at(40), OFFER, flags.attempt, 20);
    m.tick(at(65));
    assert_eq!(state_of(&m, OFFER), TransferState::Running);
    m.progress(at(75), OFFER, flags.attempt, 10);
    m.progress(at(90), OFFER, flags.attempt, 20);
    m.tick(at(100));
    assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
    assert_eq!(m.active_count(), 0);
}

#[test]
fn ws4_k2_verified_or_publishing_clipboard_releases_slot_at_deadline() {
    for outgoing in [false, true] {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.limits.max_concurrent_transfers = 1;
        let path = PathBuf::from("/x/a.txt");
        if outgoing {
            m.send_files(now, OFFER, B, B, vec![path.clone()], Purpose::Clipboard);
            m.manifest_ready(
                now,
                OFFER,
                ManifestOutcome::Ready {
                    manifest: validated(&[("a.txt", EntryKind::File, 100)]),
                    hashes: vec![[9; 32]],
                },
            );
            m.on_message(
                now,
                B,
                &Message::TransferAnswer {
                    offer: OFFER,
                    accept: true,
                    resume: Some((0, 0)),
                    why: None,
                },
            );
            m.on_message(now, B, &Message::TransferVerified { offer: OFFER });
        } else {
            m.set_auto_accept(true);
            let mut manifest = offer_to(ME, B, vec![fw("a.txt", 100)]);
            if let Message::TransferOffer { purpose, .. } = &mut manifest {
                *purpose = Purpose::Clipboard;
            }
            m.on_message(now, B, &manifest);
            m.receiver_ready(now, OFFER, cur(&m), Ok(Some((0, 0))));
            assert!(publish_of(&m.receive_complete(now, OFFER, cur(&m))).is_some());
        }
        m.tick(now + Duration::from_secs(59));
        assert_eq!(state_of(&m, OFFER), TransferState::Verified);
        let expired_at = now + crate::clip_sync::FILE_IDLE;
        let expired = m.tick(expired_at);
        assert_eq!(count(&expired, is_cleanup), 1);
        assert!(msgs(&expired, B).contains(&Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::Timeout,
        }));
        assert_eq!(m.active_count(), 0);
        assert!(m
            .send_files(expired_at, [8; 16], B, B, vec![path], Purpose::Clipboard)
            .iter()
            .any(|effect| matches!(effect, Effect::BuildManifest { .. })));
    }
}

#[test]
fn alur_masuk_manual_lengkap_sampai_done() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    let entries = vec![fw("a.txt", 10), fw("b.txt", 20)];
    let e = m.on_message(now, B, &offer_to(ME, B, entries));
    // Manual: tidak ada StartReceive sampai pengguna menjawab.
    assert!(start_receive(&e).is_none());
    assert_eq!(state_of(&m, OFFER), TransferState::Offered);
    assert_eq!(view(&m).direction, TransferDirection::Receive);
    assert_eq!(m.active_count(), 0);
    // Koneksi data sebelum jawaban pengguna ditolak (bukan Accepted).
    assert_eq!(
        m.claim_data_connection(now, B, OFFER),
        Err(DataReject::BadState)
    );
    let e = m.answer(now, OFFER, true);
    assert!(start_receive(&e).is_some());
    assert_eq!(m.active_count(), 1);
    let e = m.receiver_ready(now, OFFER, cur(&m), Ok(Some((0, 0))));
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None
        }]
    );
    assert_eq!(
        m.claim_data_connection(now, B, OFFER),
        Ok(DataRole::Receive)
    );
    m.progress(now, OFFER, cur(&m), 5);
    let e = m.receive_complete(now, OFFER, cur(&m));
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferVerified { offer: OFFER }]
    );
    assert_eq!(
        publish_of(&e).unwrap(),
        vec![(0, PublishAction::Keep), (1, PublishAction::Keep)]
    );
    let e = m.publish_finished(
        now,
        OFFER,
        vec![
            (0, PublishOutcome::Published { renamed: None }),
            (1, PublishOutcome::Published { renamed: None }),
        ],
    );
    let sent = msgs(&e, B);
    assert!(matches!(&sent[0], Message::TransferDone { entries, .. } if entries.len() == 2));
    assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
    assert_eq!(m.active_count(), 0);
}

#[test]
fn terima_otomatis_langsung_start_receive() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.set_auto_accept(true);
    let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    let (resume, _) = start_receive(&e).expect("StartReceive");
    assert!(!resume);
    assert_eq!(state_of(&m, OFFER), TransferState::Accepted);
}

#[test]
fn tolak_pengguna_dan_tolak_tanpa_izin() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    let e = m.answer(now, OFFER, false);
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferAnswer {
            offer: OFFER,
            accept: false,
            resume: None,
            why: Some(RejectReason::Declined)
        }]
    );
    assert_eq!(state_of(&m, OFFER), TransferState::Declined);
    let duplicate = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    assert_eq!(msgs(&duplicate, B), msgs(&e, B));
    assert_eq!(state_of(&m, OFFER), TransferState::Declined);
    // Tanpa izin files_receive: NoPermission, tidak ada transfer.
    let (mut m, now) = mgr_with(&[]);
    let perms = Perms {
        files_receive: false,
        ..all_perms()
    };
    m.set_peer(now, B, env(perms, RouteClass::Fast, true));
    let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferAnswer {
            offer: OFFER,
            accept: false,
            resume: None,
            why: Some(RejectReason::NoPermission)
        }]
    );
    assert!(m.views().is_empty());
    // Peer tak dikenal: NoPermission juga.
    let mut m = mgr();
    let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::NoPermission),
            ..
        }]
    ));
}

#[test]
fn clipboard_file_butuh_clip_write() {
    let (mut m, now) = mgr_with(&[]);
    let perms = Perms {
        clip_write: false,
        ..all_perms()
    };
    m.set_peer(now, B, env(perms, RouteClass::Fast, true));
    let mut offer = offer_to(ME, B, vec![fw("a", 1)]);
    if let Message::TransferOffer { purpose, .. } = &mut offer {
        *purpose = Purpose::Clipboard;
    }
    let e = m.on_message(now, B, &offer);
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::NoPermission),
            ..
        }]
    ));
}

#[test]
fn manifest_tak_sah_dan_hash_salah_jumlah_ditolak() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    let bad_path = offer_to(ME, B, vec![fw("../x", 1)]);
    let e = m.on_message(now, B, &bad_path);
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::InvalidManifest),
            ..
        }]
    ));
    let mut few = offer_to(ME, B, vec![fw("a", 1), fw("b", 1)]);
    if let Message::TransferOffer { hashes, .. } = &mut few {
        hashes.pop();
    }
    let e = m.on_message(now, B, &few);
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::InvalidManifest),
            ..
        }]
    ));
    let e = m.on_message(now, B, &offer_to(ME, B, vec![]));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::InvalidManifest),
            ..
        }]
    ));
    assert!(m.views().is_empty());
}

#[test]
fn direct_and_relay_admission_use_the_smallest_route_limit_and_keep_offer_metadata() {
    for (destination, incoming, outgoing) in [
        (ME, RouteClass::Slow, RouteClass::Fast),
        (C, RouteClass::Fast, RouteClass::Slow),
        (C, RouteClass::Slow, RouteClass::Fast),
    ] {
        let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
        m.set_peer(now, B, env(all_perms(), incoming, false));
        m.set_peer(now, C, env(all_perms(), outgoing, false));
        let limit = m.limits.max_file_bytes_slow;
        let too_big = offer_to(destination, B, vec![fw("a", limit + 1)]);
        let effects = m.on_message(now, B, &too_big);
        assert_eq!(
            msgs(&effects, B),
            vec![answer(OFFER, false, None, Some(RejectReason::Unsupported))]
        );
        assert!(m.views().is_empty());
        assert!(msgs(&effects, C).is_empty());

        let offer = offer_to(
            destination,
            B,
            vec![dw("tree"), fw("tree/a", limit), fw("empty", 0)],
        );
        let effects = m.on_message(now, B, &offer);
        let record = &m.xfers[&OFFER];
        assert_eq!(record.total, limit);
        assert_eq!(record.label, "2 files");
        assert_eq!(record.deadline, Some(now + ANSWER_TIMEOUT));
        assert_eq!(record.top, [(0, "tree".into()), (2, "empty".into())]);
        if destination == ME {
            assert_eq!(record.phase, Phase::AwaitUser);
            assert_eq!(record.peer2, None);
            assert!(msgs(&effects, C).is_empty());
        } else {
            assert_eq!(record.phase, Phase::Offered);
            assert_eq!(record.peer2, Some(C));
            assert_eq!(msgs(&effects, C), std::slice::from_ref(&offer));
        }
        assert!(m.on_message(now, B, &offer).is_empty());
    }
}

#[test]
fn a_full_local_prompt_queue_does_not_consume_relay_capacity() {
    let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
    for id in 1..=MAX_PENDING_PROMPTS {
        let mut offer = offer_to(ME, B, vec![fw("one", 1)]);
        if let Message::TransferOffer { offer, .. } = &mut offer {
            *offer = [id as u8 + 16; 16];
        }
        let effects = m.on_message(now, B, &offer);
        assert_eq!(states(&effects), [TransferState::Offered]);
    }
    let extra = offer_to(ME, B, vec![fw("two", 2)]);
    let effects = m.on_message(now, B, &extra);
    assert_eq!(
        msgs(&effects, B),
        vec![answer(OFFER, false, None, Some(RejectReason::Busy))]
    );
    let forwarded = offer_to(C, B, vec![fw("three", 3)]);
    assert_eq!(msgs(&m.on_message(now, B, &forwarded), C), [forwarded]);
}

// ------------------------------------------------------------ batas

#[test]
fn batas_bersamaan_masuk_busy_keluar_antre() {
    let (mut m, now) = mgr_with(&[(B, true), (C, true)]);
    m.set_auto_accept(true);
    let offer_n = |n: u8| {
        let mut o = offer_to(ME, B, vec![fw("a", 1)]);
        if let Message::TransferOffer { offer, .. } = &mut o {
            *offer = [n; 16];
        }
        o
    };
    assert!(start_receive(&m.on_message(now, B, &offer_n(1))).is_some());
    assert!(start_receive(&m.on_message(now, B, &offer_n(2))).is_some());
    assert_eq!(m.active_count(), 2);
    // Ketiga: Busy.
    let e = m.on_message(now, B, &offer_n(3));
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferAnswer {
            offer: [3; 16],
            accept: false,
            resume: None,
            why: Some(RejectReason::Busy)
        }]
    );
    // SendFiles ketiga: antre lokal (tanpa BuildManifest), jalan setelah slot bebas.
    let e = m.send_files(now, [4; 16], C, C, vec!["/z".into()], Purpose::Drop);
    assert_eq!(count(&e, |e| matches!(e, Effect::BuildManifest { .. })), 0);
    assert_eq!(state_of(&m, [4; 16]), TransferState::Queued);
    assert_eq!(states(&e), vec![TransferState::Queued]);
    let e = m.cancel(now, [1; 16]);
    assert_eq!(state_of(&m, [4; 16]), TransferState::Preparing);
    assert!(states(&e).contains(&TransferState::Preparing));
    assert!(!states(&e).contains(&TransferState::Offered));
    assert!(matches!(
        e.iter().find(|e| matches!(e, Effect::BuildManifest { .. })),
        Some(Effect::BuildManifest { offer, .. }) if *offer == [4; 16]
    ));
    assert_eq!(m.active_count(), 2);
}

/// C-2 (review akhir): offer+cancel berulang dari satu peer tidak boleh
/// menumpuk catatan (dan manifest) tanpa batas.
#[test]
fn offer_cancel_berulang_catatan_dan_memori_terbatas() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    let entries: Vec<EntryWire> = (0..200).map(|i| fw(&format!("f{i}"), 1)).collect();
    for n in 0..1000u32 {
        let id = {
            let mut id = [0u8; 16];
            id[..4].copy_from_slice(&n.to_be_bytes());
            id
        };
        let mut o = offer_to(ME, B, entries.clone());
        if let Message::TransferOffer { offer, .. } = &mut o {
            *offer = id;
        }
        m.on_message(now, B, &o);
        m.on_message(
            now,
            B,
            &Message::TransferCancel {
                offer: id,
                why: CancelReason::User,
            },
        );
        assert!(m.xfers.len() <= MAX_XFERS_PER_PEER, "putaran {n}");
    }
    assert!(m
        .xfers
        .values()
        .all(|x| x.is_terminal() && x.entries.is_empty() && x.hashes.is_empty()));
    assert_eq!(m.views().len(), MAX_XFERS_PER_PEER);
}

#[test]
fn catatan_peer_penuh_aktif_semua_ditolak_busy() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.set_limits(Limits {
        max_concurrent_transfers: 100,
        ..Limits::default()
    });
    m.set_auto_accept(true);
    for n in 0..=MAX_XFERS_PER_PEER as u8 {
        let mut o = offer_to(ME, B, vec![fw("a", 1)]);
        if let Message::TransferOffer { offer, .. } = &mut o {
            *offer = [n; 16];
        }
        let e = m.on_message(now, B, &o);
        let busy = matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::Busy),
                ..
            }]
        );
        assert_eq!(busy, n as usize == MAX_XFERS_PER_PEER, "tawaran {n}");
    }
    assert_eq!(m.active_count(), MAX_XFERS_PER_PEER);
}

/// C-2 jalur relay: batas catatan per peer juga berlaku di `offer_relay`.
#[test]
fn relay_catatan_per_peer_terbatas() {
    let relay = |n: u32| {
        let mut o = offer_to(C, B, (0..200).map(|i| fw(&format!("f{i}"), 1)).collect());
        if let Message::TransferOffer { offer, .. } = &mut o {
            offer[..4].copy_from_slice(&n.to_be_bytes());
        }
        o
    };
    // Tawaran relay berulang yang berakhir: catatan dan manifest tetap terbatas.
    let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
    for n in 0..1000u32 {
        let o = relay(n);
        let Message::TransferOffer { offer, .. } = o else {
            unreachable!()
        };
        m.on_message(now, B, &o);
        m.on_message(
            now,
            B,
            &Message::TransferCancel {
                offer,
                why: CancelReason::User,
            },
        );
        assert!(m.xfers.len() <= MAX_XFERS_PER_PEER, "putaran {n}");
    }
    assert!(m
        .xfers
        .values()
        .all(|x| x.role == Role::Relay && x.is_terminal() && x.entries.is_empty()));
    // Semua catatan relay aktif: tawaran berikutnya ditolak Busy.
    let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
    m.set_limits(Limits {
        max_concurrent_transfers: 100,
        ..Limits::default()
    });
    for n in 0..=MAX_XFERS_PER_PEER as u32 {
        let e = m.on_message(now, B, &relay(n));
        let busy = matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::Busy),
                ..
            }]
        );
        assert_eq!(busy, n as usize == MAX_XFERS_PER_PEER, "tawaran {n}");
    }
}

#[test]
fn manual_menjawab_terima_saat_penuh_busy() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.set_limits(Limits {
        max_concurrent_transfers: 1,
        ..Limits::default()
    });
    m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    // Tawaran kedua datang saat pertama masih menunggu pengguna: diterima
    // (belum memakai slot), tapi hanya satu yang bisa diterima.
    let mut second = offer_to(ME, B, vec![fw("b", 1)]);
    if let Message::TransferOffer { offer, .. } = &mut second {
        *offer = [5; 16];
    }
    m.on_message(now, B, &second);
    assert!(start_receive(&m.answer(now, OFFER, true)).is_some());
    let e = m.answer(now, [5; 16], true);
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::Busy),
            ..
        }]
    ));
}

#[test]
fn batas_ukuran_rute_cepat_vs_lambat_masuk() {
    let limits = Limits::default();
    let now = Instant::now();
    let big = limits.max_file_bytes_slow + 1;
    for (route, expect_reject) in [(RouteClass::Slow, true), (RouteClass::Fast, false)] {
        let mut m = mgr();
        m.set_peer(now, B, env(all_perms(), route, true));
        let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("big", big)]));
        let rejected = matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                accept: false,
                why: Some(RejectReason::Unsupported),
                ..
            }]
        );
        assert_eq!(rejected, expect_reject, "{route:?}");
        assert_eq!(m.views().len(), usize::from(!expect_reject));
    }
    // Tepat di batas lolos di rute lambat.
    let mut m = mgr();
    m.set_peer(now, B, env(all_perms(), RouteClass::Slow, true));
    m.on_message(
        now,
        B,
        &offer_to(ME, B, vec![fw("ok", limits.max_file_bytes_slow)]),
    );
    assert_eq!(m.views().len(), 1);
}

#[test]
fn batas_ukuran_keluar_tidak_ditawarkan_dengan_notice() {
    let now = Instant::now();
    let big = Limits::default().max_file_bytes_slow + 1;
    let mut m = mgr();
    m.set_peer(now, B, env(all_perms(), RouteClass::Slow, false));
    m.send_files(now, OFFER, B, B, vec!["/big".into()], Purpose::Drop);
    let e = m.manifest_ready(
        now,
        OFFER,
        ManifestOutcome::Ready {
            manifest: validated(&[("big", EntryKind::File, big)]),
            hashes: vec![[0; 32]],
        },
    );
    assert!(msgs(&e, B).is_empty(), "tidak boleh ditawarkan");
    let notice_msg = e.iter().find_map(|e| match e {
        Effect::Emit(EngineEvent::Notice { code, message }) => Some((*code, message.clone())),
        _ => None,
    });
    let (code, message) = notice_msg.expect("Notice");
    assert_eq!(code, "file_too_large");
    assert!(message.contains("IP route"), "{message}");
    assert!(message.contains("5 MiB per file"), "{message}");
    assert_eq!(count(&e, is_cleanup), 1);
    assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
    // Rute cepat: berkas sama lolos.
    m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
    m.send_files(now, [2; 16], B, B, vec!["/big".into()], Purpose::Drop);
    let e = m.manifest_ready(
        now,
        [2; 16],
        ManifestOutcome::Ready {
            manifest: validated(&[("big", EntryKind::File, big)]),
            hashes: vec![[0; 32]],
        },
    );
    assert_eq!(msgs(&e, B).len(), 1);
}

// ------------------------------------------------------------ konflik

fn to_conflict(m: &mut TransferMgr, now: Instant) {
    receive_until_accepted(m, now, vec![fw("a.txt", 1), fw("b.txt", 1)], Some((0, 0)));
    m.receive_complete(now, OFFER, cur(m));
    let e = m.publish_finished(
        now,
        OFFER,
        vec![
            (0, PublishOutcome::Published { renamed: None }),
            (1, PublishOutcome::Conflict),
        ],
    );
    assert!(msgs(&e, B).is_empty(), "Done belum boleh dikirim");
    assert_eq!(
        state_of(m, OFFER),
        TransferState::Conflict {
            entries: vec!["b.txt".into()]
        }
    );
}

#[test]
fn retries_share_the_first_conflict_deadline_even_after_a_slow_initial_save() {
    for retry_seconds in [291, 301] {
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(
            &mut m,
            now,
            vec![fw("a.txt", 1), fw("b.txt", 1)],
            Some((0, 0)),
        );
        m.receive_complete(now, OFFER, cur(&m));
        let first = now + Duration::from_secs(119);
        let deadline = first + CONFLICT_TIMEOUT;
        m.publish_finished(
            first,
            OFFER,
            vec![
                (0, PublishOutcome::Published { renamed: None }),
                (1, PublishOutcome::Conflict),
            ],
        );
        assert_eq!(view(&m).answer_deadline, Some(deadline));
        let retry = first + Duration::from_secs(290);
        let effects = m.resolve(retry, OFFER, vec![("b.txt".into(), EntryAction::Retry)]);
        assert!(publish_of(&effects).is_some());
        assert_eq!(view(&m).answer_deadline, None);
        let result_at = first + Duration::from_secs(retry_seconds);
        let effects = m.publish_finished(result_at, OFFER, vec![(1, PublishOutcome::Conflict)]);
        if result_at < deadline {
            assert_eq!(view(&m).answer_deadline, Some(deadline));
            assert!(m.tick(deadline - Duration::from_millis(1)).is_empty());
            assert_eq!(count(&m.tick(deadline), is_cleanup), 1);
        } else {
            assert_eq!(count(&effects, is_cleanup), 1);
        }
        let stopped = view(&m);
        assert_eq!(
            stopped.state,
            TransferState::Failed {
                why: "conflict_timeout".into()
            }
        );
        assert_eq!(stopped.received_results().unwrap()[0].entry, "a.txt");
        assert_eq!(stopped.answer_deadline, None);
    }
}

#[cfg(any(unix, windows))]
#[test]
fn mixed_conflict_choices_keep_omitted_entries_staged_until_explicitly_resolved() {
    use crate::transfer_storage::Receiver;
    use sha2::{Digest, Sha256};
    use std::fs;

    for finish in ["skip", "rename", "cancel", "expire", "late_apply"] {
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(
            &mut m,
            now,
            vec![fw("a.txt", 1), fw("b.txt", 1)],
            Some((0, 0)),
        );
        let initial = m.receive_complete(now, OFFER, cur(&m));
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let manifest = validated(&[("a.txt", EntryKind::File, 1), ("b.txt", EntryKind::File, 1)]);
        let mut rx =
            Receiver::begin(&dir, manifest, vec![Sha256::digest(b"x").into(); 2], 2).unwrap();
        for _ in 0..2 {
            rx.write_chunk(rx.position().unwrap(), b"x").unwrap();
        }
        fs::write(dir.join("a.txt"), b"first").unwrap();
        fs::write(dir.join("b.txt"), b"second").unwrap();
        let result = rx
            .publish_entries(&publish_of(&initial).unwrap(), || Ok(()))
            .unwrap();
        m.publish_finished(now, OFFER, result);
        fs::rename(dir.join("a.txt"), dir.join("moved.txt")).unwrap();
        let choices = m.resolve(
            now,
            OFFER,
            vec![
                ("a.txt".into(), EntryAction::Rename(".tetituts-x".into())),
                ("b.txt".into(), EntryAction::Rename("b2.txt".into())),
            ],
        );
        assert!(choices.iter().any(|e| matches!(e,
            Effect::Emit(EngineEvent::Notice { code: "invalid_name", message })
            if message.contains("a.txt"))));
        let result = rx
            .publish_entries(&publish_of(&choices).unwrap(), || Ok(()))
            .unwrap();
        assert_eq!(result.len(), 1);
        m.publish_finished(now, OFFER, result);
        let v = view(&m);
        assert_eq!(
            v.state,
            TransferState::Conflict {
                entries: vec!["a.txt".into()]
            }
        );
        assert_eq!(v.answer_deadline, Some(now + CONFLICT_TIMEOUT));
        assert_eq!(v.partial.as_ref().unwrap().total, 2);
        assert_eq!(
            v.received_results().unwrap(),
            [EntryResult {
                entry: "b.txt".into(),
                outcome: EntryOutcome::Published {
                    renamed: Some("b2.txt".into())
                }
                .into(),
            }]
        );
        assert_eq!(rx.pending(), vec![0]);
        assert!(rx
            .publish_entries(&[], || panic!("no choice"))
            .unwrap()
            .is_empty());
        assert!(!dir.join("a.txt").exists());
        let after = now + CONFLICT_TIMEOUT + Duration::from_secs(1);
        if matches!(finish, "cancel" | "expire" | "late_apply") {
            let effects = match finish {
                "cancel" => m.cancel(now, OFFER),
                "expire" => m.tick(after),
                _ => m.resolve(after, OFFER, vec![("a.txt".into(), EntryAction::Retry)]),
            };
            assert_eq!(count(&effects, is_cleanup), 1);
            assert!(publish_of(&effects).is_none());
            let final_view = view(&m);
            assert_eq!(final_view.answer_deadline, None);
            assert_eq!(final_view.received_results(), v.received_results());
            let initial = serde_json::to_value(&v.partial).unwrap();
            assert!(initial.get("unfinished").is_none());
            let after = serde_json::to_value(&final_view.partial).unwrap();
            assert_eq!(after["unfinished"], serde_json::json!(["a.txt"]));
            assert_eq!(
                final_view.state,
                if finish == "cancel" {
                    TransferState::Cancelled
                } else {
                    TransferState::Failed {
                        why: "conflict_timeout".into(),
                    }
                }
            );
            rx.cancel().unwrap();
        } else {
            let action = if finish == "skip" {
                EntryAction::Skip
            } else {
                EntryAction::Rename("a2.txt".into())
            };
            let e = m.resolve(now, OFFER, vec![("a.txt".into(), action)]);
            let result = rx
                .publish_entries(&publish_of(&e).unwrap(), || Ok(()))
                .unwrap();
            m.publish_finished(now, OFFER, result);
            let done = view(&m);
            assert!(done.partial.is_none());
            assert!(matches!(done.state, TransferState::Done { entries } if entries.len() == 2));
        }
        assert!(!dir.join("a.txt").exists());
        assert_eq!(dir.join("a2.txt").exists(), finish == "rename");
        assert_eq!(fs::read(dir.join("b2.txt")).unwrap(), b"x");
        assert_eq!(fs::read(dir.join("moved.txt")).unwrap(), b"first");
        assert_eq!(fs::read(dir.join("b.txt")).unwrap(), b"second");
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            if finish == "rename" { 4 } else { 3 }
        );
    }
}

#[test]
fn konflik_resolve_rename_skip_retry_dan_batal() {
    // Rename.
    let (mut m, now) = mgr_with(&[(B, true)]);
    to_conflict(&mut m, now);
    let e = m.resolve(
        now,
        OFFER,
        vec![
            ("b.txt".into(), EntryAction::Rename("b (2).txt".into())),
            ("a.txt".into(), EntryAction::Skip), // bukan konflik: diabaikan
            ("zzz".into(), EntryAction::Skip),   // tak dikenal: diabaikan
        ],
    );
    assert_eq!(
        publish_of(&e).unwrap(),
        vec![(1, PublishAction::Rename("b (2).txt".into()))]
    );
    let e = m.publish_finished(
        now,
        OFFER,
        vec![(
            1,
            PublishOutcome::Published {
                renamed: Some("b (2).txt".into()),
            },
        )],
    );
    let Message::TransferDone { entries, .. } = &msgs(&e, B)[0] else {
        panic!()
    };
    assert_eq!(
        entries,
        &vec![
            (0, EntryOutcome::Published { renamed: None }),
            (
                1,
                EntryOutcome::Published {
                    renamed: Some("b (2).txt".into())
                }
            )
        ]
    );
    // Skip.
    let (mut m, now) = mgr_with(&[(B, true)]);
    to_conflict(&mut m, now);
    let e = m.resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Skip)]);
    assert_eq!(publish_of(&e).unwrap(), vec![(1, PublishAction::Skip)]);
    let e = m.publish_finished(now, OFFER, vec![(1, PublishOutcome::Skipped)]);
    let Message::TransferDone { entries, .. } = &msgs(&e, B)[0] else {
        panic!()
    };
    assert_eq!(entries[1], (1, EntryOutcome::Skipped));
    // Retry -> Keep; konflik lagi -> tetap Conflict, lalu batal.
    let (mut m, now) = mgr_with(&[(B, true)]);
    to_conflict(&mut m, now);
    let e = m.resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Retry)]);
    assert_eq!(publish_of(&e).unwrap(), vec![(1, PublishAction::Keep)]);
    let e = m.publish_finished(now, OFFER, vec![(1, PublishOutcome::Conflict)]);
    assert!(matches!(
        states(&e).last(),
        Some(TransferState::Conflict { .. })
    ));
    let e = m.cancel(now, OFFER);
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::User
        }]
    );
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
    // Resolve setelah batal: tidak ada efek.
    assert!(m
        .resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Skip)])
        .is_empty());
}

#[test]
fn pencabutan_izin_sebelum_penerbitan_memblokir_publish() {
    // Dicabut sebelum receive_complete (di Running).
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
    let (_, flags) = {
        let mut last = None;
        for v in m.xfers.values() {
            last = Some((0, v.flags.clone()));
        }
        last.unwrap()
    };
    let perms = Perms {
        files_receive: false,
        ..all_perms()
    };
    let e = m.set_peer(now, B, env(perms, RouteClass::Fast, true));
    assert!(flags.is_cancelled(), "token pembatalan dipasang");
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::Revoked
        }]
    );
    assert!(m.receive_complete(now, OFFER, cur(&m)).is_empty());

    // Dicabut saat Conflict: Resolve tidak menghasilkan Publish.
    let (mut m, now) = mgr_with(&[(B, true)]);
    to_conflict(&mut m, now);
    m.set_peer(now, B, env(perms, RouteClass::Fast, true));
    let e = m.resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Retry)]);
    assert!(publish_of(&e).is_none());
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Failed {
            why: "revoked".into()
        }
    );

    // Dicabut tepat di antara verifikasi dan penerbitan: pemeriksaan di
    // begin_publish menahan efek Publish (izin dicabut diam-diam tanpa set_peer).
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
    m.peers.get_mut(&B).unwrap().perms.files_receive = false;
    let e = m.receive_complete(now, OFFER, cur(&m));
    assert!(publish_of(&e).is_none());
    assert_eq!(count(&e, is_cleanup), 1);
}

// ------------------------------------------------------------ penangguhan

#[test]
fn putus_suspended_lanjut_dengan_resume_positif_penerima() {
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a.bin", 1000)], Some((0, 0)));
    m.progress(t0, OFFER, cur(&m), 400);
    let e = m.peer_gone(t0, B);
    assert_eq!(states(&e), vec![TransferState::Suspended]);
    assert_eq!(m.active_count(), 1, "kuota tetap dipegang");
    assert_eq!(count(&e, is_cleanup), 0);
    // Koneksi data lama ditolak selama belum dilanjutkan.
    assert_eq!(
        m.claim_data_connection(t0, B, OFFER),
        Err(DataReject::BadState)
    );
    // Sesi baru: pengirim mengirim ulang TransferOffer yang sama.
    let t1 = t0 + Duration::from_secs(5);
    m.set_peer(t1, B, env(all_perms(), RouteClass::Fast, true));
    let e = m.on_message(t1, B, &offer_to(ME, B, vec![fw("a.bin", 1000)]));
    let (resume, flags) = start_receive(&e).expect("StartReceive kedua");
    assert!(resume);
    assert!(!flags.is_cancelled());
    // Tanpa bertanya pengguna: langsung jawab accept dengan posisi terbaru.
    let e = m.receiver_ready(t1, OFFER, cur(&m), Ok(Some((0, 400))));
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 400)),
            why: None
        }]
    );
    assert_eq!(view(&m).done, 400);
    // Koneksi data baru diterima sekali.
    assert_eq!(m.claim_data_connection(t1, B, OFFER), Ok(DataRole::Receive));
    assert_eq!(
        m.claim_data_connection(t1, B, OFFER),
        Err(DataReject::AlreadyClaimed)
    );
}

#[test]
fn putus_suspended_lanjut_pengirim_mengirim_ulang_dan_start_send_kedua() {
    let (mut m, t0) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, t0, 1000);
    let answer_msg = |resume| Message::TransferAnswer {
        offer: OFFER,
        accept: true,
        resume,
        why: None,
    };
    let e = m.on_message(t0, B, &answer_msg(Some((0, 0))));
    let Some(Effect::StartSend { flags: old, .. }) =
        e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
    else {
        panic!()
    };
    let old = old.clone();
    m.progress(t0, OFFER, cur(&m), 600);
    let e = m.peer_gone(t0, B);
    assert_eq!(states(&e), vec![TransferState::Suspended]);
    assert!(old.is_cancelled(), "pekerja lama diminta berhenti");
    // Tersambung kembali: TransferOffer yang sama dikirim ulang (offer id sama).
    let t1 = t0 + Duration::from_secs(3);
    let e = m.set_peer(t1, B, env(all_perms(), RouteClass::Fast, false));
    let sent = msgs(&e, B);
    assert!(matches!(&sent[0], Message::TransferOffer { offer, .. } if *offer == OFFER));
    assert_eq!(state_of(&m, OFFER), TransferState::Offered);
    // Jawaban dengan posisi positif -> StartSend kedua dengan resume apa adanya.
    let e = m.on_message(t1, B, &answer_msg(Some((0, 600))));
    let Some(Effect::StartSend { resume, flags, .. }) =
        e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
    else {
        panic!("{e:?}")
    };
    assert_eq!(*resume, Some((0, 600)));
    assert!(!flags.is_cancelled());
    assert_eq!(view(&m).done, 600);
}

#[test]
fn data_putus_saja_pengirim_langsung_mengirim_ulang_terbatas() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 1000);
    let ans = Message::TransferAnswer {
        offer: OFFER,
        accept: true,
        resume: Some((0, 0)),
        why: None,
    };
    m.on_message(now, B, &ans);
    let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
    assert!(matches!(&msgs(&e, B)[0], Message::TransferOffer { .. }));
    for _ in 1..MAX_DATA_RETRIES {
        m.on_message(now, B, &ans);
        m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
    }
    m.on_message(now, B, &ans);
    let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
    assert!(msgs(&e, B).is_empty());
    assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
}

#[test]
fn late_verification_cannot_clear_an_expired_ack_deadline_before_tick() {
    for relay in [false, true] {
        let (mut m, now, receiver) = if relay {
            let (m, now, _) = relay_start();
            (m, now, C)
        } else {
            let (mut m, now) = mgr_with(&[(B, false)]);
            send_until_offered(&mut m, now, 100);
            m.on_message(now, B, &answer(OFFER, true, Some((0, 0)), None));
            (m, now, B)
        };
        let deadline = now + Duration::from_secs(600);
        m.data_sent(OFFER, cur(&m), deadline);
        let effects = m.on_message(
            deadline,
            receiver,
            &Message::TransferVerified { offer: OFFER },
        );
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "expired".into()
            }
        );
        assert_eq!(m.active_count(), 0);
        assert_eq!(count(&effects, is_cleanup), 1);
        assert!(matches!(
            msgs(&effects, B).as_slice(),
            [Message::TransferCancel {
                why: CancelReason::Timeout,
                ..
            }]
        ));
        assert_eq!(count(&m.tick(deadline), is_cleanup), 0);
    }
}

#[test]
fn late_answer_and_late_staging_do_not_start_data_workers() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 100);
    let e = m.on_message(
        now + ANSWER_TIMEOUT,
        B,
        &answer(OFFER, true, Some((0, 0)), None),
    );
    assert!(!e.iter().any(|e| matches!(e, Effect::StartSend { .. })));
    assert_eq!(m.active_count(), 0);

    let (mut m, now) = mgr_with(&[(B, false)]);
    m.set_auto_accept(true);
    let effects = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 100)]));
    let flags = start_receive(&effects).unwrap().1;
    let deadline = m.next_deadline().unwrap();
    let effects = m.receiver_ready(deadline, OFFER, flags.attempt, Ok(Some((0, 0))));
    assert!(flags.is_cancelled());
    assert_eq!(count(&effects, is_cleanup), 1);
    assert!(!msgs(&effects, B)
        .iter()
        .any(|m| matches!(m, Message::TransferAnswer { accept: true, .. })));
    assert_eq!(m.active_count(), 0);
}

#[test]
fn verification_replaces_the_data_ack_deadline_in_either_order() {
    for ack_first in [false, true] {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 100);
        m.on_message(now, B, &answer(OFFER, true, Some((0, 0)), None));
        let deadline = now + Duration::from_secs(600);
        if ack_first {
            m.data_sent(OFFER, cur(&m), deadline);
            assert_eq!(m.next_deadline(), Some(deadline));
        }
        m.on_message(now, B, &Message::TransferVerified { offer: OFFER });
        if !ack_first {
            m.data_sent(OFFER, cur(&m), deadline);
        }
        // The engine's publication watchdog now owns this phase.
        assert_eq!(m.next_deadline(), None);
        m.tick(deadline);
        assert_eq!(state_of(&m, OFFER), TransferState::Verified);
    }
}

#[test]
fn retransmitting_the_same_bytes_cannot_reset_the_retry_budget() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 1000);
    // Local writes can succeed even if the receiver never got past the first chunk.
    for high_water in [200, 300] {
        for _ in 0..MAX_DATA_RETRIES {
            m.on_message(now, B, &answer(OFFER, true, Some((0, 100)), None));
            m.progress(now, OFFER, cur(&m), high_water);
            let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
            assert!(matches!(
                msgs(&e, B).as_slice(),
                [Message::TransferOffer { .. }]
            ));
        }
    }
    m.on_message(now, B, &answer(OFFER, true, Some((0, 100)), None));
    m.progress(now, OFFER, cur(&m), 300);
    let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
    assert!(msgs(&e, B).is_empty());
    assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
}

#[test]
fn broken_relay_releases_both_endpoints_without_reoffering() {
    for sending in [true, false] {
        for control_lost in [true, false] {
            let (mut m, now) = mgr_with(&[(B, true)]);
            if sending {
                m.send_files(now, OFFER, B, C, vec!["/a".into()], Purpose::Drop);
                m.manifest_ready(
                    now,
                    OFFER,
                    ManifestOutcome::Ready {
                        manifest: validated(&[("a", EntryKind::File, 1000)]),
                        hashes: vec![[9; 32]],
                    },
                );
                m.on_message(now, B, &answer(OFFER, true, Some((0, 0)), None));
            } else {
                m.set_auto_accept(true);
                m.on_message(now, B, &offer_to(ME, C, vec![fw("a", 1000)]));
                m.receiver_ready(now, OFFER, cur(&m), Ok(Some((0, 0))));
            }
            m.progress(now, OFFER, cur(&m), 500);
            assert_eq!(state_of(&m, OFFER), TransferState::Running);
            let effects = if control_lost {
                m.peer_gone(now, B)
            } else {
                m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected)
            };
            assert_eq!(
                state_of(&m, OFFER),
                TransferState::Failed {
                    why: "relay_broken".into()
                }
            );
            assert_eq!(count(&effects, is_cleanup), 1);
            assert_eq!(m.active_count(), 0);
            assert!(!msgs(&effects, B)
                .iter()
                .any(|msg| matches!(msg, Message::TransferOffer { .. })));
            assert!(m
                .set_peer(now, B, env(all_perms(), RouteClass::Fast, true))
                .is_empty());
        }
    }
}

#[test]
fn pencabutan_saat_tertangguh_membersihkan() {
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
    m.peer_gone(t0, B);
    assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
    // Izin dicabut saat tertangguh (peer masih offline).
    let mut perms = all_perms();
    perms.files_receive = false;
    let mut offline = env(perms, RouteClass::Fast, true);
    offline.connected = false;
    let e = m.set_peer(t0, B, offline);
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Failed {
            why: "revoked".into()
        }
    );
    assert_eq!(m.active_count(), 0);
    // Kepercayaan dicabut saat tertangguh (peer_revoked).
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
    m.peer_gone(t0, B);
    let e = m.peer_revoked(t0, B);
    assert_eq!(count(&e, is_cleanup), 1);
    assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
}

#[test]
fn kedaluwarsa_120_detik_failed_cleanup() {
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
    m.peer_gone(t0, B);
    assert_eq!(m.next_deadline(), Some(t0 + Duration::from_secs(120)));
    let e = m.tick(t0 + Duration::from_secs(119));
    assert!(e.is_empty(), "{e:?}");
    assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
    let e = m.tick(t0 + Duration::from_secs(120));
    assert_eq!(count(&e, is_cleanup), 1);
    assert!(matches!(
        e.iter().find(|e| is_cleanup(e)),
        Some(Effect::Cleanup {
            reason: CleanupReason::Expired,
            ..
        })
    ));
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Failed {
            why: "expired".into()
        }
    );
    assert_eq!(m.active_count(), 0);
    // Pengirim juga kedaluwarsa.
    let (mut m, t0) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, t0, 10);
    m.peer_gone(t0, B);
    assert!(m.tick(t0 + Duration::from_secs(119)).is_empty());
    let e = m.tick(t0 + Duration::from_secs(120));
    assert_eq!(count(&e, is_cleanup), 1);
}

#[test]
fn putus_setelah_penerbitan_terakhir_kirim_ulang_done_identik_tanpa_receive_baru() {
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a", 1)], Some((0, 0)));
    m.receive_complete(t0, OFFER, cur(&m));
    // Peer hilang tepat sebelum Done terkirim: hasil tetap tersimpan.
    m.peer_gone(t0, B);
    let e = m.publish_finished(
        t0,
        OFFER,
        vec![(
            0,
            PublishOutcome::Published {
                renamed: Some("a (2)".into()),
            },
        )],
    );
    let first = msgs(&e, B).remove(0);
    assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
    // Pengirim melanjutkan di sesi baru.
    let t1 = t0 + Duration::from_secs(10);
    m.set_peer(t1, B, env(all_perms(), RouteClass::Fast, true));
    let e = m.on_message(t1, B, &offer_to(ME, B, vec![fw("a", 1)]));
    assert!(start_receive(&e).is_none(), "tidak ada StartReceive baru");
    assert_eq!(count(&e, |e| matches!(e, Effect::Publish { .. })), 0);
    let again = msgs(&e, B);
    assert_eq!(again.len(), 1);
    assert_eq!(encode(&again[0]), encode(&first), "byte identik");
    assert_eq!(m.views().len(), 1);
    // Setelah jendela habis, dilupakan.
    m.tick(t1 + Duration::from_secs(121));
    let e = m.on_message(
        t1 + Duration::from_secs(121),
        B,
        &offer_to(ME, B, vec![fw("a", 1)]),
    );
    assert!(m.terminals.is_empty());
    assert!(
        start_receive(&e).is_some(),
        "dilupakan: diperlakukan tawaran baru"
    );
}

#[test]
fn pengirim_menerima_done_saat_melanjutkan() {
    for purpose in [Purpose::Drop, Purpose::Drag] {
        check_replayed_done(purpose);
    }
}

fn check_replayed_done(purpose: Purpose) {
    let (mut m, t0) = mgr_with(&[(B, false)]);
    send_purpose_until_offered(&mut m, t0, 10, purpose);
    m.on_message(
        t0,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        },
    );
    m.peer_gone(t0, B);
    m.set_peer(t0, B, env(all_perms(), RouteClass::Fast, false));
    // Penerima membalas tawaran ulang dengan TransferDone yang sama.
    let e = m.on_message(
        t0,
        B,
        &Message::TransferDone {
            offer: OFFER,
            entries: vec![(0, EntryOutcome::Published { renamed: None })],
        },
    );
    assert_eq!(count(&e, is_cleanup), 1);
    assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
}

#[test]
fn penerima_dalam_conflict_menjawab_verified_saat_tawaran_diulang() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    to_conflict(&mut m, now);
    let e = m.on_message(
        now,
        B,
        &offer_to(ME, B, vec![fw("a.txt", 1), fw("b.txt", 1)]),
    );
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferVerified { offer: OFFER }]
    );
    assert!(start_receive(&e).is_none());
}

#[test]
fn hanya_direktori_atau_berkas_kosong_resume_none() {
    // Penerima: posisi None -> TransferAnswer.resume None.
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.set_auto_accept(true);
    m.on_message(now, B, &offer_to(ME, B, vec![dw("d"), fw("d/e", 0)]));
    let e = m.receiver_ready(now, OFFER, cur(&m), Ok(None));
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: None,
            why: None
        }]
    );
    // Pengirim: jawaban resume None -> StartSend resume None.
    let (mut m, now) = mgr_with(&[(B, false)]);
    m.send_files(now, OFFER, B, B, vec!["/d".into()], Purpose::Drop);
    m.manifest_ready(
        now,
        OFFER,
        ManifestOutcome::Ready {
            manifest: validated(&[("d", EntryKind::Directory, 0), ("d/e", EntryKind::File, 0)]),
            hashes: vec![[1; 32]],
        },
    );
    let e = m.on_message(
        now,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: None,
            why: None,
        },
    );
    assert!(matches!(
        e.iter().find(|e| matches!(e, Effect::StartSend { .. })),
        Some(Effect::StartSend { resume: None, .. })
    ));
    assert_eq!(view(&m).done, view(&m).total);
    // Posisi pada direktori/berkas kosong ditolak pengirim.
    let (mut m, now) = mgr_with(&[(B, false)]);
    m.send_files(now, OFFER, B, B, vec!["/d".into()], Purpose::Drop);
    m.manifest_ready(
        now,
        OFFER,
        ManifestOutcome::Ready {
            manifest: validated(&[("d", EntryKind::Directory, 0), ("d/e", EntryKind::File, 0)]),
            hashes: vec![[1; 32]],
        },
    );
    let e = m.on_message(
        now,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((1, 0)),
            why: None,
        },
    );
    assert_eq!(count(&e, |e| matches!(e, Effect::StartSend { .. })), 0);
    assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
}

#[test]
fn a_directory_listed_after_its_children_uses_the_same_result_index_on_both_ends() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(
        &mut m,
        now,
        vec![
            fw("tree/child", 0),
            fw("plain", 0),
            dw("tree"),
            fw("implicit/f", 0),
        ],
        None,
    );
    let publish = m.receive_complete(now, OFFER, cur(&m));
    assert_eq!(
        publish_of(&publish).unwrap(),
        [
            (1, PublishAction::Keep),
            (2, PublishAction::Keep),
            (3, PublishAction::Keep)
        ]
    );
    m.publish_finished(
        now,
        OFFER,
        vec![
            (3, PublishOutcome::Conflict),
            (1, PublishOutcome::Conflict),
            (2, PublishOutcome::Conflict),
        ],
    );
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Conflict {
            entries: vec!["plain".into(), "tree".into(), "implicit".into()]
        }
    );
    let retry = m.resolve(
        now,
        OFFER,
        vec![
            ("tree".into(), EntryAction::Rename("copy".into())),
            ("tree".into(), EntryAction::Skip),
            ("plain".into(), EntryAction::Skip),
        ],
    );
    assert_eq!(
        publish_of(&retry).unwrap(),
        [
            (2, PublishAction::Rename("copy".into())),
            (1, PublishAction::Skip)
        ]
    );
    m.publish_finished(
        now,
        OFFER,
        vec![
            (1, PublishOutcome::Skipped),
            (
                2,
                PublishOutcome::Published {
                    renamed: Some("copy".into()),
                },
            ),
        ],
    );
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Conflict {
            entries: vec!["implicit".into()]
        }
    );
    assert_eq!(view(&m).partial.unwrap().entries.len(), 2);
}

#[test]
fn transfer_done_10000_entri_lolos_validate_dan_batas() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    let entries: Vec<EntryWire> = (0..10_000).map(|i| fw(&format!("f{i:05}"), 0)).collect();
    m.set_auto_accept(true);
    m.on_message(now, B, &offer_to(ME, B, entries));
    m.receiver_ready(now, OFFER, cur(&m), Ok(None));
    m.receive_complete(now, OFFER, cur(&m));
    let long = "n".repeat(255);
    let results: Vec<(u32, PublishOutcome)> = (0..10_000u32)
        .map(|i| {
            (
                i,
                PublishOutcome::Published {
                    renamed: Some(long.clone()),
                },
            )
        })
        .collect();
    let e = m.publish_finished(now, OFFER, results);
    let msg = msgs(&e, B).remove(0);
    msg.validate().expect("lolos validate");
    let bytes = encode(&msg);
    assert!(bytes.len() <= MAX_MSG_BYTES, "{}", bytes.len());
    assert_eq!(decode(&bytes).unwrap(), msg);
    let Message::TransferDone { entries, .. } = &msg else {
        panic!()
    };
    assert_eq!(entries.len(), 10_000);
    // Tampilan UI tetap memuat nama penuh.
    let TransferState::Done { entries } = state_of(&m, OFFER) else {
        panic!()
    };
    assert_eq!(entries.len(), 10_000);
}

// ------------------------------------------------------------ relay

fn relay_start() -> (TransferMgr, Instant, JobFlags) {
    let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
    let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 10)]));
    let fwd = msgs(&e, C);
    assert!(
        matches!(&fwd[0], Message::TransferOffer { origin, destination, .. }
            if origin.id == B && *destination == C),
        "{fwd:?}"
    );
    assert!(msgs(&e, B).is_empty());
    let e = m.on_message(
        now,
        C,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        },
    );
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            accept: true,
            resume: Some((0, 0)),
            ..
        }]
    ));
    let flags = e
        .iter()
        .find_map(|e| match e {
            Effect::StartRelay {
                from,
                to,
                flags,
                resume,
                ..
            } => {
                assert_eq!((*from, *to, *resume), (B, C, Some((0, 0))));
                Some(flags.clone())
            }
            _ => None,
        })
        .expect("StartRelay");
    (m, now, flags)
}

#[test]
fn relay_alur_sukses_b_hub_c() {
    let (mut m, now, flags) = relay_start();
    assert!(!flags.is_throttled());
    assert_eq!(
        m.claim_data_connection(now, B, OFFER),
        Ok(DataRole::RelayFrom)
    );
    assert_eq!(
        m.claim_data_connection(now, C, OFFER),
        Ok(DataRole::RelayTo)
    );
    m.progress(now, OFFER, cur(&m), 10);
    let e = m.on_message(now, C, &Message::TransferVerified { offer: OFFER });
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferVerified { offer: OFFER }]
    );
    let done = Message::TransferDone {
        offer: OFFER,
        entries: vec![(0, EntryOutcome::Published { renamed: None })],
    };
    let e = m.on_message(now, C, &done);
    assert_eq!(msgs(&e, B), vec![done]);
    assert_eq!(count(&e, is_cleanup), 1);
    assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
    assert_eq!(m.active_count(), 0);
}

#[test]
fn relay_putus_di_kaki_masuk_dan_keluar_gagal_bersih_tanpa_suspended() {
    for gone in [B, C] {
        let other = if gone == B { C } else { B };
        let (mut m, now, flags) = relay_start();
        m.progress(now, OFFER, cur(&m), 5);
        let e = m.peer_gone(now, gone);
        assert!(flags.is_cancelled());
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(
            msgs(&e, other),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::PeerGone
            }]
        );
        assert!(msgs(&e, gone).is_empty());
        assert!(!states(&e).contains(&TransferState::Suspended));
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "relay_broken".into()
            }
        );
        assert_eq!(m.active_count(), 0);
        // Lanjut ditolak: tidak ada status terminal tersimpan yang dilayani;
        // tawaran ulang diperlakukan baru dan tidak pernah Suspended.
        m.set_peer(now, gone, env(all_perms(), RouteClass::Fast, false));
    }
    // Data gagal di kaki mana pun: sama.
    let (mut m, now, _) = relay_start();
    let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
    assert_eq!(
        count(&e, |e| matches!(
            e,
            Effect::Send {
                msg: Message::TransferCancel { .. },
                ..
            }
        )),
        2
    );
    assert_eq!(count(&e, is_cleanup), 1);
}

#[test]
fn relay_izin_dan_tujuan_ditegakkan_hub() {
    // Izin terima B dicabut / izin kirim C tidak ada: NoPermission.
    let now = Instant::now();
    let mut m = mgr();
    let no_recv = Perms {
        files_receive: false,
        ..all_perms()
    };
    m.set_peer(now, B, env(no_recv, RouteClass::Fast, false));
    m.set_peer(now, C, env(all_perms(), RouteClass::Fast, false));
    let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 1)]));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::NoPermission),
            ..
        }]
    ));
    let no_send = Perms {
        files_send: false,
        ..all_perms()
    };
    m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
    m.set_peer(now, C, env(no_send, RouteClass::Fast, false));
    let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 1)]));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::NoPermission),
            ..
        }]
    ));
    assert!(msgs(&e, C).is_empty());
    // Tujuan tak dikenal / bukan hub (peer adalah pengendali kita): Unsupported.
    m.set_peer(now, C, env(all_perms(), RouteClass::Fast, false));
    let e = m.on_message(now, B, &offer_to([9; 32], B, vec![fw("a", 1)]));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::Unsupported),
            ..
        }]
    ));
    m.set_peer(now, B, env(all_perms(), RouteClass::Fast, true));
    let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 1)]));
    assert!(matches!(
        msgs(&e, B).as_slice(),
        [Message::TransferAnswer {
            why: Some(RejectReason::Unsupported),
            ..
        }]
    ));
    // Pencabutan di tengah relay membatalkan kedua kaki.
    let (mut m, now, flags) = relay_start();
    let e = m.set_peer(now, C, env(no_send, RouteClass::Fast, false));
    assert!(flags.is_cancelled());
    assert_eq!(
        count(&e, |e| matches!(
            e,
            Effect::Send {
                msg: Message::TransferCancel {
                    why: CancelReason::Revoked,
                    ..
                },
                ..
            }
        )),
        2
    );
}

#[test]
fn relay_cancel_diteruskan_dan_throttle_mengikuti_lease_tujuan() {
    let (mut m, now, flags) = relay_start();
    let mut with_lease = env(all_perms(), RouteClass::Fast, false);
    with_lease.lease_active = true;
    m.set_peer(now, C, with_lease);
    assert!(
        flags.is_throttled(),
        "lease C aktif -> token bucket berlaku"
    );
    let e = m.on_message(
        now,
        C,
        &Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::User,
        },
    );
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::User
        }]
    );
    assert!(msgs(&e, C).is_empty());
    assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
}

// ------------------------------------------------------------ origin

#[test]
fn origin_palsu_dari_bukan_pengendali_menutup_koneksi() {
    let (mut m, now) = mgr_with(&[(B, false), (C, true)]);
    // B bukan pengendali dan mengaku asal C.
    let e = m.on_message(now, B, &offer_to(ME, C, vec![fw("a", 1)]));
    assert!(matches!(
        e.as_slice(),
        [Effect::CloseConnection { peer, .. }] if *peer == B
    ));
    assert!(m.views().is_empty());
    // Relay dengan origin palsu: juga ditolak.
    let e = m.on_message(now, B, &offer_to(C, ME, vec![fw("a", 1)]));
    assert!(matches!(e.as_slice(), [Effect::CloseConnection { .. }]));
    // Pengendali boleh membawa origin perangkat lain; B sendiri tentu boleh.
    let e = m.on_message(now, C, &offer_to(ME, B, vec![fw("a", 1)]));
    assert!(!matches!(e.first(), Some(Effect::CloseConnection { .. })));
    assert_eq!(m.views().len(), 1);
    let mut m2 = mgr();
    m2.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
    m2.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
    assert_eq!(m2.views().len(), 1);
}

#[test]
fn pesan_dari_peer_lain_diabaikan() {
    let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
    send_until_offered(&mut m, now, 10);
    // Jawaban/Done/Cancel dari C untuk tawaran milik B: diabaikan.
    assert!(m
        .on_message(
            now,
            C,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: None,
                why: None
            }
        )
        .is_empty());
    assert!(m
        .on_message(
            now,
            C,
            &Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::User
            }
        )
        .is_empty());
    assert_eq!(
        m.claim_data_connection(now, C, OFFER),
        Err(DataReject::Unknown)
    );
    assert_eq!(
        m.claim_data_connection(now, B, [0; 16]),
        Err(DataReject::Unknown)
    );
}

// ------------------------------------------------------------ progres & bucket

#[test]
fn progres_dibatasi_4hz_dan_status_langsung() {
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a", 1_000_000)], Some((0, 0)));
    let mut emitted = 0usize;
    let mut t = t0;
    // 1 detik progres setiap 10 ms: paling banyak 4-5 event (selang 250 ms).
    for i in 1..=100u64 {
        t = t0 + Duration::from_millis(10 * i);
        let e = m.progress(t, OFFER, cur(&m), i * 1000);
        emitted += count(&e, |e| {
            matches!(e, Effect::Emit(EngineEvent::Transfer { .. }))
        });
        emitted += count(&m.tick(t), |e| {
            matches!(e, Effect::Emit(EngineEvent::Transfer { .. }))
        });
    }
    assert!(emitted <= 5, "emitted={emitted}");
    assert!(emitted >= 4, "emitted={emitted}");
    // Perubahan status selalu langsung, walau baru saja emit.
    let e = m.receive_complete(t, OFFER, cur(&m));
    assert!(states(&e).contains(&TransferState::Verified));
    // Progres tertahan dilepas di tick berikutnya (dirty), nilai terakhir.
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
    m.progress(t0, OFFER, cur(&m), 100); // Accepted -> Running (langsung)
    let e = m.progress(t0 + Duration::from_millis(10), OFFER, cur(&m), 500);
    assert!(e.is_empty());
    assert_eq!(m.next_deadline(), Some(t0 + PROGRESS_INTERVAL));
    let e = m.tick(t0 + PROGRESS_INTERVAL);
    assert!(matches!(
        e.as_slice(),
        [Effect::Emit(EngineEvent::Transfer { done: 500, .. })]
    ));
}

#[test]
fn token_bucket_laju_burst_dan_tanpa_lease() {
    let t0 = Instant::now();
    let mut b = TokenBucket::default();
    assert_eq!((b.rate(), b.burst()), (8 * 1024 * 1024, 1024 * 1024));
    // Burst awal gratis.
    assert_eq!(b.reserve(t0, 1024 * 1024, true), Duration::ZERO);
    // Berikutnya 1 MiB harus menunggu 1 MiB / 8 MiB/s = 125 ms.
    let w = b.reserve(t0, 1024 * 1024, true);
    assert_eq!(w, Duration::from_millis(125));
    // Setelah menunggu selama itu, token cukup untuk 0 byte tambahan.
    let t1 = t0 + w;
    assert_eq!(b.reserve(t1, 0, true), Duration::ZERO);
    // Laju jangka panjang: 16 MiB dalam potongan 64 KiB ~ 2 detik (setelah burst).
    let mut b = TokenBucket::default();
    let mut now = t0;
    let mut waited = Duration::ZERO;
    for _ in 0..256 {
        let w = b.reserve(now, 64 * 1024, true);
        waited += w;
        now += w;
    }
    // 16 MiB - burst 1 MiB = 15 MiB pada 8 MiB/s.
    let expect = 15.0 / 8.0;
    assert!((waited.as_secs_f64() - expect).abs() < 0.01, "{waited:?}");
    // Isi ulang dibatasi burst: diam 10 detik tidak menabung lebih dari burst.
    let later = now + Duration::from_secs(10);
    assert_eq!(b.reserve(later, 1024 * 1024, true), Duration::ZERO);
    assert!(b.reserve(later, 1024 * 1024, true) > Duration::ZERO);
    // Tanpa lease tidak membatasi sama sekali dan bucket diisi penuh.
    let mut b = TokenBucket::new(1000, 1000);
    assert_eq!(b.reserve(t0, 10_000_000, false), Duration::ZERO);
    assert_eq!(b.reserve(t0, 1000, true), Duration::ZERO);
    // n lebih besar dari burst sah (berutang) dan jam mundur tidak panik.
    let w = b.reserve(t0 - Duration::from_secs(1), 5000, true);
    assert!(w >= Duration::from_secs(5));
}

#[test]
fn flag_throttle_mengikuti_lease_peer() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 10);
    let e = m.on_message(
        now,
        B,
        &Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        },
    );
    let Some(Effect::StartSend { flags, .. }) =
        e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
    else {
        panic!()
    };
    assert!(!flags.is_throttled());
    let mut leased = env(all_perms(), RouteClass::Fast, false);
    leased.lease_active = true;
    m.set_peer(now, B, leased.clone());
    assert!(flags.is_throttled());
    leased.lease_active = false;
    m.set_peer(now, B, leased);
    assert!(!flags.is_throttled());
}

#[test]
fn batal_pengguna_dan_batal_lawan_membersihkan() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, now, vec![fw("a", 10)], Some((0, 0)));
    let flags = m.xfers.values().next().unwrap().flags.clone();
    let e = m.on_message(
        now,
        B,
        &Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::User,
        },
    );
    assert!(flags.is_cancelled());
    assert_eq!(count(&e, is_cleanup), 1);
    assert!(msgs(&e, B).is_empty(), "tidak membalas pembatalan lawan");
    assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
    // Gagal verifikasi di penerima.
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, now, vec![fw("a", 10)], Some((0, 0)));
    let e = m.data_failed(now, OFFER, cur(&m), DataFailure::VerifyFailed);
    assert_eq!(
        msgs(&e, B),
        vec![Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::VerifyFailed
        }]
    );
}

#[test]
fn an_offer_expires_before_a_late_button_press_and_cannot_be_reopened() {
    for action in ["tick", "accept", "decline", "cancel", "peer_timeout"] {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        let incoming = offer_to(ME, B, vec![fw("a", 1)]);
        m.on_message(t0, B, &incoming);
        let deadline = t0 + ANSWER_TIMEOUT;
        let timeout = Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::Timeout,
        };
        let effects = match action {
            "accept" => m.answer(deadline, OFFER, true),
            "decline" => m.answer(deadline, OFFER, false),
            "cancel" => m.cancel(deadline, OFFER),
            "peer_timeout" => m.on_message(t0, B, &timeout),
            _ => m.tick(deadline),
        };
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "no_answer".into()
            },
            "{action}"
        );
        assert!(start_receive(&effects).is_none());
        assert_eq!(count(&effects, is_cleanup), 1);
        if action == "peer_timeout" {
            assert!(msgs(&effects, B).is_empty());
        } else {
            assert_eq!(msgs(&effects, B), vec![timeout.clone()]);
        }
        assert!(m.answer(deadline, OFFER, true).is_empty());
        let repeat = m.on_message(deadline, B, &incoming);
        assert_eq!(msgs(&repeat, B), vec![timeout]);
        assert!(start_receive(&repeat).is_none());
        assert_eq!(m.active_count(), 0);
    }
}

#[test]
fn offer_timeout_and_decline_are_distinct_for_the_sender_and_the_relay() {
    for relay in [false, true] {
        for timed_out in [false, true] {
            let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
            let peer = if relay {
                m.on_message(now, B, &offer_to(C, B, vec![fw("a", 10)]));
                C
            } else {
                send_until_offered(&mut m, now, 10);
                B
            };
            let (reply, state) = if timed_out {
                (
                    Message::TransferCancel {
                        offer: OFFER,
                        why: CancelReason::Timeout,
                    },
                    TransferState::Failed {
                        why: "no_answer".into(),
                    },
                )
            } else {
                (
                    answer(OFFER, false, None, Some(RejectReason::Declined)),
                    TransferState::Declined,
                )
            };
            let effects = m.on_message(now, peer, &reply);
            assert_eq!(state_of(&m, OFFER), state);
            assert!(msgs(&effects, peer).is_empty());
            if relay {
                assert_eq!(msgs(&effects, B), vec![reply]);
            }
            assert_eq!(count(&effects, is_cleanup), 1);
            assert_eq!(m.active_count(), 0);
        }
    }
}

#[test]
fn tampilan_label_dan_arah() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    m.on_message(
        now,
        B,
        &offer_to(ME, B, vec![dw("dir"), fw("dir/x", 3), fw("solo.txt", 4)]),
    );
    let v = view(&m);
    assert_eq!((v.label.as_str(), v.total), ("2 files", 7));
    assert_eq!((v.peer, v.direction), (B, TransferDirection::Receive));
}

// ------------------------------------------- P1M: generasi, publish, kosong

#[test]
fn laporan_pekerja_basi_penerima_diabaikan_setelah_resume() {
    let (mut m, t0) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, t0, vec![fw("a.bin", 1000)], Some((0, 0)));
    let old = cur(&m);
    assert_eq!(m.claim_data_connection(t0, B, OFFER), Ok(DataRole::Receive));
    m.progress(t0, OFFER, old, 400);
    let t1 = t0 + Duration::from_secs(5);
    let e = m.on_message(t1, B, &offer_to(ME, B, vec![fw("a.bin", 1000)]));
    let (_, flags) = start_receive(&e).expect("StartReceive baru");
    assert_eq!(flags.attempt, old + 1, "generasi naik");
    assert!(!flags.is_cancelled());
    m.receiver_ready(t1, OFFER, flags.attempt, Ok(Some((0, 400))));
    assert_eq!(m.claim_data_connection(t1, B, OFFER), Ok(DataRole::Receive));
    // Laporan pekerja lama: semuanya basi.
    assert!(m
        .data_failed(t1, OFFER, old, DataFailure::Disconnected)
        .is_empty());
    assert!(m.progress(t1, OFFER, old, 999).is_empty());
    assert!(m.receive_complete(t1, OFFER, old).is_empty());
    assert!(m
        .receiver_ready(t1, OFFER, old, Ok(Some((0, 0))))
        .is_empty());
    assert_ne!(state_of(&m, OFFER), TransferState::Suspended);
    assert_eq!(state_of(&m, OFFER), TransferState::Accepted);
    assert!(!flags.is_cancelled(), "pekerja baru tidak dibatalkan");
    assert_eq!(view(&m).done, 400);
    // Laporan terkini (c) tetap bekerja: menangguhkan percobaan.
    let e = m.data_failed(t1, OFFER, flags.attempt, DataFailure::Disconnected);
    assert_eq!(states(&e), vec![TransferState::Suspended]);
}

#[test]
fn laporan_disconnected_basi_pengirim_tidak_menawarkan_dua_kali() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 1000);
    let ans = Message::TransferAnswer {
        offer: OFFER,
        accept: true,
        resume: Some((0, 0)),
        why: None,
    };
    let e = m.on_message(now, B, &ans);
    let Some(Effect::StartSend { flags, .. }) = e
        .iter()
        .find(|e| matches!(e, Effect::StartSend { .. }))
        .cloned()
    else {
        panic!("StartSend: {e:?}");
    };
    let old = flags.attempt;
    let e = m.data_failed(now, OFFER, old, DataFailure::Disconnected);
    assert_eq!(msgs(&e, B).len(), 1, "tawaran ulang pertama");
    assert_eq!(state_of(&m, OFFER), TransferState::Offered);
    assert!(flags.is_cancelled());
    assert_eq!(cur(&m), old + 1);
    let retries = m.xfers.get(&OFFER).unwrap().retries;
    // Laporan basi (generasi lama) tidak memicu TransferOffer kedua.
    let e = m.data_failed(now, OFFER, old, DataFailure::Disconnected);
    assert!(e.is_empty(), "{e:?}");
    assert_eq!(m.xfers.get(&OFFER).unwrap().retries, retries);
    assert_eq!(state_of(&m, OFFER), TransferState::Offered);
}

#[test]
fn resolve_rename_tak_sah_diabaikan_dengan_notice_tetap_conflict() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    to_conflict(&mut m, now);
    let conflict = TransferState::Conflict {
        entries: vec!["b.txt".into()],
    };
    for bad in ["a/b", "..", ".tetituts-x", "x."] {
        let e = m.resolve(
            now,
            OFFER,
            vec![("b.txt".into(), EntryAction::Rename(bad.into()))],
        );
        assert!(publish_of(&e).is_none(), "{bad}");
        let codes: Vec<&str> = e
            .iter()
            .filter_map(|e| match e {
                Effect::Emit(EngineEvent::Notice { code, .. }) => Some(*code),
                _ => None,
            })
            .collect();
        assert_eq!(codes, vec!["invalid_name"], "{bad}");
        assert_eq!(state_of(&m, OFFER), conflict, "{bad}");
    }
    // Nama sah tetap diteruskan.
    let e = m.resolve(
        now,
        OFFER,
        vec![("b.txt".into(), EntryAction::Rename("b2.txt".into()))],
    );
    assert_eq!(
        publish_of(&e),
        Some(vec![(1, PublishAction::Rename("b2.txt".into()))])
    );
}

#[test]
fn resolve_campuran_sah_dan_tak_sah_hanya_meneruskan_yang_sah() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(
        &mut m,
        now,
        vec![fw("a.txt", 1), fw("b.txt", 1)],
        Some((0, 0)),
    );
    m.receive_complete(now, OFFER, cur(&m));
    m.publish_finished(
        now,
        OFFER,
        vec![(0, PublishOutcome::Conflict), (1, PublishOutcome::Conflict)],
    );
    let e = m.resolve(
        now,
        OFFER,
        vec![
            ("a.txt".into(), EntryAction::Rename("../x".into())),
            ("b.txt".into(), EntryAction::Rename("b2.txt".into())),
        ],
    );
    assert_eq!(
        publish_of(&e),
        Some(vec![(1, PublishAction::Rename("b2.txt".into()))])
    );
    assert_eq!(
        count(&e, |e| matches!(
            e,
            Effect::Emit(EngineEvent::Notice {
                code: "invalid_name",
                ..
            })
        )),
        1
    );
}

#[test]
fn interrupted_results_distinguish_unfinished_folders_from_renames_and_skips() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    let files = vec![
        fw("ready", 1),
        fw("old", 1),
        fw("folder/nested", 1),
        fw("folder/second", 1),
        fw("clash", 1),
    ];
    receive_until_accepted(&mut m, now, files, Some((0, 0)));
    m.receive_complete(now, OFFER, cur(&m));
    let x = &m.xfers[&OFFER];
    let flag = x.flags.cancel.clone();
    let tops = x.top.clone();
    let completed = vec![
        (
            0,
            PublishOutcome::Published {
                renamed: Some("copy".into()),
            },
        ),
        (1, PublishOutcome::Skipped),
        (4, PublishOutcome::Conflict),
    ];
    m.interrupted_publication(OFFER, &flag, tops, completed);
    m.publish_failed(now, OFFER, "no_space".into());
    let v = view(&m);
    let partial = v.partial.as_ref().unwrap();
    assert_eq!(partial.total, 4);
    assert_eq!(v.received_results().unwrap().len(), 2);
    let json = serde_json::to_value(partial).unwrap();
    assert_eq!(json["unfinished"], serde_json::json!(["folder", "clash"]));
    let mut previous = json;
    previous.as_object_mut().unwrap().remove("unfinished");
    let legacy: PartialTransfer = serde_json::from_value(previous.clone()).unwrap();
    assert_eq!(serde_json::to_value(legacy).unwrap(), previous);
}

#[test]
fn storage_exhaustion_after_acceptance_ends_both_writing_and_publication() {
    for publishing in [false, true] {
        let (mut m, now) = mgr_with(&[(B, false)]);
        receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
        let effects = if publishing {
            m.receive_complete(now, OFFER, cur(&m));
            m.publish_failed(now, OFFER, "no_space".into())
        } else {
            m.data_failed(now, OFFER, cur(&m), DataFailure::Fatal("no_space".into()))
        };
        assert_eq!(
            msgs(&effects, B),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::NoSpace,
            }]
        );
        assert_eq!(count(&effects, is_cleanup), 1);
        assert_eq!(m.active_count(), 0);
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "no_space".into()
            }
        );
    }
}

#[test]
fn cancellation_details_only_apply_to_the_responsible_transfer_endpoint() {
    for (from, reason, expected) in [
        (B, CancelReason::SourceChanged, "source_changed"),
        (B, CancelReason::NoSpace, "peer_error"),
        (C, CancelReason::SourceChanged, "peer_error"),
        (C, CancelReason::NoSpace, "no_space"),
    ] {
        let (mut m, now, _) = relay_start();
        let other = if from == B { C } else { B };
        let cancel = Message::TransferCancel {
            offer: OFFER,
            why: reason,
        };
        let effects = m.on_message(now, from, &cancel);
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: expected.into()
            }
        );
        assert!(msgs(&effects, from).is_empty());
        let why = if expected == "peer_error" {
            CancelReason::Error
        } else {
            reason
        };
        assert_eq!(
            msgs(&effects, other),
            vec![Message::TransferCancel { offer: OFFER, why }]
        );
    }
}

#[test]
fn publish_failed_gagal_cancel_error_cleanup_dan_slot_dilepas() {
    let (mut m, now) = mgr_with(&[(B, true)]);
    receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
    // Di luar Publishing: diabaikan.
    assert!(m.publish_failed(now, OFFER, "x".into()).is_empty());
    let e = m.receive_complete(now, OFFER, cur(&m));
    assert!(publish_of(&e).is_some());
    assert_eq!(m.active_count(), 1);
    let e = m.publish_failed(now, OFFER, "io".into());
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Failed { why: "io".into() }
    );
    assert!(msgs(&e, B).contains(&Message::TransferCancel {
        offer: OFFER,
        why: CancelReason::Error
    }));
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(m.active_count(), 0);
    // Sudah terminal: diabaikan.
    assert!(m.publish_failed(now, OFFER, "lagi".into()).is_empty());
    // Peran keluar tidak terpengaruh.
    let (mut m, now) = mgr_with(&[(B, false)]);
    send_until_offered(&mut m, now, 10);
    assert!(m.publish_failed(now, OFFER, "x".into()).is_empty());
}

#[test]
fn manifest_kosong_gagal_lokal_tanpa_tawaran() {
    let (mut m, now) = mgr_with(&[(B, false)]);
    m.send_files(now, OFFER, B, B, vec!["/x/link".into()], Purpose::Drop);
    let e = m.manifest_ready(
        now,
        OFFER,
        ManifestOutcome::Ready {
            manifest: validated(&[]),
            hashes: vec![],
        },
    );
    assert!(msgs(&e, B).is_empty(), "tidak ada TransferOffer");
    assert_eq!(
        count(&e, |e| matches!(
            e,
            Effect::Emit(EngineEvent::Notice {
                code: "nothing_to_send",
                ..
            })
        )),
        1
    );
    assert_eq!(count(&e, is_cleanup), 1);
    assert_eq!(
        state_of(&m, OFFER),
        TransferState::Failed {
            why: "nothing_to_send".into()
        }
    );
}

#[test]
fn outgoing_relay_does_not_resume_after_revocation_or_link_replacement() {
    for lost_link in [false, true] {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.send_files(now, OFFER, B, C, vec!["/a".into()], Purpose::Drop);
        assert_eq!(state_of(&m, OFFER), TransferState::Preparing);
        if lost_link {
            m.peer_gone(now, B);
        } else {
            m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
        }
        assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
        m.set_peer(now, B, env(all_perms(), RouteClass::Fast, true));
        let actions = m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[("a.txt", EntryKind::File, 1)]),
                hashes: vec![[9; 32]],
            },
        );
        assert!(!actions.iter().any(|e| matches!(e, Effect::Send { .. })));
    }
}
