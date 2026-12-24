//! Mixed traffic through one pair of live engines. Both devices take turns
//! driving the pointer, sending a file and publishing a new clipboard copy.
use super::*;
use std::fs;
use tetituts::engine::api::TransferState;
use tetituts::ports::ClipContent;
use tetituts::proto::{OfferId, MAX_CLIP_TEXT_BYTES};

fn paired() -> Mesh {
    let a = TestPeer::start(opts("a", SHARED).sharing());
    let b = TestPeer::start(opts("b", SHARED).sharing());
    let perms = Perms {
        files_send: true,
        files_receive: true,
        clip_read: true,
        clip_write: true,
        ..control()
    };
    let relay = link(&a, &b, perms, perms);
    apply_row(&a, &[(a.id, 0), (b.id, W)], &[&a, &b]);
    let pair = Mesh {
        p: vec![a, b],
        links: vec![(A, B, relay)],
    };
    pair.settle_on_a();
    pair
}

fn send(from: &TestPeer, to: &TestPeer, path: PathBuf) -> OfferId {
    let Reply::Offer { offer } = from.call_ok(Cmd::SendFiles {
        peer: to.id,
        paths: vec![path],
    }) else {
        panic!("expected a file offer");
    };
    let received = to.expect_sharing("review available", |s| {
        s.transfer(offer).is_some_and(|t| t.review.is_some())
    });
    let incoming = received.transfer(offer).unwrap();
    assert_eq!(incoming.counterparty, Some(from.id));
    assert!(!incoming.relay);
    to.call_ok(Cmd::AnswerTransfer {
        offer,
        accept: true,
        token: incoming.review.as_ref().unwrap().token.clone(),
    });
    offer
}

fn exercise(rounds: usize) {
    let pair = paired();
    let started = Instant::now();
    let mut slowest = Duration::ZERO;
    let relay = &pair.links[0].2;
    let session = pair.p[B].peer_view(pair.p[A].id).unwrap().session;
    assert!(session.is_some());
    for turn in 0..rounds {
        let h = turn % 2;
        let (holder, follower) = (&pair.p[h], &pair.p[1 - h]);
        holder.sink.take_inputs();
        let name = format!("café-文-{turn}.bin");
        let path = follower.dir.path().join(&name);
        let data = vec![(turn % 251) as u8; 1024 * 1024];
        fs::write(&path, &data).unwrap();
        // B always opens the data socket, including when receiving. Exercise
        // both directions with one transient refusal while input stays live.
        if matches!(turn % 60, 2 | 51) {
            relay.refuse_next();
        }
        let offer = send(follower, holder, path);
        let mut text = format!("salinan {turn} · 文 🍋");
        if turn % 12 < 2 {
            text.push_str(&"x".repeat(MAX_CLIP_TEXT_BYTES - text.len()));
        }
        follower.clipboard.external_set_text(&text);
        let sequence = [key(5), key_up(5)].repeat(10);
        for &input in &sequence {
            type_on(follower, input);
        }
        assert!(poll_until(WAIT, || got(&holder.sink).len() >= sequence.len()));
        assert_eq!(got(&holder.sink), sequence, "input on turn {turn}");
        let expected = ClipContent::Text(text);
        assert!(
            poll_until(WAIT, || holder.clipboard.content() == expected),
            "clipboard on turn {turn}"
        );
        for (p, other) in [(holder, follower), (follower, holder)] {
            let done = p
                .wait_sharing(
                    |s| {
                        s.transfer(offer)
                            .is_some_and(|t| matches!(t.state, TransferState::Done { .. }))
                    },
                    WAIT,
                )
                .unwrap_or_else(|| {
                    for peer in &pair.p {
                        let phases: Vec<_> = peer
                            .transfer_history(offer)
                            .into_iter()
                            .map(|t| (t.state, t.done))
                            .collect();
                        eprintln!("{} on turn {turn}: {phases:?}", peer.name);
                    }
                    panic!("file was not published on turn {turn}: {}", pair.describe())
                });
            let receipt = done.transfer(offer).unwrap();
            assert_eq!(receipt.counterparty, Some(other.id));
            assert_eq!(receipt.peer, other.id);
            assert!(!receipt.relay);
            if p.id == holder.id {
                let dir = receipt.saved_dir.as_ref().unwrap();
                assert!(
                    fs::read(dir.join(&name)).unwrap() == data,
                    "file on turn {turn}"
                );
                assert!(fs::read_dir(dir).unwrap().all(|e| {
                    !e.unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".tetituts-")
                }));
            }
        }
        if turn % 6 < 2 {
            let (edge, delta) = if h == A { (W - 1, 30) } else { (0, -30) };
            push_own_mouse_over_edge(holder, edge, delta);
        } else {
            let held = [Control::Key(0xe1), Control::Button(1)];
            for control in held {
                type_on(follower, Input::Down(control));
            }
            assert!(wait_got(&holder.sink, Input::Down(held[1])));
            let now = Instant::now();
            if turn % 6 < 4 {
                follower
                    .source
                    .emit(Captured::Chord(ChordAction::ReturnLocal));
            } else {
                follower.call_ok(Cmd::Focus(FocusTarget::Local));
            }
            assert!(
                poll_until(TWO_SECONDS, || visible(follower)
                    && held
                        .iter()
                        .all(|c| got(&holder.sink).contains(&Input::Up(*c)))),
                "release on turn {turn}: {}",
                pair.describe()
            );
            slowest = slowest.max(now.elapsed());
            for control in held {
                type_on(follower, Input::Up(control));
            }
        }
        pair.expect_holder(1 - h);
        assert_eq!(pair.p[B].peer_view(pair.p[A].id).unwrap().session, session);
        pair.clean();
    }
    eprintln!(
        "{rounds} handoffs, files and copies in {:?}, slowest recovery {slowest:?}",
        started.elapsed()
    );
}

#[test]
fn shared_handoffs_during_file_and_clipboard_traffic() {
    exercise(6);
}

#[test]
#[ignore = "sustained loopback run with 240 MiB of published files"]
fn sustained_shared_traffic() {
    exercise(240);
}
