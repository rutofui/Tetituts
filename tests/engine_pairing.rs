//! Tes integrasi pairing: dua (atau lebih) engine nyata di loopback.
//! Harness: `tetituts::testkit::net` (`TestPeer`, `TcpRelay`, `MitmProxy`, `pair`).
//! Tanpa sleep tetap: semua sinkronisasi lewat `wait_*`/`expect_*` (tenggat 10 s).
#![cfg(feature = "net")]

use std::time::Duration;
use tetituts::engine::api::{
    codes, hexid, EngineCommand as Cmd, EngineEvent, FileOptions, LayoutDoc, PairingClosedReason,
    PairingRequest, Reply,
};
use tetituts::engine::MANUAL_CLOCK_EPOCH_MS;
use tetituts::proto::{DeviceId, Perms};
use tetituts::testkit::net::*;

const PAIR_INCOMPLETE: &str = "pairing_tidak_tuntas";

fn control() -> Perms {
    Perms {
        control: true,
        ..Perms::default()
    }
}

fn fp(hex: &str) -> [u8; 32] {
    hexid::decode::<32>(hex).expect("fingerprint hex")
}

/// Tunggu `PairingResult` dengan `ok == false` untuk percobaan itu.
fn expect_failed(peer: &TestPeer, attempt: u64) {
    let (ok, why) = pairing_result(peer, attempt);
    assert!(!ok, "{}: pairing seharusnya gagal (why={why:?})", peer.name);
}

/// Jawaban dialog yang sudah ditutup engine ditolak sebagai percobaan tak dikenal.
fn expect_stale_confirm(peer: &TestPeer, attempt: u64) {
    let err = peer
        .call(Cmd::ConfirmPairing {
            attempt,
            accept: true,
            perms: Perms::default(),
            make_controller: false,
            request: None,
        })
        .expect_err("dialog basi harus ditolak");
    assert_eq!(err.code, codes::INVALID_ARGUMENT);
}

// Compare the serialized recovery fields a reloaded desktop can actually see.
// The exact object check also prevents retaining codes, identities or grants.
fn expect_pairing_status(peer: &TestPeer, field: &str, attempt: u64, status: &str) {
    let expected = serde_json::json!({"attempt": attempt, "status": status});
    peer.expect_state(&format!("{field} {attempt} {status}"), |state| {
        serde_json::to_value(state.pairing).unwrap()[field] == expected
    });
}

#[test]
fn pairing_status_tracks_the_outgoing_slot_through_review_and_storage() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    expect_pairing_status(&guest, "outgoing_status", at.guest_attempt, "active");
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    guest.expect_state("finished choosing access", |s| !s.pairing.awaiting_decision);
    expect_pairing_status(&guest, "outgoing_status", at.guest_attempt, "active");
    confirm(&host, at.host_attempt, true, control(), false);
    assert!(pairing_result(&host, at.host_attempt).0);
    assert!(pairing_result(&guest, at.guest_attempt).0);
    expect_pairing_status(&guest, "outgoing_status", at.guest_attempt, "paired");
    expect_pairing_status(&host, "incoming_result", at.host_attempt, "paired");
    assert_eq!(host.store.peers().len(), 1);
    assert_eq!(guest.store.peers().len(), 1);
}

#[test]
fn pairing_status_never_reports_a_failed_local_save_as_paired() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    host.store.fail_all_saves();
    confirm(&host, at.host_attempt, true, control(), false);
    assert_eq!(
        pairing_result(&host, at.host_attempt),
        (false, Some("gagal_simpan".into()))
    );
    assert!(host.store.peers().is_empty());
    expect_pairing_status(&host, "incoming_result", at.host_attempt, "gagal_simpan");
}

#[test]
fn pairing_status_keeps_directions_separate_and_replaces_an_old_result() {
    let a = TestPeer::new("a");
    let b = TestPeer::new("b");
    let first = start_pairing(&a, &b, None);
    confirm(&b, first.guest_attempt, false, Perms::default(), false);
    expect_failed(&b, first.guest_attempt);
    expect_failed(&a, first.host_attempt);
    let other = start_pairing(&b, &a, None);
    confirm(&a, other.guest_attempt, false, Perms::default(), false);
    expect_failed(&a, other.guest_attempt);
    expect_failed(&b, other.host_attempt);
    expect_pairing_status(&b, "outgoing_status", first.guest_attempt, "rejected");
    expect_pairing_status(&b, "incoming_result", other.host_attempt, "rejected");
    let next = start_pairing(&a, &b, None);
    expect_pairing_status(&b, "outgoing_status", next.guest_attempt, "active");
    expect_pairing_status(&b, "incoming_result", other.host_attempt, "rejected");
    confirm(&b, next.guest_attempt, false, Perms::default(), false);
    expect_failed(&a, next.host_attempt);
    expect_failed(&b, next.guest_attempt);
    expect_pairing_status(&b, "outgoing_status", next.guest_attempt, "rejected");
    assert!(a.store.peers().is_empty() && b.store.peers().is_empty());
}

#[test]
fn pairing_success_trusts_both_sides_and_applies_dialog_choices() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let guest_grants = Perms {
        files_receive: true,
        ..Perms::default()
    };
    let host_grants = Perms {
        control: true,
        clip_write: true,
        ..Perms::default()
    };
    pair_with(
        &host,
        &guest,
        PairOpts {
            host_perms: host_grants,
            guest_perms: guest_grants,
            make_controller: true,
            ..PairOpts::default()
        },
    );

    // Kedua sisi tercatat tepercaya (tersimpan, bukan pending) dengan izin dari dialog.
    let hp = host.store.peers();
    assert_eq!(hp.len(), 1);
    assert_eq!(
        (hp[0].id, hp[0].perms, hp[0].pending),
        (guest.id, host_grants, false)
    );
    let gp = guest.store.peers();
    assert_eq!(gp.len(), 1);
    assert_eq!(
        (gp[0].id, gp[0].perms, gp[0].pending),
        (host.id, guest_grants, false)
    );
    assert!(
        guest.store.settings().is_some_and(|s| s.controller),
        "peran pengendali dari dialog tersimpan"
    );

    // Pemrakarsa menjadi pengendali dan tersambung sendiri (tanpa Connect).
    wait_session(&host, &guest);
    let sh = host.expect_state("their_perms di host", |s| {
        s.peers.iter().any(|p| p.their_perms == guest_grants)
    });
    let sg = guest.expect_state("their_perms di guest", |s| {
        s.peers.iter().any(|p| p.their_perms == host_grants)
    });
    assert!(!sh.me.controller && sg.me.controller);
    let (ph, pg) = (&sh.peers[0], &sg.peers[0]);
    assert_eq!((ph.my_perms, ph.pending_pair), (host_grants, false));
    assert_eq!((pg.my_perms, pg.pending_pair), (guest_grants, false));
    assert!(ph.route.is_some() && pg.route.is_some());
    assert!(!ph.options.swap_ctrl_cmd && ph.options.auto_connect);

    // Jendela host tertutup karena pairing sukses; guest tidak punya jendela.
    let sh = host.expect_state("jendela tertutup", |s| {
        s.pairing.closed_reason == Some(PairingClosedReason::Paired)
    });
    assert_eq!(sh.pairing.open_until, None);
    assert_eq!(guest.state().pairing.closed_reason, None);
}

fn review(host: &TestPeer, expected: u64) -> Option<PairingRequest> {
    host.expect_event("pairing review", |event| match event {
        EngineEvent::PairingReview { attempt, request } if *attempt == expected => Some(*request),
        _ => None,
    })
}

#[test]
fn repeat_pairing_does_not_restore_a_revoked_grant_from_a_stale_dialog() {
    let host = TestPeer::new("receiver");
    let guest = TestPeer::new("initiator");
    pair(&host, &guest, control(), false);
    wait_session(&host, &guest);
    host.call_ok(Cmd::SetPerms {
        peer: guest.id,
        perms: Perms::default(),
    });
    assert_eq!(host.store.peers()[0].perms, Perms::default());
    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    let answer = host.call(Cmd::AcceptPairing {
        attempt: at.host_attempt,
        before: Some(control()),
        perms: control(),
        make_controller: false,
        request: None,
    });
    let outcome = pairing_result(&host, at.host_attempt);
    assert_eq!(
        host.store.peers()[0].perms,
        Perms::default(),
        "a stale pairing approval restored revoked control"
    );
    assert_eq!(answer.unwrap_err().code, codes::SETTINGS_CONFLICT);
    assert_eq!(outcome, (false, Some("access_changed".into())));
    expect_stale_confirm(&host, at.host_attempt);
    expect_failed(&guest, at.guest_attempt);
}

#[test]
fn repeat_pairing_checks_the_full_local_group_on_both_sides() {
    for receiving in [true, false] {
        for missing in [true, false] {
            let host = TestPeer::new("receiver");
            let guest = TestPeer::new("initiator");
            pair(&host, &guest, Perms::default(), false);
            wait_session(&host, &guest);
            let at = start_pairing(&host, &guest, None);
            let (reviewer, attempt, other, other_attempt) = if receiving {
                confirm(&guest, at.guest_attempt, true, Perms::default(), false);
                assert_eq!(review(&host, at.host_attempt), None);
                (&host, at.host_attempt, &guest, at.guest_attempt)
            } else {
                (&guest, at.guest_attempt, &host, at.host_attempt)
            };
            let stale = Perms {
                clip_write: true,
                ..Perms::default()
            };
            let answer = reviewer.call(Cmd::AcceptPairing {
                attempt,
                before: (!missing).then_some(stale),
                perms: control(),
                make_controller: !receiving,
                request: None,
            });
            assert_eq!(answer.unwrap_err().code, codes::SETTINGS_CONFLICT);
            assert_eq!(
                pairing_result(reviewer, attempt),
                (false, Some("access_changed".into()))
            );
            expect_failed(other, other_attempt);
            assert_eq!(reviewer.store.peers()[0].perms, Perms::default());
            assert!(!reviewer.state().me.controller);
        }
    }
}

#[test]
fn repeat_pairing_allows_a_deliberate_change_after_a_fresh_review() {
    let host = TestPeer::new("receiver");
    let guest = TestPeer::new("initiator");
    for existing in [false, true] {
        let at = start_pairing(&host, &guest, None);
        guest.call_ok(Cmd::AcceptPairing {
            attempt: at.guest_attempt,
            before: existing.then_some(Perms::default()),
            perms: Perms::default(),
            make_controller: false,
            request: None,
        });
        assert_eq!(review(&host, at.host_attempt), None);
        host.call_ok(Cmd::AcceptPairing {
            attempt: at.host_attempt,
            before: existing.then_some(Perms::default()),
            perms: if existing {
                control()
            } else {
                Perms::default()
            },
            make_controller: false,
            request: None,
        });
        assert!(pairing_result(&host, at.host_attempt).0);
        assert!(pairing_result(&guest, at.guest_attempt).0);
        wait_session(&host, &guest);
        assert_eq!(host.store.peers()[0].perms.control, existing);
    }
}

#[test]
fn newer_access_decisions_supersede_pending_pairing_for_that_peer_only() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let other = TestPeer::new("other");
    pair(&other, &guest, Perms::default(), false);
    for forget in [false, true] {
        pair_with(
            &host,
            &guest,
            PairOpts {
                guest_perms: control(),
                ..PairOpts::default()
            },
        );
        wait_session(&host, &guest);
        let at = start_pairing(&host, &guest, None);
        guest.call_ok(Cmd::ConfirmPairing {
            attempt: at.guest_attempt,
            accept: true,
            perms: control(),
            make_controller: true,
            request: Some(PairingRequest {
                control: true,
                ..Default::default()
            }),
        });
        assert!(review(&host, at.host_attempt).is_some());
        let change = if forget {
            Cmd::Forget { peer: host.id }
        } else {
            Cmd::SetPerms {
                peer: host.id,
                perms: Perms::default(),
            }
        };
        guest.call_ok(change);
        // The other screen may already be dismissing the dialog, or the
        // user may click it before the disconnect reaches that computer.
        let _ = host.call(Cmd::ConfirmPairing {
            attempt: at.host_attempt,
            accept: true,
            perms: control(),
            make_controller: false,
            request: None,
        });
        assert_eq!(
            pairing_result(&guest, at.guest_attempt),
            (false, Some("access_changed".into()))
        );
        expect_stale_confirm(&guest, at.guest_attempt);
        let saved = guest.store.peers();
        assert!(saved.iter().any(|p| p.id == other.id));
        assert_eq!(
            saved.iter().find(|p| p.id == host.id).map(|p| p.perms),
            (!forget).then(Perms::default)
        );
        assert!(!guest.state().me.controller);
    }
}

#[test]
fn only_a_successful_change_to_the_matching_receiver_cancels_its_review() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let other = TestPeer::new("other");
    pair(&host, &guest, control(), false);
    pair(&host, &other, control(), false);
    wait_session(&host, &guest);
    wait_session(&host, &other);
    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    host.call_ok(Cmd::Forget { peer: other.id });
    host.store.fail_next_save();
    assert!(host.call(Cmd::Forget { peer: guest.id }).is_err());
    host.call_ok(Cmd::SetPerms {
        peer: guest.id,
        perms: control(),
    });
    confirm(&host, at.host_attempt, true, control(), false);
    assert!(pairing_result(&host, at.host_attempt).0);
    assert!(pairing_result(&guest, at.guest_attempt).0);

    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    host.expect_state("review active", |s| s.pairing.awaiting_decision);
    host.call_ok(Cmd::SetPerms {
        peer: guest.id,
        perms: Perms::default(),
    });
    assert_eq!(
        pairing_result(&host, at.host_attempt),
        (false, Some("access_changed".into()))
    );
    expect_failed(&guest, at.guest_attempt);
    expect_stale_confirm(&host, at.host_attempt);
    assert_eq!(host.store.peers()[0].perms, Perms::default());
    host.expect_state("review cancelled and admission closed", |s| {
        !s.pairing.awaiting_decision
            && s.pairing.open_until.is_none()
            && s.pairing.closed_reason == Some(PairingClosedReason::Closed)
    });
}

#[test]
fn pairing_again_clears_file_options_only_for_revoked_directions() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let both = Perms {
        files_send: true,
        files_receive: true,
        ..Perms::default()
    };
    pair_with(
        &host,
        &guest,
        PairOpts {
            host_perms: both,
            guest_perms: both,
            ..Default::default()
        },
    );
    wait_session(&host, &guest);
    let options = FileOptions {
        allow_drop: true,
        accept_direct: true,
        cross_screen: true,
        ..Default::default()
    };
    host.call_ok(Cmd::SetFileOptions {
        peer: guest.id,
        files: options,
    });
    guest.call_ok(Cmd::SetFileOptions {
        peer: host.id,
        files: FileOptions {
            cross_screen: false,
            edge_send: true,
            ..options
        },
    });
    let send = Perms {
        files_send: true,
        ..Default::default()
    };
    let recv = Perms {
        files_receive: true,
        ..Default::default()
    };
    pair_with(
        &host,
        &guest,
        PairOpts {
            host_perms: send,
            guest_perms: recv,
            ..Default::default()
        },
    );
    assert_eq!(
        host.store.peers()[0].files,
        FileOptions {
            cross_screen: true,
            ..Default::default()
        }
    );
    assert_eq!(
        guest.store.peers()[0].files,
        FileOptions {
            cross_screen: false,
            ..options
        }
    );
    pair_with(&host, &guest, PairOpts::default());
    for (p, id) in [(&host, guest.id), (&guest, host.id)] {
        assert_eq!(p.store.peers()[0].files, FileOptions::default());
        p.call_ok(Cmd::SetPerms {
            peer: id,
            perms: both,
        });
        assert_eq!(p.store.peers()[0].files, FileOptions::default());
    }
}

#[test]
fn combined_request_needs_receiver_consent_and_preserves_local_choices() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    assert!(at.host_code == at.guest_code);
    let request = PairingRequest {
        control: true,
        clipboard: true,
        files: true,
        shared_pointer: false,
        clipboard_return: false,
        files_return: true,
    };
    let grants = Perms {
        clip_read: true,
        files_send: true,
        files_receive: true,
        ..Perms::default()
    };
    guest.call_ok(Cmd::ConfirmPairing {
        attempt: at.guest_attempt,
        accept: true,
        perms: grants,
        make_controller: true,
        request: Some(request),
    });
    assert_eq!(review(&host, at.host_attempt), Some(request));
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    assert!(host.state().peers.is_empty() && guest.state().peers.is_empty());
    assert!(!guest.state().me.controller);

    // Only the local confirmation grants access. The receiver accepts files alone.
    let subset = Perms {
        files_receive: true,
        ..Perms::default()
    };
    confirm(&host, at.host_attempt, true, subset, false);
    assert!(pairing_result(&host, at.host_attempt).0);
    assert!(pairing_result(&guest, at.guest_attempt).0);
    assert_eq!(host.store.peers()[0].perms, subset);
    assert_eq!(guest.store.peers()[0].perms, grants);
    guest.expect_state("receiver's actual grants", |s| {
        s.peers
            .iter()
            .any(|p| p.id == host.id && p.online && p.their_perms == subset)
    });
    for peer in [&host, &guest] {
        assert!(!peer
            .take_events()
            .iter()
            .any(|e| matches!(e, EngineEvent::PairingReview { .. })));
    }
}

#[test]
fn a_late_request_gets_a_full_review_after_admission_closes() {
    let host = TestPeer::start(PeerOpts::new("host").manual_clock());
    let guest = TestPeer::start(PeerOpts::new("guest").manual_clock());
    let relay = TcpRelay::in_front_of(&host);
    let at = start_pairing(&host, &guest, Some(relay.endpoint()));
    for peer in [&host, &guest] {
        peer.advance(Duration::from_secs(118));
    }
    let request = PairingRequest {
        files: true,
        ..PairingRequest::default()
    };
    relay.freeze(Dir::ToTarget);
    guest.call_ok(Cmd::ConfirmPairing {
        attempt: at.guest_attempt,
        accept: true,
        perms: Perms {
            files_send: true,
            ..Perms::default()
        },
        make_controller: false,
        request: Some(request),
    });
    // Five seconds in transit must not count against the receiver's review.
    for peer in [&host, &guest] {
        peer.advance(Duration::from_secs(5));
    }
    relay.thaw(Dir::ToTarget);
    assert_eq!(review(&host, at.host_attempt), Some(request));

    let review = host
        .expect_state("review deadline after admission closes", |s| {
            s.pairing
                .incoming_review
                .is_some_and(|r| r.attempt == at.host_attempt)
        })
        .pairing
        .incoming_review
        .unwrap();
    // Past the 60 s admission window, the old 30 s Confirm limit and the
    // initial 120 s code dialog, but still within the receiver's review.
    for peer in [&host, &guest] {
        peer.advance(Duration::from_secs(117));
    }
    host.expect_state("closed to new connections", |s| {
        s.pairing.awaiting_decision
            && s.pairing.incoming_review == Some(review)
            && s.pairing.open_until.is_none()
            && s.pairing.closed_reason == Some(PairingClosedReason::Expired)
    });
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    let accepted = Perms {
        files_receive: true,
        ..Perms::default()
    };
    confirm(&host, at.host_attempt, true, accepted, false);
    assert!(pairing_result(&host, at.host_attempt).0);
    assert!(pairing_result(&guest, at.guest_attempt).0);
    assert_eq!(host.store.peers()[0].perms, accepted);
    host.expect_state("paired after review", |s| {
        s.pairing.incoming_review.is_none()
            && !s.pairing.awaiting_decision
            && s.pairing.closed_reason == Some(PairingClosedReason::Paired)
    });
}

#[test]
fn review_timeout_or_explicit_close_cannot_leave_a_valid_confirmation() {
    for close in [false, true] {
        let host = TestPeer::start(PeerOpts::new("host").manual_clock());
        let guest = TestPeer::new("guest");
        let at = start_pairing(&host, &guest, None);
        confirm(&guest, at.guest_attempt, true, Perms::default(), false);
        assert_eq!(review(&host, at.host_attempt), None);
        host.advance(Duration::from_secs(65));
        host.expect_state("admission expired", |s| {
            s.pairing.closed_reason == Some(PairingClosedReason::Expired)
        });
        if close {
            host.call_ok(Cmd::ClosePairing);
        } else {
            host.advance(Duration::from_secs(56));
        }
        expect_failed(&host, at.host_attempt);
        expect_failed(&guest, at.guest_attempt);
        expect_stale_confirm(&host, at.host_attempt);
        assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    }
}

#[test]
fn declining_a_review_does_not_persist_trust_or_enable_control() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    let request = PairingRequest {
        control: true,
        ..PairingRequest::default()
    };
    guest.call_ok(Cmd::ConfirmPairing {
        attempt: at.guest_attempt,
        accept: true,
        perms: Perms::default(),
        make_controller: true,
        request: Some(request),
    });
    assert_eq!(review(&host, at.host_attempt), Some(request));
    confirm(&host, at.host_attempt, false, Perms::default(), false);
    expect_failed(&host, at.host_attempt);
    expect_failed(&guest, at.guest_attempt);
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    assert!(!guest.store.settings().is_some_and(|s| s.controller));
    expect_stale_confirm(&host, at.host_attempt);
}

#[test]
fn inconsistent_requests_are_rejected_without_blocking_manual_pairing() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    let none = PairingRequest::default();
    let submit = |request, perms, make_controller| Cmd::ConfirmPairing {
        attempt: at.guest_attempt,
        accept: true,
        perms,
        make_controller,
        request: Some(request),
    };
    for invalid in [
        submit(
            PairingRequest {
                control: true,
                ..none
            },
            Perms::default(),
            false,
        ),
        submit(
            PairingRequest {
                clipboard: true,
                ..none
            },
            Perms::default(),
            false,
        ),
        submit(
            PairingRequest {
                files: true,
                ..none
            },
            Perms::default(),
            false,
        ),
        submit(
            PairingRequest {
                shared_pointer: true,
                ..none
            },
            Perms::default(),
            false,
        ),
        submit(
            PairingRequest {
                shared_pointer: true,
                control: true,
                ..none
            },
            control(),
            true,
        ),
        // Both directions need both grants here, and the request must say so.
        submit(
            PairingRequest {
                files: true,
                files_return: true,
                ..none
            },
            Perms {
                files_send: true,
                ..Perms::default()
            },
            false,
        ),
        submit(
            PairingRequest {
                clipboard: true,
                ..none
            },
            Perms {
                clip_read: true,
                clip_write: true,
                ..Perms::default()
            },
            false,
        ),
        submit(
            PairingRequest {
                files_return: true,
                ..none
            },
            Perms {
                files_receive: true,
                ..Perms::default()
            },
            false,
        ),
    ] {
        assert_eq!(
            guest.call(invalid).unwrap_err().code,
            codes::INVALID_ARGUMENT
        );
    }
    // A receiver cannot propose grants in the other direction.
    let invalid = host.call(Cmd::ConfirmPairing {
        attempt: at.host_attempt,
        accept: true,
        perms: Perms::default(),
        make_controller: false,
        request: Some(none),
    });
    assert_eq!(invalid.unwrap_err().code, codes::INVALID_ARGUMENT);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    confirm(&host, at.host_attempt, true, Perms::default(), false);
    assert!(pairing_result(&host, at.host_attempt).0);
    assert!(pairing_result(&guest, at.guest_attempt).0);
    assert_eq!(host.store.peers()[0].perms, Perms::default());
    assert_eq!(guest.store.peers()[0].perms, Perms::default());
}

#[test]
fn rejection_on_the_host_side_fails_both_and_trusts_nobody() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    confirm(&host, at.host_attempt, false, Perms::default(), false);
    expect_failed(&host, at.host_attempt);
    host.expect_state("jendela ditutup", |s| {
        s.pairing.closed_reason == Some(PairingClosedReason::Closed)
    });
    // K30-P10: dialog guest tertutup SEGERA oleh penolakan host (tanpa menunggu tenggat
    // dialog 120 s); jawaban "terima" yang basi sesudahnya ditolak (percobaan tak dikenal).
    let (ok, why) = pairing_result(&guest, at.guest_attempt);
    assert!(!ok && why.as_deref() == Some("rejected"), "{why:?}");
    expect_stale_confirm(&guest, at.guest_attempt);
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    assert!(host.state().peers.is_empty() && guest.state().peers.is_empty());
}

#[test]
fn rejection_on_the_guest_side_fails_both_and_closes_the_window() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, false, Perms::default(), true);
    expect_failed(&guest, at.guest_attempt);
    // K30-P10: dialog host tertutup segera oleh penolakan guest; jawaban basi ditolak.
    let (ok, why) = pairing_result(&host, at.host_attempt);
    assert!(!ok && why.as_deref() == Some("rejected"), "{why:?}");
    expect_stale_confirm(&host, at.host_attempt);
    host.expect_state("jendela ditutup", |s| {
        s.pairing.closed_reason == Some(PairingClosedReason::Closed)
    });
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    assert!(
        !guest.state().me.controller,
        "peran tidak berlaku tanpa pairing"
    );
}

#[test]
fn window_expires_after_sixty_seconds_of_engine_time() {
    let host = TestPeer::start(PeerOpts::new("host").manual_clock());
    let guest = TestPeer::new("guest");
    host.call_ok(Cmd::OpenPairing);
    let open = host.expect_state("jendela terbuka", |s| s.pairing.open_until.is_some());
    assert_eq!(open.pairing.attempts_left, 3);
    let until = open.pairing.open_until.unwrap();
    assert!(until > MANUAL_CLOCK_EPOCH_MS);
    // Tenggat jendela = jam dinding tiruan + 60 s (selisih = nudge jam manual).
    assert!(until - MANUAL_CLOCK_EPOCH_MS <= 60_000 + 10_000);

    host.advance(Duration::from_secs(61));
    let closed = host.expect_state("kedaluwarsa", |s| {
        s.pairing.closed_reason == Some(PairingClosedReason::Expired)
    });
    assert_eq!(closed.pairing.open_until, None);

    // Percobaan sesudah kedaluwarsa gagal; tidak ada kepercayaan tersimpan.
    let attempt = match guest.call_ok(Cmd::PairWith {
        endpoint: tetituts::engine::api::Endpoint::Ip(host.addr()),
    }) {
        Reply::Attempt { attempt } => attempt,
        other => panic!("{other:?}"),
    };
    expect_failed(&guest, attempt);
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
}

#[test]
fn closing_the_window_reports_closed() {
    let host = TestPeer::new("host");
    host.call_ok(Cmd::OpenPairing);
    host.expect_state("terbuka", |s| s.pairing.open_until.is_some());
    host.call_ok(Cmd::ClosePairing);
    let st = host.expect_state("ditutup", |s| {
        s.pairing.closed_reason == Some(PairingClosedReason::Closed)
    });
    assert_eq!(st.pairing.open_until, None);
}

#[test]
fn three_failed_attempts_close_the_window() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    host.call_ok(Cmd::OpenPairing);
    // Tiap percobaan mengirim `Commit` sah (membebani kuota) lalu putus tanpa kode,
    // dialog, atau penolakan pengguna.
    for round in 0..3u8 {
        let raw = RawInitiator::commit(host.socket_addr()).expect("pemrakarsa mentah");
        let left = 2 - round;
        host.expect_state(&format!("kuota tersisa {left}"), |s| {
            s.pairing.open_until.is_some() && s.pairing.attempts_left == left
        });
        drop(raw);
    }
    let st = host.expect_state("kuota habis", |s| {
        s.pairing.closed_reason == Some(PairingClosedReason::AttemptsExhausted)
    });
    assert_eq!((st.pairing.open_until, st.pairing.attempts_left), (None, 0));

    // Jendela tertutup: percobaan keempat ditolak di lapisan transport.
    let attempt = match guest.call_ok(Cmd::PairWith {
        endpoint: tetituts::engine::api::Endpoint::Ip(host.addr()),
    }) {
        Reply::Attempt { attempt } => attempt,
        other => panic!("{other:?}"),
    };
    expect_failed(&guest, attempt);
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
}

#[test]
fn mitm_transcript_shows_different_codes_and_rejection_trusts_nobody() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let proxy = MitmProxy::start(host.socket_addr()).expect("penengah");
    let at = start_pairing(&host, &guest, Some(proxy.endpoint()));
    assert_ne!(
        at.host_code, at.guest_code,
        "penengah membuat kode SAS kedua sisi berbeda"
    );
    // Sidik jari lawan yang ditampilkan adalah milik penengah, bukan perangkat asli.
    assert_ne!(fp(&at.host_sees_fingerprint), guest.id);
    assert_ne!(fp(&at.guest_sees_fingerprint), host.id);
    assert_eq!(
        fp(&at.host_sees_fingerprint),
        fp(&at.guest_sees_fingerprint)
    );

    // Pengguna membandingkan kode, melihat beda, menolak.
    confirm(&host, at.host_attempt, false, Perms::default(), false);
    confirm(&guest, at.guest_attempt, false, Perms::default(), true);
    expect_failed(&host, at.host_attempt);
    expect_failed(&guest, at.guest_attempt);
    assert!(host.store.peers().is_empty() && guest.store.peers().is_empty());
    assert!(host.state().peers.is_empty() && guest.state().peers.is_empty());
}

/// Pairing yang berhenti sebelum `ConfirmAck` sampai ke pemrakarsa: host selesai,
/// guest menyimpan entri `pending`. Mengembalikan peer, penerus (beku arah
/// host -> guest), dan id.
fn pending_guest() -> (TestPeer, TestPeer, TcpRelay) {
    let host = TestPeer::new("host");
    let guest = TestPeer::start(
        PeerOpts::new("guest")
            .manual_clock()
            .tuning(|t| t.pair_confirm_timeout = Duration::from_secs(30)),
    );
    let relay = TcpRelay::in_front_of(&host);
    let at = start_pairing(&host, &guest, Some(relay.endpoint()));
    let before = guest.buffered_pair_confirms();
    confirm(&host, at.host_attempt, true, Perms::default(), false);
    // `Confirm` host sampai ke guest; sesudahnya jawaban host (`ConfirmAck`) ditahan.
    assert!(poll_until(WAIT, || guest.buffered_pair_confirms() > before));
    relay.freeze(Dir::ToClient);
    confirm(&guest, at.guest_attempt, true, Perms::default(), true);
    let (ok, why) = pairing_result(&host, at.host_attempt);
    assert!(ok, "host selesai (why={why:?})");
    // Guest menunggu `ConfirmAck` sampai tenggat konfirmasi (jam manual), lalu pending.
    guest.advance(Duration::from_secs(31));
    let (ok, why) = pairing_result(&guest, at.guest_attempt);
    assert!(ok, "guest menyimpan entri pending (why={why:?})");
    guest.expect_state("entri pending", |s| {
        s.peers.iter().any(|p| p.id == host.id && p.pending_pair)
    });
    assert!(guest
        .store
        .peers()
        .iter()
        .any(|p| p.id == host.id && p.pending));
    (host, guest, relay)
}

#[test]
fn pending_entry_is_removed_with_a_notice_after_ten_minutes() {
    let (host, guest, _relay) = pending_guest();
    guest.advance(Duration::from_secs(600));
    let message = guest.expect_event("Notice pairing tidak tuntas", |e| match e {
        EngineEvent::Notice { code, message } if *code == PAIR_INCOMPLETE => Some(message.clone()),
        _ => None,
    });
    assert!(message.contains("10 minutes"), "{message}");
    guest.expect_state("entri dihapus", |s| s.peers.iter().all(|p| p.id != host.id));
    assert!(guest.store.peers().is_empty());
}

#[test]
fn unknown_ca_rejection_removes_the_pending_entry_with_a_notice() {
    let (host, guest, relay) = pending_guest();
    // Host tidak lagi mengenal guest (dicabut), lalu tautan dibuka: dial guest ditolak `unknown_ca`.
    host.call_ok(Cmd::Forget { peer: guest.id });
    relay.thaw(Dir::ToClient);
    let message = guest.expect_event("Notice pairing tidak tuntas", |e| match e {
        EngineEvent::Notice { code, message } if *code == PAIR_INCOMPLETE => Some(message.clone()),
        _ => None,
    });
    assert!(message.contains("rejected"), "{message}");
    guest.expect_state("entri dihapus", |s| s.peers.iter().all(|p| p.id != host.id));
    assert!(guest.store.peers().is_empty());
}

/// C-7 (review akhir): pairing ulang peer yang sudah terkonfirmasi lalu putus sebelum
/// `ConfirmAck` tidak menurunkannya ke `pending` dengan `added_at` lama (yang langsung
/// kedaluwarsa); entri tetap terkonfirmasi dan bertahan lewat 10 menit.
#[test]
fn repairing_a_confirmed_peer_does_not_downgrade_it_to_pending() {
    let host = TestPeer::new("host");
    let guest = TestPeer::start(
        PeerOpts::new("guest")
            .manual_clock()
            .tuning(|t| t.pair_confirm_timeout = Duration::from_secs(30)),
    );
    pair_with(
        &host,
        &guest,
        PairOpts {
            via: None,
            host_perms: Perms::default(),
            guest_perms: Perms::default(),
            make_controller: false,
        },
    );
    let first = guest.store.peers();
    assert!(first.iter().any(|p| p.id == host.id && !p.pending));
    let added_at = first.iter().find(|p| p.id == host.id).unwrap().added_at;
    guest.advance(Duration::from_secs(3600));
    // Use a separate relay to keep the existing session live during re-pairing.
    let relay = TcpRelay::in_front_of(&host);
    // Force fragmented delivery of the confirmation before pausing the ACK.
    relay.limit_read(8);
    let at = start_pairing(&host, &guest, Some(relay.endpoint()));
    relay.throttle(Some(1_000));
    let before = guest.buffered_pair_confirms();
    confirm(&host, at.host_attempt, true, Perms::default(), false);
    assert!(poll_until(WAIT, || guest.buffered_pair_confirms() > before));
    relay.freeze(Dir::ToClient);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert!(pairing_result(&host, at.host_attempt).0);
    guest.advance(Duration::from_secs(31));
    let (ok, why) = pairing_result(&guest, at.guest_attempt);
    assert!(ok, "guest menyimpan pairing ulang (why={why:?})");
    let stored = guest.store.peers();
    let rec = stored
        .iter()
        .find(|p| p.id == host.id)
        .expect("tetap tepercaya");
    assert!(!rec.pending, "terkonfirmasi tidak turun ke pending");
    assert_eq!(rec.added_at, added_at);
    guest.expect_state("bukan pending", |s| {
        s.peers.iter().any(|p| p.id == host.id && !p.pending_pair)
    });
    guest.advance(Duration::from_secs(601));
    assert!(guest.store.peers().iter().any(|p| p.id == host.id));
    guest.expect_state("tetap ada setelah 10 menit", |s| {
        s.peers.iter().any(|p| p.id == host.id)
    });
}

#[test]
fn forgetting_while_an_ack_is_in_flight_never_recreates_pending_trust() {
    for forget_on_guest in [true, false] {
        let host = TestPeer::new("host");
        let guest = TestPeer::new("guest");
        pair(&host, &guest, control(), false);
        let relay = TcpRelay::in_front_of(&host);
        let at = start_pairing(&host, &guest, Some(relay.endpoint()));
        let (local, local_id, remote, remote_id, incoming) = if forget_on_guest {
            (
                &guest,
                at.guest_attempt,
                &host,
                at.host_attempt,
                Dir::ToClient,
            )
        } else {
            (
                &host,
                at.host_attempt,
                &guest,
                at.guest_attempt,
                Dir::ToTarget,
            )
        };
        let before = local.buffered_pair_confirms();
        confirm(remote, remote_id, true, control(), false);
        assert!(poll_until(WAIT, || local.buffered_pair_confirms() > before));
        relay.freeze(incoming);
        confirm(local, local_id, true, control(), true);
        assert!(pairing_result(remote, remote_id).0);
        local.call_ok(Cmd::Forget { peer: remote.id });
        relay.thaw(incoming);
        assert_eq!(
            pairing_result(local, local_id),
            (false, Some("access_changed".into()))
        );
        assert!(local.store.peers().is_empty());
        local.expect_state("no stale pending entry or controller role", |s| {
            s.peers.is_empty() && !s.me.controller
        });
    }
}

#[test]
fn disabling_the_controller_during_review_overrides_its_earlier_opt_in() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, true, Perms::default(), true);
    assert_eq!(review(&host, at.host_attempt), None);
    guest.call_ok(Cmd::SetController(true));
    guest.call_ok(Cmd::SetController(false));
    confirm(&host, at.host_attempt, true, control(), false);
    assert!(pairing_result(&guest, at.guest_attempt).0);
    let after = guest.expect_state("paired", |s| s.peers.iter().any(|p| p.id == host.id));
    assert!(!after.me.controller);
    assert!(!after.settings.controller);
}

// The sender has finished, while the receiver still awaits the last ACK.
fn receiver_waiting_for_ack() -> (TestPeer, TestPeer, TcpRelay, PairingAttempt) {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let relay = TcpRelay::in_front_of(&host);
    let at = start_pairing(&host, &guest, Some(relay.endpoint()));
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    host.expect_state("review", |s| s.pairing.awaiting_decision);
    relay.freeze(Dir::ToTarget);
    confirm(&host, at.host_attempt, true, control(), false);
    assert!(pairing_result(&guest, at.guest_attempt).0);
    let pending = host.expect_state("waiting for ACK", |s| !s.pairing.awaiting_decision);
    assert!(pending.pairing.open_until.is_none());
    assert_ne!(
        pending.pairing.closed_reason,
        Some(PairingClosedReason::Paired)
    );
    assert!(host.store.peers().is_empty());
    (host, guest, relay, at)
}

#[test]
fn a_late_ack_must_not_close_admission_for_a_different_computer() {
    let (host, _guest, relay, at) = receiver_waiting_for_ack();
    host.call_ok(Cmd::OpenPairing);
    relay.thaw(Dir::ToTarget);
    assert!(pairing_result(&host, at.host_attempt).0);
    let next = TestPeer::new("another computer");
    next.call_ok(Cmd::PairWith {
        endpoint: tetituts::engine::api::Endpoint::Ip(host.addr()),
    });
    let id = host.expect_event("prompt after the previous ACK", |event| match event {
        EngineEvent::PairingPrompt { attempt, .. } => Some(*attempt),
        _ => None,
    });
    confirm(&host, id, false, Perms::default(), false);
    expect_failed(&host, id);
}

#[test]
fn a_second_pairing_for_the_same_fingerprint_supersedes_an_older_ack() {
    let (host, guest, relay, at) = receiver_waiting_for_ack();
    let second = start_pairing(&host, &guest, None);
    confirm(&guest, second.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, second.host_attempt), None);
    confirm(&host, second.host_attempt, true, Perms::default(), false);
    assert!(pairing_result(&host, second.host_attempt).0);
    assert!(pairing_result(&guest, second.guest_attempt).0);
    relay.thaw(Dir::ToTarget);
    assert_eq!(
        pairing_result(&host, at.host_attempt),
        (false, Some("access_changed".into()))
    );
    assert_eq!(host.store.peers()[0].perms, Perms::default());
}

#[test]
fn receiver_does_not_announce_success_when_it_cannot_save() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    confirm(&guest, at.guest_attempt, true, Perms::default(), false);
    assert_eq!(review(&host, at.host_attempt), None);
    host.store.fail_next_save();
    confirm(&host, at.host_attempt, true, control(), false);
    assert_eq!(
        pairing_result(&host, at.host_attempt),
        (false, Some("gagal_simpan".into()))
    );
    assert!(host.store.peers().is_empty());
    // Request a fresh snapshot after the failed commit.
    host.call_ok(Cmd::SetController(true));
    let after = host.expect_state("after failed save", |s| s.me.controller);
    assert_eq!(
        after.pairing.closed_reason,
        Some(PairingClosedReason::Closed)
    );
}

/// C-7 (D-08 atomik): peran pengendali dari dialog gagal disimpan -> entri kepercayaan
/// juga tidak tersimpan (bukan peer tanpa pihak yang men-dial).
#[test]
fn controller_role_save_failure_rolls_back_the_trust_entry() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    let at = start_pairing(&host, &guest, None);
    confirm(&host, at.host_attempt, true, Perms::default(), false);
    guest.store.fail_next_settings_save();
    confirm(&guest, at.guest_attempt, true, Perms::default(), true);
    let (ok, _) = pairing_result(&guest, at.guest_attempt);
    assert!(!ok, "simpan gagal = pairing gagal");
    assert_eq!(guest.store.failed_saves(), 1);
    assert!(guest.store.peers().iter().all(|p| p.id != host.id));
    assert!(!guest.store.settings().is_some_and(|s| s.controller));
    guest.expect_state("tidak tepercaya", |s| {
        s.peers.iter().all(|p| p.id != host.id) && !s.settings.controller
    });
}

#[test]
fn failed_repair_keeps_prior_permissions_role_and_manual_route() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    pair_with(
        &host,
        &guest,
        PairOpts {
            make_controller: false,
            ..PairOpts::default()
        },
    );
    // The first Hello finalizes the keyboard default independently of
    // pairing. Take the rollback snapshot after that transaction commits.
    wait_session(&host, &guest);
    let before = guest.store.peers();
    assert_eq!(before.len(), 1);
    assert!(!before[0].awaiting_peer_os);
    let mut changed = before[0].perms;
    changed.files_send = !changed.files_send;
    let relay = TcpRelay::in_front_of(&host);
    let at = start_pairing(&host, &guest, Some(relay.endpoint()));
    confirm(&host, at.host_attempt, true, Perms::default(), false);
    guest.store.fail_all_from_next_settings_save();
    confirm(&guest, at.guest_attempt, true, changed, true);
    assert!(!pairing_result(&guest, at.guest_attempt).0);
    assert_eq!(guest.store.peers(), before);
    guest.expect_state("prior permissions after a rejected re-pair", |s| {
        !s.settings.controller
            && s.peers
                .iter()
                .any(|p| p.id == host.id && p.my_perms == before[0].perms && !p.pending_pair)
    });
}

/// probe Tailscale otomatis saat start dan berkala (CLI tiruan, jam manual),
/// tanpa perintah `ProbeTailscale`; selang digandakan selama Tailscale tidak berjalan.
#[cfg(unix)]
#[test]
fn tailscale_is_probed_at_start_and_periodically() {
    use std::os::unix::fs::PermissionsExt;
    use tetituts::engine::api::TailscaleState;
    let dir = TempDir::new("ts-palsu");
    let count = dir.path().join("hitung");
    let mode = dir.path().join("mode");
    let json = r#"{"BackendState":"Running","Self":{"HostName":"saya","TailscaleIPs":["100.64.0.1"],"Online":true},"Peer":{}}"#;
    std::fs::write(&mode, json).unwrap();
    let cli = dir.path().join("tailscale");
    std::fs::write(
        &cli,
        format!(
            // Mode dibaca SEBELUM hitungan dicatat: begitu `wait_runs(n)` melihat probe ke-n,
            // probe itu sudah memilih hasilnya, jadi tulisan `mode` sesudahnya tidak ikut.
            "#!/bin/sh\nm=$(cat '{}')\necho x >> '{}'\n[ -n \"$m\" ] && printf '%s\\n' \"$m\"\n",
            mode.display(),
            count.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let runs = || {
        std::fs::read_to_string(&count)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };
    let wait_runs = |n: usize| {
        let end = std::time::Instant::now() + WAIT;
        while runs() < n && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        runs()
    };
    let p = TestPeer::start(PeerOpts::new("ts").manual_clock().tuning(|t| {
        t.tailscale_auto = Some(Duration::from_secs(60));
        t.tailscale_cli = Some(cli.clone());
    }));
    p.expect_state("Running dari probe saat start", |s| {
        s.me.tailscale.state == TailscaleState::Running
    });
    assert_eq!(wait_runs(1), 1);
    p.advance(Duration::from_secs(59));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(runs(), 1, "belum waktunya");
    let next_address = "100.64.0.2";
    std::fs::write(&mode, json.replace("100.64.0.1", next_address)).unwrap();
    p.advance(Duration::from_secs(2));
    // Jadwal berikutnya dihitung saat aktor menerapkan hasil probe, sesudah CLI keluar.
    p.expect_state("hasil probe kedua sudah diterapkan", |s| {
        s.me.tailscale.addresses.iter().any(|a| a == next_address)
    });
    assert_eq!(wait_runs(2), 2, "probe berkala 60 s");
    // Tailscale berhenti: probe berikutnya Stopped, lalu selang menjadi 120 s.
    std::fs::write(&mode, "").unwrap();
    p.advance(Duration::from_secs(61));
    assert_eq!(wait_runs(3), 3);
    p.expect_state("Stopped", |s| {
        s.me.tailscale.state != TailscaleState::Running
    });
    p.advance(Duration::from_secs(61));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(runs(), 3, "backoff: belum 120 s");
    p.advance(Duration::from_secs(60));
    assert_eq!(wait_runs(4), 4);
}

#[test]
fn forgotten_peer_is_refused_on_reconnect() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    pair(&host, &guest, control(), true);
    wait_session(&host, &guest);

    host.call_ok(Cmd::Forget { peer: guest.id });
    host.expect_state("host kosong", |s| s.peers.is_empty());
    assert!(host.store.peers().is_empty());
    // Guest (pengendali) mencoba lagi dan ditolak karena sertifikatnya sudah dicabut.
    let sg = guest.expect_state("ditolak lawan", |s| {
        s.peers
            .iter()
            .any(|p| p.id == host.id && !p.online && p.last_error.is_some())
    });
    let err = sg.peers[0].last_error.clone().unwrap();
    assert!(
        err.contains("rejected") || err.contains("removed the pairing"),
        "alasan penolakan: {err}"
    );
    assert!(host.state().peers.is_empty(), "host tidak menerima kembali");
    assert_eq!(host.state().controlled_by, None);
}

#[test]
fn changed_certificate_is_rejected() {
    let host = TestPeer::new("host");
    let guest = TestPeer::new("guest");
    pair(&host, &guest, control(), true);
    wait_session(&host, &guest);

    // Host lama pergi; perangkat lain (identitas baru) mengambil alamat/port yang sama.
    let port = host.port;
    host.shutdown();
    guest.expect_state("host luring", |s| s.peers.iter().any(|p| !p.online));
    let impostor = TestPeer::start(PeerOpts::new("host").port(port));
    assert_eq!(impostor.port, port);
    assert_ne!(impostor.id, host.id);
    guest.call_ok(Cmd::Connect { peer: host.id });
    let sg = guest.expect_state("sertifikat berganti ditolak", |s| {
        s.peers.iter().any(|p| {
            p.id == host.id
                && !p.online
                && p.last_error
                    .as_deref()
                    // Bukan sisa "the other computer shut down" dan bukan koneksi ditolak: dial sampai ke
                    // impostor dan sertifikatnya ditolak (`invalid data`).
                    .is_some_and(|e| {
                        e != "the other computer shut down" && !e.to_lowercase().contains("refused")
                    })
        })
    });
    assert!(!sg.peers[0].online);
    assert!(impostor.state().peers.is_empty());
    assert_eq!(impostor.state().controlled_by, None);
}

#[test]
fn an_incoming_session_stops_the_next_outbound_fallback() {
    use std::net::TcpListener;
    use tetituts::engine::api::Persisted;
    use tetituts::identity::Identity;
    use tetituts::trust::TrustedPeer;

    // One address is still waiting for its first reply when the other
    // computer connects. A new fallback would compete with that live session.
    let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
    let fallback = TcpListener::bind("127.0.0.1:0").unwrap();
    stalled.set_nonblocking(true).unwrap();
    fallback.set_nonblocking(true).unwrap();
    let a = Identity::generate().unwrap();
    let b = Identity::generate().unwrap();
    let mut saved_a = TrustedPeer::new(a.certificate().clone(), "A", control())
        .unwrap()
        .to_record();
    let mut saved_b = TrustedPeer::new(b.certificate().clone(), "B", control())
        .unwrap()
        .to_record();
    saved_b.addresses = vec![
        format!("last:{}", stalled.local_addr().unwrap()),
        fallback.local_addr().unwrap().to_string(),
    ];
    let a = TestPeer::start(PeerOpts::new("A").identity(a).persisted(Persisted {
        peers: vec![saved_b],
        ..Persisted::default()
    }));
    let mut pending = None;
    assert!(poll_until(WAIT, || {
        pending = stalled.accept().ok();
        pending.is_some()
    }));
    saved_a.addresses = vec![a.socket_addr().to_string()];
    let b = TestPeer::start(PeerOpts::new("B").identity(b).persisted(Persisted {
        peers: vec![saved_a],
        ..Persisted::default()
    }));
    wait_session(&a, &b);
    let generation = a.peer_view(b.id).unwrap().session.unwrap();
    drop(pending);
    assert!(
        !poll_until(Duration::from_millis(800), || fallback.accept().is_ok()),
        "a late fallback opened after the reverse session was ready"
    );
    assert_eq!(a.peer_view(b.id).unwrap().session, Some(generation));
    assert!(b.peer_view(a.id).unwrap().online);
}

#[test]
fn two_controllers_dialing_each_other_end_up_with_one_connection() {
    check_crossed_dials(false);
}

#[test]
fn delayed_preferred_dial_replaces_the_already_visible_connection() {
    check_crossed_dials(true);
}

fn check_crossed_dials(delay_preferred: bool) {
    let (probe_a, log_a) = DialerProbe::new();
    let (probe_b, log_b) = DialerProbe::new();
    let a = TestPeer::start(PeerOpts::new("A").hooks(probe_a));
    let b = TestPeer::start(PeerOpts::new("B").hooks(probe_b));
    let relay_a = TcpRelay::in_front_of(&a);
    let relay_b = TcpRelay::in_front_of(&b);
    // Saling tepercaya dan saling tahu alamat lewat kedua penerus.
    pair_with(
        &a,
        &b,
        PairOpts {
            via: Some(relay_a.endpoint()),
            ..PairOpts::default()
        },
    );
    pair_with(
        &b,
        &a,
        PairOpts {
            via: Some(relay_b.endpoint()),
            ..PairOpts::default()
        },
    );
    let observes_dialer = |a_opens: bool| {
        let (la, lb) = (lock_log(&log_a), lock_log(&log_b));
        la.exposed_now == [b.id]
            && lb.exposed_now == [a.id]
            && if a_opens {
                la.dialer_now == [b.id] && lb.dialer_now.is_empty()
            } else {
                lb.dialer_now == [a.id] && la.dialer_now.is_empty()
            }
    };
    let (accepted_a, accepted_b) = hold_crossed_dials(&a, &b, &relay_a, &relay_b);
    let (winner, loser) = if a.id < b.id {
        (&relay_b, &relay_a)
    } else {
        (&relay_a, &relay_b)
    };
    if delay_preferred {
        // Make the larger ID's connection fully visible before the smaller
        // ID finishes dialing. A cached hook sample can still name this link
        // just after both engines have already replaced it.
        loser.thaw(Dir::ToTarget);
        wait_session(&a, &b);
        assert!(poll_until(WAIT, || observes_dialer(a.id > b.id)));
        winner.thaw(Dir::ToTarget);
    } else {
        relay_a.thaw(Dir::ToTarget);
        relay_b.thaw(Dir::ToTarget);
    }

    wait_session(&a, &b);
    assert!(
        poll_until(WAIT, || winner.open_connections() == 1
            && loser.open_connections() == 0),
        "D-06: tersisa satu koneksi (a={}, b={})",
        relay_a.open_connections(),
        relay_b.open_connections()
    );
    wait_session(&a, &b);

    // The hooks sample on separate ticks. Wait for both to reflect the
    // surviving socket, then verify the same role after the redial window.
    assert!(
        poll_until(WAIT, || observes_dialer(a.id < b.id)),
        "D-06: the lower ID must open the data channel"
    );

    // Tanpa dial ulang: tiap relay menerima tepat satu koneksi baru sejak dial ditahan
    // dan tidak bertambah selama jendela pengamatan (kedua-tutup + redial akan menambah).
    let after = (relay_a.accepted(), relay_b.accepted());
    assert_eq!(
        after,
        (accepted_a + 1, accepted_b + 1),
        "tepat satu dial per arah"
    );
    assert!(
        !poll_until(Duration::from_millis(800), || {
            (relay_a.accepted(), relay_b.accepted()) != after
        }),
        "ada dial ulang setelah resolusi duplikat"
    );
    assert_eq!(
        (winner.open_connections(), loser.open_connections()),
        (1, 0)
    );
    assert!(observes_dialer(a.id < b.id));
    for (p, other) in [(&a, &b), (&b, &a)] {
        let v = p.peer_view(other.id).expect("peer terdaftar");
        assert!(v.online, "{} tetap online", p.name);
        assert_eq!(v.last_error, None, "{}: last_error harus kosong", p.name);
    }
}

#[test]
fn remembered_peer_reconnects_after_restart_and_network_loss_without_controller() {
    use tetituts::engine::api::Persisted;
    use tetituts::identity::Identity;

    let host = TestPeer::new("host");
    let relay = TcpRelay::in_front_of(&host);
    let identity = Identity::generate().unwrap();
    let record = identity.credential_record();
    let guest = TestPeer::start(PeerOpts::new("guest").identity(identity));
    pair_with(
        &host,
        &guest,
        PairOpts {
            via: Some(relay.endpoint()),
            ..PairOpts::default()
        },
    );
    wait_session(&host, &guest);
    let mut records = guest.store.peers();
    records[0].addresses = vec![format!("last:{}", relay.endpoint())];
    guest.shutdown();

    relay.refuse(true);
    let guest = TestPeer::start(
        PeerOpts::new("guest")
            .identity(Identity::from_credential_record(&record).unwrap())
            .persisted(Persisted {
                peers: records,
                ..Persisted::default()
            }),
    );
    guest.expect_state("rute tersimpan gagal saat startup", |s| {
        s.peers.iter().any(|p| !p.online && p.last_error.is_some())
    });
    relay.refuse(false);
    wait_session(&host, &guest);
    assert!(!guest.state().me.controller);

    relay.refuse(true);
    relay.cut();
    guest.expect_state("jaringan terputus", |s| s.peers.iter().any(|p| !p.online));
    // Sambung otomatis terus mencoba selama tujuan menolak.
    guest.expect_state("mencoba menyambung", |s| {
        s.peers.iter().any(|p| !p.online && p.connecting)
    });
    relay.refuse(false);
    wait_session(&host, &guest);
}

#[test]
fn manual_disconnect_holds_off_incoming_reconnect_until_resumed() {
    let host = TestPeer::new("host");
    let relay = TcpRelay::in_front_of(&host);
    let guest = TestPeer::new("guest");
    pair_with(
        &host,
        &guest,
        PairOpts {
            via: Some(relay.endpoint()),
            ..PairOpts::default()
        },
    );
    wait_session(&host, &guest);

    let accepted = relay.accepted();
    host.call_ok(Cmd::Disconnect { peer: guest.id });
    host.expect_state("diputus manual", |s| s.peers.iter().all(|p| !p.online));
    // Ditahan setelah Hentikan: UI tidak boleh menampilkan percobaan yang masih berjalan.
    host.expect_state("ditahan, tidak mencoba", |s| {
        s.peers.iter().all(|p| !p.connecting)
    });
    assert!(poll_until(WAIT, || relay.accepted() > accepted));
    assert!(poll_until(WAIT, || relay.open_connections() == 0));
    assert!(host.state().peers.iter().all(|p| !p.online));

    host.call_ok(Cmd::Connect { peer: guest.id });
    wait_session(&host, &guest);
}

fn lock_log(log: &std::sync::Mutex<DialerLog>) -> std::sync::MutexGuard<'_, DialerLog> {
    log.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn power_guard_is_held_while_a_session_is_live_and_released_after() {
    use std::sync::atomic::Ordering::SeqCst;
    let (pa, pb) = (CountingPower::default(), CountingPower::default());
    let a = TestPeer::start(PeerOpts::new("A").power(pa.clone()));
    let b = TestPeer::start(PeerOpts::new("B").power(pb.clone()));
    assert_eq!((pa.holds.load(SeqCst), pb.holds.load(SeqCst)), (0, 0));
    pair(&a, &b, control(), true);
    wait_session(&a, &b);
    assert!(
        poll_until(WAIT, || pa.active.load(SeqCst) == 1
            && pb.active.load(SeqCst) == 1),
        "D-17: tepat satu penjaga selama sesi (a={}, b={})",
        pa.active.load(SeqCst),
        pb.active.load(SeqCst)
    );
    // Once per session, not on every state change.
    assert_eq!((pa.holds.load(SeqCst), pb.holds.load(SeqCst)), (1, 1));
    // Both computers may still go to sleep on their own while nobody uses them.
    assert_eq!((pa.awake.load(SeqCst), pb.awake.load(SeqCst)), (0, 0));

    // Lawan berhenti -> sesi di A berakhir -> penjaga A dilepas; B sendiri dilepas saat shutdown.
    b.shutdown();
    assert_eq!(pb.active.load(SeqCst), 0, "shutdown melepas penjaga");
    assert!(
        poll_until(WAIT, || pa.active.load(SeqCst) == 0),
        "penjaga dilepas setelah sesi berakhir"
    );
    a.shutdown();
    assert_eq!(pa.active.load(SeqCst), 0);
}

#[test]
fn diagnosis_distinguishes_reachability_from_current_device_trust() {
    use tetituts::engine::api::{DiagCode, DiagStatus};
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    let check = |known: bool, request_id: u64| {
        a.call_ok(Cmd::RequestDiagnosis {
            endpoint: b.addr(),
            request_id,
        });
        let got = a.expect_event("Diagnosis", |e| match e {
            EngineEvent::Diagnosis {
                endpoint,
                request_id: id,
                steps,
            } if endpoint == &b.addr() => {
                assert_eq!(*id, Some(request_id));
                Some(steps.clone())
            }
            _ => None,
        });
        assert_eq!(
            got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["resolve", "tcp", "tls", "trust"],
            "{got:?}"
        );
        assert!(
            got[..3].iter().all(|s| s.status == DiagStatus::Ok),
            "{got:?}"
        );
        let identity = &got[3];
        if known {
            assert_eq!(identity.status, DiagStatus::Ok);
            assert_eq!(identity.code, None);
        } else {
            assert_eq!(identity.status, DiagStatus::Failed);
            assert_eq!(identity.code, Some(DiagCode::UntrustedPeer));
            assert!(identity
                .advice
                .as_deref()
                .unwrap()
                .contains("Connect a computer"));
        }
        assert_eq!(a.state().peers.len(), usize::from(known));
        assert!(a.state().peers.iter().all(|p| !p.pending_pair));
    };
    check(false, 100);
    pair(&a, &b, control(), true);
    wait_session(&a, &b);
    check(true, 101);
    a.call_ok(Cmd::Forget { peer: b.id });
    a.expect_state("removed before checking again", |state| {
        state.peers.is_empty()
    });
    check(false, 102);
}

#[test]
fn diagnosis_endpoint_echoes_the_diagnose_string_verbatim() {
    let a = TestPeer::new("A");
    let endpoint = "  LocalHost:1 ".to_string();
    a.call_ok(Cmd::Diagnose {
        endpoint: endpoint.clone(),
    });
    let got = a.expect_event("Diagnosis", |e| match e {
        EngineEvent::Diagnosis {
            endpoint,
            request_id: None,
            ..
        } => Some(endpoint.clone()),
        _ => None,
    });
    assert_eq!(got.as_bytes(), endpoint.as_bytes());
}

#[test]
fn preview_layout_and_peer_options_work_over_call_and_persist() {
    let a = TestPeer::new("A");
    let b = TestPeer::new("B");
    pair(&a, &b, control(), true);
    wait_session(&a, &b);

    assert_eq!(
        a.call(Cmd::PreviewLayout {
            req: 42,
            doc: LayoutDoc::empty()
        }),
        Ok(Reply::Done)
    );
    a.expect_event("LayoutPreview", |e| {
        matches!(e, EngineEvent::LayoutPreview { req: 42, .. }).then_some(())
    });

    assert_eq!(
        a.call(Cmd::SetPeerOptions {
            peer: b.id,
            auto_connect: false,
            swap_ctrl_cmd: true
        }),
        Ok(Reply::Done)
    );
    let rec = a.store.peers().into_iter().find(|p| p.id == b.id).unwrap();
    assert!(!rec.auto_connect && rec.swap_ctrl_cmd, "tersimpan di store");
    let view = a.expect_state("opsi di state", |s| {
        s.peers
            .iter()
            .any(|p| p.id == b.id && !p.options.auto_connect && p.options.swap_ctrl_cmd)
    });
    assert_eq!(view.peers.len(), 1);
    assert_eq!(
        a.call(Cmd::SetPeerOptions {
            peer: [9; 32],
            auto_connect: true,
            swap_ctrl_cmd: false
        })
        .unwrap_err()
        .code,
        codes::UNKNOWN_PEER
    );
}

#[test]
fn fleet_pairs_one_controller_with_three_targets_and_links_can_be_frozen() {
    let fleet = Fleet::new(3, control());
    let st = fleet.controller.state();
    assert_eq!(st.peers.len(), 3);
    for (i, t) in fleet.targets.iter().enumerate() {
        fleet.controller.wait_online(t);
        t.wait_online(&fleet.controller);
        assert_eq!(fleet.id(i), t.id);
        assert!(fleet.relays[i].open_connections() >= 1);
    }
    // Pembekuan menahan byte tanpa menutup koneksi; pemutusan menutupnya.
    let sent = fleet.relays[1].bytes(Dir::ToTarget);
    fleet.freeze(1, Dir::ToTarget);
    assert!(fleet.relays[1].open_connections() >= 1);
    fleet.thaw(1, Dir::ToTarget);
    fleet.cut(2);
    assert!(poll_until(WAIT, || fleet.relays[2].open_connections() == 0));
    assert!(fleet.relays[1].bytes(Dir::ToTarget) >= sent);
}

#[test]
fn incoming_session_is_hidden_from_hooks_until_the_peer_hello_arrives() {
    use std::net::TcpStream;
    use tetituts::engine::api::Persisted;
    use tetituts::identity::Identity;
    use tetituts::transport::{connect_trusted, Channel};
    use tetituts::trust::{TrustStore, TrustedPeer};

    // m-2/K30-03: sesi baru baru terlihat kait setelah resolusi Duplicate dan Hello sah.
    // Klien kendali mentah (B tepercaya) menyelesaikan TLS, membaca Hello A, lalu diam.
    let (id_a, id_b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let rec_b = TrustedPeer::new(id_b.certificate().clone(), "B", control()).unwrap();
    let trust_b = TrustStore::new();
    trust_b.insert(TrustedPeer::new(id_a.certificate().clone(), "A", Perms::default()).unwrap());
    let (probe, log) = DialerProbe::new();
    let a = TestPeer::start(
        PeerOpts::new("A")
            .identity(id_a)
            .hooks(probe)
            .persisted(Persisted {
                peers: vec![rec_b.to_record()],
                ..Persisted::default()
            }),
    );
    let mut conn = connect_trusted(
        TcpStream::connect(a.socket_addr()).unwrap(),
        &id_b,
        &trust_b,
        a.id,
        Channel::Control,
        WAIT,
    )
    .expect("TLS kendali ke A");
    conn.read_frame().expect("Hello A: sesi sudah dibuat di A");
    // >= 4 tick kait (250 ms) selagi sesi hidup tanpa Hello lawan.
    std::thread::sleep(Duration::from_millis(1200));
    let seen = lock_log(&log).exposed_ever.clone();
    assert!(seen.is_empty(), "sesi tanpa Hello terlihat kait: {seen:?}");
    drop(conn);
}

/// C-4(a): alamat Manual ke-9 lewat `ConfirmPairing` (jalur K-5 UI) ditolak, tanpa
/// mengusir alamat lama dan tanpa kepercayaan baru di sisi lawan.
#[test]
fn ninth_manual_address_via_confirm_pairing_is_refused_without_eviction() {
    use tetituts::engine::api::Persisted;
    use tetituts::identity::Identity;
    use tetituts::trust::TrustedPeer;

    let id_host = Identity::generate().unwrap();
    let mut rec = TrustedPeer::new(id_host.certificate().clone(), "host", Perms::default())
        .unwrap()
        .to_record();
    // 8 alamat Manual (port tertutup; auto_connect mati agar tak mengganggu).
    rec.addresses = (1..=8)
        .map(|i| format!("127.0.0.1:{}", 40_000 + i))
        .collect();
    rec.auto_connect = false;
    let before = rec.addresses.clone();
    let host = TestPeer::start(PeerOpts::new("host").identity(id_host));
    let guest = TestPeer::start(PeerOpts::new("guest").persisted(Persisted {
        peers: vec![rec],
        ..Persisted::default()
    }));

    // Pairing ulang lewat alamat ke-9 (alamat nyata host, bukan salah satu dari 8).
    let at = start_pairing(&host, &guest, None);
    confirm(&host, at.host_attempt, true, Perms::default(), false);
    let err = guest
        .call(Cmd::ConfirmPairing {
            attempt: at.guest_attempt,
            accept: true,
            perms: Perms::default(),
            make_controller: false,
            request: None,
        })
        .expect_err("alamat ke-9 harus ditolak");
    assert_eq!(err.code, "alamat_manual_penuh");

    // Pairing dibatalkan di kedua sisi; host tidak menyimpan kepercayaan.
    expect_failed(&guest, at.guest_attempt);
    expect_failed(&host, at.host_attempt);
    assert!(host.store.peers().is_empty(), "lawan tak boleh tepercaya");
    assert!(host.state().peers.is_empty());
    // Tidak ada alamat terusir dan alamat ke-9 tidak masuk.
    let gp = guest.store.peers();
    assert_eq!(gp.len(), 1);
    assert_eq!(gp[0].addresses, before, "alamat Manual tidak berubah");
}

/// Hub berkait berbagi + dua tujuan lewat penerus, seperti `Fleet::new` (yang memasang hub
/// tanpa kait berbagi, jadi hub tak punya FILE_RECEIVE). Izin hub untuk tujuan `i` =
/// `files_receive` hanya bila `i == 0`.
fn hub_with_two_targets() -> (TestPeer, Vec<TestPeer>, Vec<TcpRelay>) {
    let (probe, _log) = DialerProbe::new();
    let hub = TestPeer::start(PeerOpts::new("hub").hooks(probe));
    let (mut targets, mut relays) = (Vec::new(), Vec::new());
    for i in 0..2 {
        let t = TestPeer::new(&format!("tujuan-{i}"));
        let r = TcpRelay::in_front_of(&t);
        pair_with(
            &t,
            &hub,
            PairOpts {
                via: Some(r.endpoint()),
                host_perms: control(),
                guest_perms: Perms {
                    files_receive: i == 0,
                    ..Perms::default()
                },
                make_controller: true,
            },
        );
        wait_session(&hub, &t);
        targets.push(t);
        relays.push(r);
    }
    (hub, targets, relays)
}

/// Tunggu roster `t` diawali hub dengan `files_receive == want` dan memuat `other`.
fn roster_hub_first(t: &TestPeer, hub: DeviceId, other: DeviceId, want: bool) -> bool {
    t.wait_state(
        |s| {
            s.roster
                .first()
                .is_some_and(|r| r.id == hub && r.files_receive == want)
                && s.roster.iter().any(|r| r.id == other)
                && s.roster.iter().all(|r| r.id != t.id)
        },
        WAIT,
    )
    .is_some()
}

/// C-4(b): roster di tujuan diawali hub dan memuat tujuan lain; `files_receive` entri hub =
/// izin hub untuk tujuan itu (`sync_rosters`).
#[test]
fn target_roster_lists_hub_first_with_hub_files_receive_permission() {
    let (hub, targets, _relays) = hub_with_two_targets();
    let (hub_id, id0, id1) = (hub.id, targets[0].id, targets[1].id);
    assert!(
        roster_hub_first(&targets[0], hub_id, id1, true),
        "roster tujuan-0: {:?}",
        targets[0].state().roster
    );
    assert!(
        roster_hub_first(&targets[1], hub_id, id0, false),
        "roster tujuan-1: {:?}",
        targets[1].state().roster
    );
}

/// C-4(b), bagian `SetPerms`: regresi `cmd_set_perms` yang dulu tidak menyetel
/// `peers_dirty`, sehingga tujuan terus memegang `files_receive` lama di roster-nya.
#[test]
fn target_roster_hub_entry_follows_set_perms_on_the_hub() {
    let (hub, targets, _relays) = hub_with_two_targets();
    let (hub_id, id1) = (hub.id, targets[1].id);
    assert!(roster_hub_first(&targets[0], hub_id, id1, true));
    hub.call_ok(Cmd::SetPerms {
        peer: targets[0].id,
        perms: Perms::default(),
    });
    assert!(
        roster_hub_first(&targets[0], hub_id, id1, false),
        "setelah SetPerms: {:?}",
        targets[0].state().roster
    );
}

/// `Roster` hanya diterima dari peer yang kita beri izin `control`; klaim
/// `Hello.controller` saja tidak cukup. Setelah izin hub dicabut di tujuan, perubahan
/// izin hub tidak lagi mengubah roster tujuan.
#[test]
fn target_ignores_roster_from_peer_without_control_permission() {
    let (hub, targets, _relays) = hub_with_two_targets();
    let (hub_id, id1) = (hub.id, targets[1].id);
    assert!(roster_hub_first(&targets[0], hub_id, id1, true));
    targets[0].call_ok(Cmd::SetPerms {
        peer: hub_id,
        perms: Perms::default(),
    });
    hub.call_ok(Cmd::SetPerms {
        peer: targets[0].id,
        perms: Perms::default(),
    });
    assert!(
        !roster_hub_first(&targets[0], hub_id, id1, false),
        "roster dari peer tanpa izin control harus diabaikan"
    );
}

/// R1-1: regresi `apply_settings` yang dulu hanya menyetel `peers_dirty` bila `controller`
/// berubah, sehingga nama hub dan label folder terima hub di roster tujuan tetap basi
/// setelah `UpdateSettings`.
#[test]
fn target_roster_hub_entry_follows_hub_name_and_receive_dir() {
    let (hub, targets, _relays) = hub_with_two_targets();
    let (hub_id, t) = (hub.id, &targets[0]);
    assert!(roster_hub_first(t, hub_id, targets[1].id, true));
    let hub_entry = |f: &dyn Fn(&tetituts::engine::api::RosterView) -> bool| {
        t.wait_state(
            |s| s.roster.first().is_some_and(|r| r.id == hub_id && f(r)),
            WAIT,
        )
        .is_some()
    };

    let mut s = hub.state().settings;
    s.name = "hub-baru".into();
    hub.call_ok(Cmd::UpdateSettings(s));
    assert!(
        hub_entry(&|r| r.name == "hub-baru"),
        "setelah ganti nama: {:?}",
        t.state().roster
    );

    let other = hub.dir.path().join("folder-lain");
    std::fs::create_dir_all(&other).expect("folder terima baru");
    let mut s = hub.state().settings;
    s.receive_dir = other;
    hub.call_ok(Cmd::UpdateSettings(s));
    assert!(
        hub_entry(&|r| r.receive_label == "folder-lain" && r.files_receive),
        "setelah ganti folder terima: {:?}",
        t.state().roster
    );
}

/// Bawaan `swap_ctrl_cmd` entri BARU = tepat satu sisi macOS (dihitung pada `Hello`
/// pertama); entri lama dan pilihan pengguna tidak disentuh pairing ulang.
#[test]
fn new_peer_swap_ctrl_cmd_default_follows_the_os_pair_and_user_choice_sticks() {
    use tetituts::proto::Os;
    let start = |name: &str, os| {
        let mut o = PeerOpts::new(name);
        o.os = Some(os);
        TestPeer::start(o)
    };
    let swap = |me: &TestPeer, other: &TestPeer| {
        let rec = me.store.peers().into_iter().find(|p| p.id == other.id);
        rec.expect("tepercaya").swap_ctrl_cmd
    };
    let (mac, win, lin) = (
        start("mac", Os::Macos),
        start("win", Os::Windows),
        start("lin", Os::Linux),
    );
    pair(&mac, &win, control(), true);
    wait_session(&mac, &win);
    for (me, other) in [(&mac, &win), (&win, &mac)] {
        me.expect_state("bawaan tukar di state", |s| {
            s.peers
                .iter()
                .any(|p| p.id == other.id && p.options.swap_ctrl_cmd)
        });
        assert!(swap(me, other), "{}: tersimpan", me.name);
    }
    // Tidak ada sisi macOS: tetap mati.
    pair(&win, &lin, control(), true);
    wait_session(&win, &lin);
    assert!(!swap(&win, &lin) && !swap(&lin, &win));

    // Pilihan pengguna bertahan lewat pairing ulang (entri sudah ada).
    assert_eq!(
        mac.call(Cmd::SetPeerOptions {
            peer: win.id,
            auto_connect: true,
            swap_ctrl_cmd: false
        }),
        Ok(Reply::Done)
    );
    pair(&mac, &win, control(), true);
    wait_session(&mac, &win);
    mac.expect_state("their_perms setelah pairing ulang", |s| {
        s.peers.iter().any(|p| p.id == win.id && p.online)
    });
    assert!(!swap(&mac, &win), "pairing ulang tidak mengubah pilihan");
}

#[test]
fn first_hello_mapping_survives_restart_and_never_overrides_a_saved_choice() {
    use tetituts::engine::api::Persisted;
    use tetituts::identity::Identity;
    use tetituts::proto::Os;
    use tetituts::trust::TrustedPeer;

    for (awaiting_peer_os, saved_swap, expected) in [(true, false, true), (false, false, false)] {
        let mac_id = Identity::generate().unwrap();
        let win_id = Identity::generate().unwrap();
        let mut win = TrustedPeer::new(win_id.certificate().clone(), "win", control()).unwrap();
        win.options.auto_connect = false;
        let mut opts = PeerOpts::new("mac").persisted(Persisted {
            peers: vec![win.to_record()],
            ..Persisted::default()
        });
        opts.os = Some(Os::Macos);
        let mac = TestPeer::start(opts.identity(clone_identity(&mac_id)));
        let mut saved = TrustedPeer::new(mac_id.certificate().clone(), "mac", control())
            .unwrap()
            .to_record();
        saved.awaiting_peer_os = awaiting_peer_os;
        saved.swap_ctrl_cmd = saved_swap;
        saved.addresses = vec![mac.socket_addr().to_string()];
        // Serialize through the profile format, including the old format
        // where the new flag is absent.
        let json = serde_json::to_string(&saved).unwrap();
        assert_eq!(json.contains("awaiting_peer_os"), awaiting_peer_os);
        let mut opts = PeerOpts::new("win").persisted(Persisted {
            peers: vec![serde_json::from_str(&json).unwrap()],
            ..Persisted::default()
        });
        opts.os = Some(Os::Windows);
        let win = TestPeer::start(opts.identity(win_id));
        wait_session(&mac, &win);
        let saved = win.store.peers().remove(0);
        assert!(!saved.awaiting_peer_os);
        assert_eq!(saved.swap_ctrl_cmd, expected);
    }
}
