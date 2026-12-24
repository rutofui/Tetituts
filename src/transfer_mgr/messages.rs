//! Dispatch incoming control messages and apply replies on the appropriate leg.

use super::{
    answer, done_from, rejection_state, CancelReason, CleanupReason, DeviceId, Effect,
    EntryOutcome, EntryResult, Instant, Message, OfferId, Phase, Purpose, ReceivedOffer,
    RejectReason, Role, RouteClass, TransferMgr, TransferState,
};

fn cancel_text(why: CancelReason) -> &'static str {
    match why {
        CancelReason::User => "peer_cancelled",
        CancelReason::PeerGone => "peer_gone",
        CancelReason::Revoked => "peer_revoked",
        CancelReason::Timeout => "peer_timeout",
        CancelReason::VerifyFailed => "verify_failed",
        CancelReason::Error => "peer_error",
        CancelReason::NoSpace => "no_space",
        CancelReason::SourceChanged => "source_changed",
    }
}

impl TransferMgr {
    /// Pesan kendali dari `peer` (hanya `Transfer*` ditangani; lainnya diabaikan).
    pub fn on_message(&mut self, now: Instant, peer: DeviceId, msg: &Message) -> Vec<Effect> {
        if let Some(incoming) = ReceivedOffer::from_message(peer, msg) {
            return self.on_offer(now, &incoming, false);
        }
        // A reply and the timer may be ready on the same actor turn. Do not
        // let a late reply advance the phase and clear an expired deadline.
        if let Message::TransferPreparing { offer, .. }
        | Message::TransferAnswer { offer, .. }
        | Message::TransferVerified { offer }
        | Message::TransferDone { offer, .. } = msg
        {
            if self.xfers.get(offer).is_some_and(|x| {
                x.role != Role::In
                    && x.peer2.unwrap_or(x.peer) == peer
                    && x.deadline.is_some_and(|deadline| now >= deadline)
            }) {
                return self.tick(now);
            }
        }
        let mut out = Vec::new();
        match msg {
            Message::TransferPreparing { offer, prepared } => {
                let Some(x) = self.xfers.get_mut(offer) else {
                    return out;
                };
                if x.role == Role::In
                    || x.peer2.unwrap_or(x.peer) != peer
                    || !matches!(x.phase, Phase::Offered | Phase::Preparing)
                {
                    return out;
                }
                let first = x.phase == Phase::Offered;
                if x.prepare_destination(now, *prepared, &mut out) {
                    self.emit(now, *offer, first, &mut out);
                }
            }
            Message::TransferAnswer {
                offer,
                accept,
                resume,
                why,
            } => self.on_answer(now, peer, *offer, *accept, *resume, *why, msg, &mut out),
            Message::TransferCancel { offer, why } => {
                self.on_peer_cancel(now, peer, *offer, *why, &mut out)
            }
            Message::TransferVerified { offer } => {
                self.on_verified(now, peer, *offer, msg, &mut out)
            }
            Message::TransferDone { offer, entries } => {
                self.on_done(now, peer, *offer, entries, msg, &mut out)
            }
            _ => {}
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn on_answer(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        accept: bool,
        resume: Option<(u32, u64)>,
        why: Option<RejectReason>,
        raw: &Message,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let (role, from_ok) = match x.role {
            Role::Out => (Role::Out, x.peer == peer),
            Role::Relay => (Role::Relay, x.peer2 == Some(peer)),
            Role::In => return,
        };
        if !from_ok || !matches!(x.phase, Phase::Offered | Phase::Preparing) {
            return;
        }
        let first = x.peer;
        if !accept {
            let term = rejection_state(why.unwrap_or(RejectReason::Declined));
            if role == Role::Relay {
                out.push(Effect::Send {
                    peer: first,
                    msg: raw.clone(),
                });
            }
            self.end(now, offer, term, CleanupReason::Cancelled, None, None, out);
            return;
        }
        if !self.offer_allowed(offer) {
            if role == Role::Relay {
                out.push(Effect::Send {
                    peer: first,
                    msg: answer(offer, false, None, Some(RejectReason::NoPermission)),
                });
                self.revoke_quiet(now, offer, out);
                return;
            }
            self.revoke(now, offer, out);
            return;
        }
        let Some(done) = done_from(&x.entries, x.total, resume) else {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "bad_resume".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::Error),
                None,
                out,
            );
            return;
        };
        let x = self.xfers.get_mut(&offer).expect("ada");
        x.done = done;
        x.setup = None;
        x.data_accepted = true;
        x.phase = Phase::Accepted;
        x.deadline = x.clipboard_deadline(now);
        let flags = x.flags.clone();
        match role {
            Role::Out => {
                let route = self.peers.get(&peer).map_or(RouteClass::Slow, |e| e.route);
                out.push(Effect::StartSend {
                    offer,
                    peer,
                    resume,
                    flags,
                    route,
                });
            }
            _ => {
                let rt = |d: DeviceId| self.peers.get(&d).map_or(RouteClass::Slow, |e| e.route);
                out.push(Effect::Send {
                    peer: first,
                    msg: raw.clone(),
                });
                out.push(Effect::StartRelay {
                    offer,
                    from: first,
                    to: peer,
                    resume,
                    flags,
                    route_from: rt(first),
                    route_to: rt(peer),
                });
            }
        }
        self.emit(now, offer, true, out);
    }

    fn on_peer_cancel(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        why: CancelReason,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        if x.is_terminal() || !x.involves(peer) {
            return;
        }
        // A relay receives from its first peer and sends to its second.
        // Accept a specific explanation only from the endpoint it describes.
        let from_source = x.role == Role::In || (x.role == Role::Relay && peer == x.peer);
        let why = match why {
            CancelReason::NoSpace if from_source => CancelReason::Error,
            CancelReason::SourceChanged if !from_source => CancelReason::Error,
            _ => why,
        };
        // The first offer timer to fire decides the result on both legs.
        let unanswered =
            why == CancelReason::Timeout && matches!(x.phase, Phase::AwaitUser | Phase::Offered);
        let term = if unanswered {
            TransferState::Failed {
                why: "no_answer".into(),
            }
        } else if why == CancelReason::Timeout && x.phase == Phase::Preparing && x.setup.is_some() {
            TransferState::Failed {
                why: "setup_timeout".into(),
            }
        } else if why == CancelReason::User {
            TransferState::Cancelled
        } else {
            TransferState::Failed {
                why: cancel_text(why).into(),
            }
        };
        let relay_forward = x.role == Role::Relay;
        // Relay meneruskan alasan asli ke kaki lain; selain itu tidak ada pesan.
        self.end(
            now,
            offer,
            term,
            if unanswered {
                CleanupReason::Expired
            } else {
                CleanupReason::Cancelled
            },
            (relay_forward || unanswered).then_some(why),
            Some(peer),
            out,
        );
    }

    fn on_verified(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        raw: &Message,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        let live = x.data_accepted
            && matches!(
                x.phase,
                Phase::Offered | Phase::Accepted | Phase::Running | Phase::Suspended
            );
        match x.role {
            Role::Out if x.peer == peer && live => {}
            Role::Relay if x.peer2 == Some(peer) && live => {
                out.push(Effect::Send {
                    peer: x.peer,
                    msg: raw.clone(),
                });
            }
            _ => return,
        }
        x.phase = Phase::Verified;
        x.deadline = x.clipboard_deadline(now);
        x.done = x.total;
        self.emit(now, offer, true, out);
    }

    fn on_done(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        entries: &[(u32, EntryOutcome)],
        raw: &Message,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        // A receiver may have committed a previous attempt before the link failed.
        let resumed = x.role == Role::Out
            && x.data_accepted
            && x.phase == Phase::Offered
            && x.flags.attempt > 1
            && matches!(x.purpose, Purpose::Drop | Purpose::Drag);
        if x.phase != Phase::Verified && !resumed {
            return;
        }
        let sender_ok = match x.role {
            Role::Out => x.peer == peer,
            Role::Relay => x.peer2 == Some(peer),
            Role::In => false,
        };
        if !sender_ok {
            return;
        }
        // A summary must cover every top-level entry exactly once. Indexing
        // names also avoids a full manifest scan for each of up to 10,000 rows.
        let mut names: std::collections::HashMap<_, _> =
            x.top.iter().map(|(idx, name)| (*idx, name)).collect();
        let results: Option<Vec<_>> = entries
            .iter()
            .zip(&x.top)
            .map(|((idx, outcome), (expected, _))| {
                if x.purpose == Purpose::Clipboard
                    && (idx != expected || !matches!(outcome, EntryOutcome::Published { .. }))
                {
                    return None;
                }
                Some(EntryResult {
                    entry: names.remove(idx)?.clone(),
                    outcome: outcome.into(),
                })
            })
            .collect();
        let Some(results) = results.filter(|_| entries.len() == x.top.len()) else {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "verify_failed".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::VerifyFailed),
                None,
                out,
            );
            return;
        };
        if x.role == Role::Relay {
            out.push(Effect::Send {
                peer: x.peer,
                msg: raw.clone(),
            });
        }
        if let Some(x) = self.xfers.get_mut(&offer) {
            x.done = x.total;
        }
        self.end(
            now,
            offer,
            TransferState::Done { entries: results },
            CleanupReason::Completed,
            None,
            None,
            out,
        );
    }
}
