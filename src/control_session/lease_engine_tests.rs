use super::*;
use crate::proto::{LEASE_FAST_DEFAULT, LEASE_SLOW_DEFAULT};

const KEY: Control = Control::Key(4);
const FOCUS: LeasePurpose = LeasePurpose::Focus;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn counter_rng() -> Rng {
    let mut n = 0u8;
    Box::new(move || {
        n = n.wrapping_add(1);
        Ok([n; 16])
    })
}

fn target() -> TargetLease {
    TargetLease::with_rng((ms(750), ms(200), ms(500)), counter_rng()).unwrap()
}

fn controller() -> ControllerLease {
    ControllerLease::new((ms(750), ms(200), ms(500))).unwrap()
}

fn ok(_: Input) -> io::Result<()> {
    Ok(())
}

/// Ambil (id, nonce) dari keluaran `request` tujuan.
fn granted(out: &Out) -> (SessionId, [u8; 16]) {
    let frames: Vec<_> = out.frames().copied().collect();
    let [Frame::Grant { id }, Frame::Challenge { id: id2, nonce }] = frames[..] else {
        panic!("expected Grant+Challenge, got {out:?}")
    };
    assert_eq!(id, id2);
    (id, nonce)
}

fn only_msg(out: &Out) -> Message {
    let msgs: Vec<_> = out.msgs().cloned().collect();
    assert_eq!(msgs.len(), 1, "{out:?}");
    msgs[0].clone()
}

#[test]
fn timing_validation() {
    assert!(TargetLease::new(LEASE_FAST_DEFAULT).is_some());
    assert!(TargetLease::new(LEASE_SLOW_DEFAULT).is_some());
    assert!(ControllerLease::new(LEASE_SLOW_DEFAULT).is_some());
    for bad in [
        (ms(0), ms(1), ms(1)),
        (ms(1501), ms(200), ms(500)),
        (ms(750), ms(0), ms(500)),
        (ms(750), ms(750), ms(500)),
        (ms(750), ms(200), ms(0)),
    ] {
        assert!(TargetLease::new(bad).is_none(), "{bad:?}");
        assert!(ControllerLease::new(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn heartbeat_replay_input_replay_and_pending_cleanup() {
    let t0 = Instant::now();
    let mut target = target();
    let out = target.request(1, t0);
    let (id, _) = granted(&out);
    let mut applied = Vec::new();
    for (seq, event) in [(1, Input::Down(KEY)), (2, Input::Up(KEY))] {
        let out = target.on_frame(Frame::Input { id, seq, event }, t0, |event| {
            applied.push(event);
            if event == Input::Up(KEY) {
                return Err(io::Error::other("uncertain release"));
            }
            Ok(())
        });
        if event == Input::Up(KEY) {
            assert_eq!(out.events[0], LeaseEvent::ApplyFailed(io::ErrorKind::Other));
        }
    }
    // Up gagal: lease berakhir Error, tuts tetap milik mesin, belum ada LeaseEnded.
    assert!(target.has_pending_releases());
    assert!(target.active_id().is_none());
    let mut retried = Vec::new();
    let out = target
        .retry_releases(|e| {
            retried.push(e);
            Ok(())
        })
        .unwrap();
    assert_eq!(retried, [Input::Up(KEY)]);
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Error
        }
    );
    assert!(!target.has_pending_releases());
    // Seperti tes lama: Down, Up (gagal), Up (pelepasan langsung, gagal lagi); Up ulang di atas.
    assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY), Input::Up(KEY)]);
}

#[test]
fn challenge_response_cycle_and_replayed_response_ends_lease() {
    let t0 = Instant::now();
    let mut target = target();
    let (id, nonce) = granted(&target.request(1, t0));
    let out = target.on_frame(Frame::Response { id, nonce }, t0 + ms(200), ok);
    let [Frame::Challenge { nonce: next, .. }] = out.frames().copied().collect::<Vec<_>>()[..]
    else {
        panic!("{out:?}")
    };
    assert_ne!(next, nonce);
    // Response memperpanjang masa lease sampai tenggat Challenge (200 + 750 ms).
    assert_eq!(target.next_deadline(), Some(t0 + ms(750)));
    // Response yang sama diulang: nonce lama -> Error.
    let out = target.on_frame(Frame::Response { id, nonce }, t0 + ms(300), ok);
    assert!(out.events.contains(&LeaseEvent::Ended {
        id,
        why: EndReason::Error
    }));
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Error
        }
    );
}

#[test]
fn idle_deadline_releases_exactly_at_deadline_with_connection_open() {
    let t0 = Instant::now();
    let mut target = target();
    let (id, _) = granted(&target.request(1, t0));
    let mut applied = Vec::new();
    target.on_frame(
        Frame::Input {
            id,
            seq: 0,
            event: Input::Down(KEY),
        },
        t0,
        |e| {
            applied.push(e);
            Ok(())
        },
    );
    assert_eq!(target.next_deadline(), Some(t0 + ms(750)));
    assert!(target.tick(t0 + ms(749), ok).is_empty());
    let out = target.tick(t0 + ms(750), |e| {
        applied.push(e);
        Ok(())
    });
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Expired
        }
    );
    assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY)]);
    assert!(target.active_id().is_none());
    // Frame lama setelah kedaluwarsa diabaikan.
    assert!(target
        .on_frame(Frame::End { id }, t0 + ms(800), ok)
        .is_empty());
}

#[test]
fn local_takeover_releases_and_reports() {
    let t0 = Instant::now();
    let mut target = target();
    let (id, _) = granted(&target.request(1, t0));
    let mut applied = Vec::new();
    let mut apply = |e: Input| {
        applied.push(e);
        Ok(())
    };
    target.on_frame(
        Frame::Input {
            id,
            seq: 0,
            event: Input::Down(KEY),
        },
        t0,
        &mut apply,
    );
    let out = target.end(EndReason::Takeover, &mut apply);
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Takeover
        }
    );
    assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY)]);
    assert!(target.end(EndReason::Takeover, ok).is_empty());
}

#[test]
fn controller_end_releases_then_acks_released_and_malformed_ends_error() {
    let t0 = Instant::now();
    for mode in 0..2 {
        let mut target = target();
        let (id, _) = granted(&target.request(1, t0));
        let mut events = Vec::new();
        let mut apply = |e: Input| {
            events.push(e);
            Ok(())
        };
        target.on_frame(
            Frame::Input {
                id,
                seq: 0,
                event: Input::Down(KEY),
            },
            t0,
            &mut apply,
        );
        let (frame, why) = if mode == 0 {
            (Frame::End { id }, EndReason::Released)
        } else {
            (Frame::Grant { id }, EndReason::Error)
        };
        let out = target.on_frame(frame, t0 + ms(1), &mut apply);
        assert_eq!(only_msg(&out), Message::LeaseEnded { id, why });
        assert_eq!(events, [Input::Down(KEY), Input::Up(KEY)]);
    }
}

#[test]
fn second_lease_on_same_connection_after_end() {
    let t0 = Instant::now();
    let mut target = target();
    let (id1, _) = granted(&target.request(7, t0));
    let out = target.on_frame(Frame::End { id: id1 }, t0, ok);
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id: id1,
            why: EndReason::Released
        }
    );
    let (id2, _) = granted(&target.request(7, t0 + ms(10)));
    assert_ne!(id1, id2);
    assert_eq!(target.active_conn(), Some(7));
    // Frame untuk id lama tidak berpengaruh pada lease kedua.
    let mut applied = Vec::new();
    let out = target.on_frame(
        Frame::Input {
            id: id1,
            seq: 0,
            event: Input::Down(KEY),
        },
        t0 + ms(11),
        |e| {
            applied.push(e);
            Ok(())
        },
    );
    assert!(out.is_empty() && applied.is_empty());
    assert_eq!(target.active_id(), Some(id2));
}

#[test]
fn request_while_another_lease_active_is_denied_busy() {
    let t0 = Instant::now();
    let mut target = target();
    let (id, _) = granted(&target.request(1, t0));
    for conn in [1, 2] {
        let out = target.request(conn, t0 + ms(5));
        assert_eq!(
            only_msg(&out),
            Message::LeaseDenied {
                why: DenyReason::Busy
            }
        );
        assert!(out.frames().next().is_none());
    }
    assert_eq!(target.active_id(), Some(id));
    // Tuts yang belum terlepas juga menolak (Busy) sampai dilepas.
    let mut failing = true;
    target.on_frame(
        Frame::Input {
            id,
            seq: 0,
            event: Input::Down(KEY),
        },
        t0,
        ok,
    );
    let out = target.end(EndReason::Locked, |_| {
        if failing {
            failing = false;
            Err(io::Error::other("x"))
        } else {
            Ok(())
        }
    });
    assert!(out
        .events
        .contains(&LeaseEvent::ReleaseFailed(io::ErrorKind::Other)));
    assert!(out.msgs().next().is_none());
    assert_eq!(
        only_msg(&target.request(1, t0 + ms(6))),
        Message::LeaseDenied {
            why: DenyReason::Busy
        }
    );
    let out = target.retry_releases(ok).unwrap();
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Locked
        }
    );
    assert!(target.request(1, t0 + ms(7)).frames().count() == 2);
}

#[test]
fn stale_ids_and_wrong_connection_close() {
    let t0 = Instant::now();
    let mut target = target();
    let (id, _) = granted(&target.request(3, t0));
    assert!(target.end_conn(4, EndReason::Error, ok).is_empty());
    assert_eq!(target.active_id(), Some(id));
    let out = target.on_frame(Frame::End { id: [0xee; 16] }, t0, ok);
    assert!(out.is_empty());
    assert_eq!(target.active_id(), Some(id));
    let out = target.end_conn(3, EndReason::Error, ok);
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Error
        }
    );
}

#[test]
fn connection_loss_releases_held_keys_and_reports_error() {
    let t0 = Instant::now();
    let mut target = target();
    let (id, _) = granted(&target.request(3, t0));
    let mut applied = Vec::new();
    let mut apply = |e: Input| {
        applied.push(e);
        Ok(())
    };
    target.on_frame(
        Frame::Input {
            id,
            seq: 0,
            event: Input::Down(KEY),
        },
        t0,
        &mut apply,
    );
    let out = target.end_conn(3, EndReason::Error, &mut apply);
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id,
            why: EndReason::Error
        }
    );
    assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY)]);
    assert!(!target.has_pending_releases());
}

// ---------------------------------------------------------------- pengendali

fn start_active(c: &mut ControllerLease, t0: Instant) -> SessionId {
    assert_eq!(
        only_msg(&c.request(t0, FOCUS)),
        Message::LeaseRequest { purpose: FOCUS }
    );
    let id = [5; 16];
    let out = c.on_frame(Frame::Grant { id }, t0 + ms(10));
    assert_eq!(out.events, [LeaseEvent::Granted { id }]);
    id
}

#[test]
fn controller_responds_at_once_when_challenge_arrives_after_heartbeat() {
    // Rute sarat: RTT (300 ms) > heartbeat (200 ms) -> siklus = RTT, bukan RTT + heartbeat.
    let t0 = Instant::now();
    let mut c = controller();
    let id = start_active(&mut c, t0);
    let mut now = t0 + ms(10);
    for round in 0..5u8 {
        now += ms(300);
        c.on_frame(
            Frame::Challenge {
                id,
                nonce: [round; 16],
            },
            now,
        );
        assert_eq!(c.next_deadline(), Some(now), "round {round}");
        assert_eq!(
            c.tick(now).frames().copied().collect::<Vec<_>>(),
            [Frame::Response {
                id,
                nonce: [round; 16]
            }]
        );
    }
    assert!(c.is_active());
}

#[test]
fn controller_schedules_response_at_heartbeat_and_sequences_input() {
    let t0 = Instant::now();
    let mut c = controller();
    let id = start_active(&mut c, t0);
    let g = t0 + ms(10);
    assert_eq!(c.next_deadline(), Some(g + ms(750)));
    // Response pertama segera.
    let out = c.on_frame(Frame::Challenge { id, nonce: [8; 16] }, g + ms(100));
    assert!(out.is_empty());
    assert_eq!(c.next_deadline(), Some(g + ms(100)));
    assert_eq!(
        c.tick(g + ms(100)).frames().copied().collect::<Vec<_>>(),
        [Frame::Response { id, nonce: [8; 16] }]
    );
    // Berikutnya paling cepat heartbeat (200 ms) setelah Response terakhir (g+100).
    let out = c.on_frame(Frame::Challenge { id, nonce: [9; 16] }, g + ms(150));
    assert!(out.is_empty());
    assert_eq!(c.next_deadline(), Some(g + ms(300)));
    assert!(c.tick(g + ms(299)).is_empty());
    let out = c.tick(g + ms(300));
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::Response { id, nonce: [9; 16] }]
    );
    // Tenggat Challenge berikutnya dihitung dari waktu Response (g+300).
    assert_eq!(c.next_deadline(), Some(g + ms(300) + ms(750)));
    assert_eq!(
        c.input_frame(Input::Down(KEY)),
        Some(Frame::Input {
            id,
            seq: 0,
            event: Input::Down(KEY)
        })
    );
    assert!(matches!(
        c.input_frame(Input::Up(KEY)),
        Some(Frame::Input { seq: 1, .. })
    ));
    // End dari pengendali.
    let out = c.end(g + ms(400));
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::End { id }]
    );
    assert!(!c.is_active() && c.input_frame(Input::Down(KEY)).is_none());
}

#[test]
fn challenge_flood_within_one_heartbeat_yields_one_response_with_last_nonce() {
    let t0 = Instant::now();
    let mut c = controller();
    let id = start_active(&mut c, t0);
    let g = t0 + ms(10);
    c.on_frame(Frame::Challenge { id, nonce: [0; 16] }, g);
    // Response pertama segera.
    assert_eq!(c.tick(g).frames().count(), 1);
    // 10 Challenge dalam satu heartbeat (200 ms): tepat satu Response, nonce terakhir.
    for k in 1..=10u8 {
        let out = c.on_frame(
            Frame::Challenge { id, nonce: [k; 16] },
            g + ms(k as u64 * 15),
        );
        assert!(out.is_empty(), "Challenge {k} tidak boleh langsung dijawab");
    }
    let mut responses = Vec::new();
    let mut now = g;
    while now <= g + ms(399) {
        responses.extend(c.tick(now).frames().copied());
        now += ms(1);
    }
    assert_eq!(
        responses,
        [Frame::Response {
            id,
            nonce: [10; 16]
        }]
    );
    assert!(c.is_active());
}

#[test]
fn late_tick_does_not_shorten_challenge_deadline() {
    let t0 = Instant::now();
    let mut c = controller();
    let id = start_active(&mut c, t0);
    let g = t0 + ms(10);
    c.on_frame(Frame::Challenge { id, nonce: [1; 16] }, g);
    assert_eq!(c.tick(g).frames().count(), 1);
    c.on_frame(Frame::Challenge { id, nonce: [2; 16] }, g + ms(50));
    // Jadwal g+200, tetapi router baru memanggil tick 120 ms terlambat.
    let sent = g + ms(320);
    assert_eq!(
        c.tick(sent).frames().copied().collect::<Vec<_>>(),
        [Frame::Response { id, nonce: [2; 16] }]
    );
    assert_eq!(c.next_deadline(), Some(sent + ms(750)));
    assert!(c.tick(sent + ms(749)).is_empty());
    assert_eq!(
        c.tick(sent + ms(750)).events,
        [LeaseEvent::Expired(ExpireCause::Challenge)]
    );
}

#[test]
fn target_stops_sending_challenge_expires_exactly_on_time() {
    let t0 = Instant::now();
    let mut c = controller();
    let id = start_active(&mut c, t0);
    let g = t0 + ms(10);
    c.on_frame(Frame::Challenge { id, nonce: [1; 16] }, g);
    let out = c.tick(g); // Response pertama segera
    assert_eq!(out.frames().count(), 1);
    let by = g + ms(750);
    assert!(c.tick(by - Duration::from_nanos(1)).is_empty());
    let out = c.tick(by);
    assert_eq!(out.events, [LeaseEvent::Expired(ExpireCause::Challenge)]);
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::End { id }]
    );
    assert!(!c.is_active());
    assert_eq!(c.next_deadline(), None);
}

#[test]
fn grant_without_challenge_expires() {
    let t0 = Instant::now();
    let mut c = controller();
    start_active(&mut c, t0);
    let by = t0 + ms(10) + ms(750);
    assert!(c.tick(by - ms(1)).is_empty());
    let out = c.tick(by);
    assert_eq!(
        out.events,
        [LeaseEvent::Expired(ExpireCause::FirstChallenge)]
    );
}

#[test]
fn grant_never_arrives_expires_then_late_grant_gets_end() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    assert!(c.tick(t0 + ms(499)).is_empty());
    let out = c.tick(t0 + ms(500));
    assert_eq!(out.events, [LeaseEvent::Expired(ExpireCause::Grant)]);
    assert!(!c.is_active() && c.is_pending());
    // Grant terlambat: dijawab End, tidak pernah Granted.
    let id = [8; 16];
    let out = c.on_frame(Frame::Grant { id }, t0 + ms(600));
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::End { id }]
    );
    assert!(out.events.is_empty());
    assert!(!c.is_active() && !c.is_pending());
    // Challenge/LeaseEnded dari tujuan setelahnya diabaikan.
    assert!(c
        .on_frame(Frame::Challenge { id, nonce: [0; 16] }, t0 + ms(601))
        .is_empty());
    assert!(c
        .on_message(
            &Message::LeaseEnded {
                id,
                why: EndReason::Released
            },
            t0 + ms(602)
        )
        .is_empty());
}

#[test]
fn late_grant_detected_even_without_prior_tick() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    let id = [8; 16];
    let out = c.on_frame(Frame::Grant { id }, t0 + ms(500));
    assert!(!out.events.contains(&LeaseEvent::Granted { id }));
    assert!(out
        .events
        .contains(&LeaseEvent::Expired(ExpireCause::Grant)));
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::End { id }]
    );
}

#[test]
fn denied_resolves_pending_and_late_denied_clears_stale() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    let out = c.on_message(
        &Message::LeaseDenied {
            why: DenyReason::Busy,
        },
        t0 + ms(5),
    );
    assert_eq!(
        out.events,
        [LeaseEvent::Denied {
            why: DenyReason::Busy
        }]
    );
    assert!(!c.is_pending());
    // Kedaluwarsa lalu Denied terlambat.
    c.request(t0 + ms(10), FOCUS);
    c.tick(t0 + ms(510));
    assert!(c.is_pending());
    let out = c.on_message(
        &Message::LeaseDenied {
            why: DenyReason::Locked,
        },
        t0 + ms(600),
    );
    assert!(out.events.is_empty());
    assert!(!c.is_pending());
    assert_eq!(c.request(t0 + ms(601), FOCUS).msgs().count(), 1);
}

#[test]
fn reselect_same_peer_is_held_until_old_request_resolves() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    c.tick(t0 + ms(500));
    // Pilih ulang peer sama sebelum yang lama terselesaikan: ditahan.
    let out = c.request(t0 + ms(600), LeasePurpose::Broadcast { monitor: 2 });
    assert_eq!(out.events, [LeaseEvent::Held]);
    assert!(out.send.is_empty());
    // Grant lama tiba: End dahulu, lalu LeaseRequest yang ditahan (urutan terjaga).
    let id = [3; 16];
    let out = c.on_frame(Frame::Grant { id }, t0 + ms(700));
    assert_eq!(
        out.send,
        [
            Outbound::Frame(Frame::End { id }),
            Outbound::Msg(Message::LeaseRequest {
                purpose: LeasePurpose::Broadcast { monitor: 2 }
            })
        ]
    );
    assert!(c.is_pending() && !c.is_active());
    // Permintaan baru punya tenggat grant sendiri dari saat dikirim.
    assert_eq!(c.next_deadline(), Some(t0 + ms(700) + ms(500)));
    let out = c.on_frame(Frame::Grant { id: [4; 16] }, t0 + ms(710));
    assert_eq!(out.events, [LeaseEvent::Granted { id: [4; 16] }]);
}

#[test]
fn canceling_a_queued_request_prevents_a_new_lease_after_a_late_grant() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    c.end(t0 + ms(10));
    assert_eq!(c.request(t0 + ms(20), FOCUS).events, [LeaseEvent::Held]);
    c.cancel_queued();

    let id = [8; 16];
    let out = c.on_frame(Frame::Grant { id }, t0 + ms(30));
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::End { id }]
    );
    assert_eq!(out.msgs().count(), 0);
    assert!(!c.is_pending());
}

#[test]
fn stale_unresolved_for_1500ms_closes_connection() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    c.tick(t0 + ms(500));
    c.request(t0 + ms(900), FOCUS); // ditahan
    assert_eq!(c.next_deadline(), Some(t0 + ms(2000)));
    assert!(c.tick(t0 + ms(1999)).is_empty());
    let out = c.tick(t0 + ms(2000));
    assert_eq!(out.events, [LeaseEvent::CloseConnection]);
    assert!(c.is_closed());
    assert_eq!(c.next_deadline(), None);
    assert_eq!(
        c.request(t0 + ms(2001), FOCUS).events,
        [LeaseEvent::CloseConnection]
    );
}

#[test]
fn request_while_requested_or_active_is_busy_and_abandon_goes_stale() {
    let t0 = Instant::now();
    let mut c = controller();
    c.request(t0, FOCUS);
    assert_eq!(c.request(t0, FOCUS).events, [LeaseEvent::Busy]);
    // Pengendali meninggalkan permintaan: Grant yang datang dijawab End.
    c.end(t0 + ms(100));
    let id = [6; 16];
    let out = c.on_frame(Frame::Grant { id }, t0 + ms(200));
    assert_eq!(
        out.frames().copied().collect::<Vec<_>>(),
        [Frame::End { id }]
    );
    assert!(!c.is_active());
    let id = start_active(&mut c, t0 + ms(300));
    assert_eq!(c.request(t0, FOCUS).events, [LeaseEvent::Busy]);
    // LeaseEnded dari tujuan mengakhiri lease.
    let out = c.on_message(
        &Message::LeaseEnded {
            id,
            why: EndReason::Takeover,
        },
        t0 + ms(400),
    );
    assert_eq!(
        out.events,
        [LeaseEvent::Ended {
            id,
            why: EndReason::Takeover
        }]
    );
    assert!(!c.is_active());
}

// ---------------------------------------------------------------- pasangan

#[test]
fn controller_and_target_pair_up_through_a_full_cycle() {
    let t0 = Instant::now();
    let mut target = target();
    let mut c = controller();
    c.request(t0, FOCUS);
    let out = target.request(1, t0 + ms(1));
    let (lease_id, _) = granted(&out);
    let mut now = t0 + ms(2);
    for f in out.frames() {
        c.on_frame(*f, now);
    }
    assert!(c.is_active());
    let mut applied = Vec::new();
    // Tiga siklus heartbeat penuh tanpa kedaluwarsa di kedua sisi.
    for round in 0..3 {
        now += ms(200);
        for f in c.tick(now).frames() {
            let out = target.on_frame(*f, now, |e| {
                applied.push(e);
                Ok(())
            });
            for f in out.frames() {
                c.on_frame(*f, now);
            }
        }
        assert!(c.is_active(), "round {round}");
        let f = c.input_frame(Input::Down(Control::Key(round))).unwrap();
        target.on_frame(f, now, |e| {
            applied.push(e);
            Ok(())
        });
    }
    assert_eq!(applied.len(), 3);
    // Pengendali mengakhiri: tujuan melepas lalu mengakui Released.
    let end = c.end(now);
    let mut releases = Vec::new();
    let out = target.on_frame(*end.frames().next().unwrap(), now, |e| {
        releases.push(e);
        Ok(())
    });
    assert_eq!(releases.len(), 3);
    assert_eq!(
        only_msg(&out),
        Message::LeaseEnded {
            id: lease_id,
            why: EndReason::Released
        }
    );
    assert!(!c.is_active());
}

#[test]
fn tailscale_timing_interoperates_with_both_fast_and_slow_peers() {
    let safe_slow = (
        LEASE_SLOW_DEFAULT.0,
        LEASE_FAST_DEFAULT.1,
        LEASE_SLOW_DEFAULT.2,
    );

    // Jalankan pengendali dan tujuan berpasangan pada simulasi jam monoton selama 3 detik.
    let run_pair = |ctl_timing, tgt_timing, rtt_ms: u64| -> Vec<LeaseEvent> {
        let mut now = Instant::now();
        let mut c = ControllerLease::new(ctl_timing).unwrap();
        let mut t = TargetLease::with_rng(tgt_timing, counter_rng()).unwrap();
        let mut events = Vec::new();
        let mut wire_to_ctl: Vec<(Instant, Outbound)> = Vec::new();
        let mut wire_to_tgt: Vec<(Instant, Outbound)> = Vec::new();
        let one_way = ms(rtt_ms / 2);

        let out = c.request(now, FOCUS);
        assert!(out
            .msgs()
            .any(|m| matches!(m, Message::LeaseRequest { .. })));
        let grant_out = t.request(1, now + one_way);
        for o in grant_out.send {
            wire_to_ctl.push((now + ms(rtt_ms), o));
        }
        let end = now + ms(3000);
        while now < end {
            now += ms(10);
            let mut due_ctl = Vec::new();
            wire_to_ctl.retain(|(at, o)| {
                if *at <= now {
                    due_ctl.push(o.clone());
                    false
                } else {
                    true
                }
            });
            for o in due_ctl {
                let out = match o {
                    Outbound::Frame(f) => c.on_frame(f, now),
                    Outbound::Msg(m) => c.on_message(&m, now),
                };
                events.extend(out.events);
                for s in out.send {
                    wire_to_tgt.push((now + one_way, s));
                }
            }
            let out = c.tick(now);
            events.extend(out.events);
            for s in out.send {
                wire_to_tgt.push((now + one_way, s));
            }

            let mut due_tgt = Vec::new();
            wire_to_tgt.retain(|(at, o)| {
                if *at <= now {
                    due_tgt.push(o.clone());
                    false
                } else {
                    true
                }
            });
            for o in due_tgt {
                if let Outbound::Frame(f) = o {
                    let out = t.on_frame(f, now, ok);
                    events.extend(out.events);
                    for s in out.send {
                        wire_to_ctl.push((now + one_way, s));
                    }
                }
            }
            let out = t.tick(now, ok);
            events.extend(out.events);
            for s in out.send {
                wire_to_ctl.push((now + one_way, s));
            }
        }
        events
    };

    // 1. Pengendali lama Slow (heartbeat 400 ms) vs tujuan lama Fast (750 ms) memang kedaluwarsa.
    let legacy_mismatch = run_pair(LEASE_SLOW_DEFAULT, LEASE_FAST_DEFAULT, 20);
    assert!(legacy_mismatch.iter().any(|e| matches!(
        e,
        LeaseEvent::Ended {
            why: EndReason::Expired,
            ..
        }
    )));

    // 2. Pengendali baru (1500 ms / 200 ms) vs tujuan lama Fast (750 ms): tetap hidup tanpa kedaluwarsa.
    let new_ctl_old_fast_tgt = run_pair(safe_slow, LEASE_FAST_DEFAULT, 20);
    assert!(!new_ctl_old_fast_tgt
        .iter()
        .any(|e| matches!(e, LeaseEvent::Ended { .. } | LeaseEvent::Expired(_))));

    // 3. Pengendali lama Slow (400 ms) vs tujuan baru Tailscale (1500 ms / 200 ms): tetap hidup.
    let old_slow_ctl_new_tgt = run_pair(LEASE_SLOW_DEFAULT, safe_slow, 20);
    assert!(!old_slow_ctl_new_tgt
        .iter()
        .any(|e| matches!(e, LeaseEvent::Ended { .. } | LeaseEvent::Expired(_))));
}
