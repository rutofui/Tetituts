//! Receiver decisions, verification, conflict resolution and publication.

use super::{
    answer, done_from, notice, rejection_state, transfer_done_bounded, Arc, AtomicBool, BTreeMap,
    CancelReason, CleanupReason, Effect, EntryAction, EntryOutcome, EntryResult, Instant, Message,
    OfferId, PartialTransfer, Phase, PublishAction, PublishOutcome, Purpose, RejectReason, Role,
    RouteClass, SetupError, TerminalRecord, TransferMgr, TransferState, CONFLICT_TIMEOUT,
};

fn final_outcome(outcome: PublishOutcome) -> Option<EntryOutcome> {
    match outcome {
        PublishOutcome::Published { renamed } => Some(EntryOutcome::Published { renamed }),
        PublishOutcome::Skipped => Some(EntryOutcome::Skipped),
        PublishOutcome::Failed => Some(EntryOutcome::Failed),
        PublishOutcome::Conflict => None,
    }
}

fn entry_results(
    tops: &[(u32, String)],
    outcomes: &BTreeMap<u32, EntryOutcome>,
) -> Vec<EntryResult> {
    // Match the index order of TransferDone, including implicit directories.
    let mut results: Vec<_> = tops
        .iter()
        .filter_map(|(idx, name)| {
            outcomes.get(idx).map(|outcome| {
                (
                    *idx,
                    EntryResult {
                        entry: name.clone(),
                        outcome: outcome.into(),
                    },
                )
            })
        })
        .collect();
    results.sort_unstable_by_key(|(idx, _)| *idx);
    results.into_iter().map(|(_, result)| result).collect()
}

impl TransferMgr {
    /// Progress from the local staging worker for the current accepted offer.
    pub(crate) fn receiver_preparing(
        &mut self,
        now: Instant,
        offer: OfferId,
        attempt: u64,
        prepared: u32,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get_mut(&offer) else {
            return out;
        };
        if x.role != Role::In
            || x.phase != Phase::Preparing
            || x.flags.attempt != attempt
            || x.setup.is_none()
        {
            return out;
        }
        if x.deadline.is_some_and(|deadline| now >= deadline) {
            return self.tick(now);
        }
        if x.prepare_destination(now, prepared, &mut out) {
            self.emit(now, offer, false, &mut out);
        }
        out
    }

    /// `EngineCommand::AnswerTransfer` untuk tawaran masuk yang menunggu pengguna.
    pub fn answer(&mut self, now: Instant, offer: OfferId, accept: bool) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::AwaitUser {
            return out;
        }
        // The button may be pressed after the deadline but before the next tick.
        if x.deadline.is_some_and(|deadline| now >= deadline) {
            return self.tick(now);
        }
        if !accept {
            self.decline_in(now, offer, RejectReason::Declined, &mut out);
        } else if !self.offer_allowed(offer) {
            self.decline_in(now, offer, RejectReason::NoPermission, &mut out);
        } else if !self.has_slot((x.purpose == Purpose::Clipboard).then_some(offer)) {
            self.decline_in(now, offer, RejectReason::Busy, &mut out);
        } else {
            self.accept_in(now, offer, &mut out);
        }
        out
    }

    /// `EngineCommand::ResolveTransfer`: nama entri tingkat atas -> indeks.
    /// `Rename` -> `PublishAction::Rename`, `Skip` -> `Skip`, `Retry` -> `Keep`.
    /// Hanya entri berstatus konflik; nama tak dikenal/bukan konflik diabaikan.
    /// Nama `Rename` divalidasi dengan `transfer_storage::validate_publish_name`;
    /// yang tak sah diabaikan dengan `Notice` ("invalid_name") dan entrinya tetap
    /// `Conflict`. Bila tidak ada pilihan sah, hanya `Notice` (tanpa `Publish`).
    pub fn resolve(
        &mut self,
        now: Instant,
        offer: OfferId,
        actions: Vec<(String, EntryAction)>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Conflict {
            return out;
        }
        if x.deadline.is_some_and(|d| now >= d) {
            self.expire_conflict(now, offer, &mut out);
            return out;
        }
        let mut chosen: Vec<(u32, PublishAction)> = Vec::new();
        let mut invalid: Vec<String> = Vec::new();
        let mut pending: std::collections::HashMap<_, _> = x
            .conflicts
            .iter()
            .filter_map(|&idx| x.name_of(idx).map(|name| (name, idx)))
            .collect();
        for (name, action) in actions {
            let Some(&idx) = pending.get(name.as_str()) else {
                continue;
            };
            let a = match action {
                EntryAction::Rename(n) => {
                    if crate::transfer_storage::validate_publish_name(&n).is_err() {
                        invalid.push(name);
                        continue;
                    }
                    PublishAction::Rename(n)
                }
                EntryAction::Skip => PublishAction::Skip,
                EntryAction::Retry => PublishAction::Keep,
            };
            pending.remove(name.as_str());
            chosen.push((idx, a));
        }
        for n in invalid {
            out.push(notice(
                "invalid_name",
                &format!("Choose another name for {n}. Its new name is invalid."),
            ));
        }
        if chosen.is_empty() {
            return out;
        }
        self.begin_publish(now, offer, chosen, &mut out);
        out
    }

    pub(super) fn expire_conflict(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: "conflict_timeout".into(),
            },
            CleanupReason::Expired,
            Some(CancelReason::Timeout),
            None,
            out,
        );
    }

    /// `Receiver::publish_entries` mengembalikan `Err` sebagai panggilan (bukan
    /// hasil per entri): WS-31 memanggil ini. Hanya `Role::In` fase `Publishing`:
    /// `Failed{why}` + `TransferCancel` ke peer + `Cleanup`; slot dilepas.
    pub fn publish_failed(&mut self, now: Instant, offer: OfferId, why: String) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Publishing {
            return out;
        }
        self.end(
            now,
            offer,
            TransferState::Failed { why },
            CleanupReason::Failed,
            Some(CancelReason::Error),
            None,
            &mut out,
        );
        out
    }

    /// Penerima siap (`Receiver::begin` atau staging dipertahankan): `position`
    /// = `Receiver::position()` dipetakan ke `(file_index, offset)` dan diisi
    /// APA ADANYA ke `TransferAnswer.resume` (`None` = semua byte sudah ada).
    /// `attempt` = `flags.attempt` milik `Effect::StartReceive` yang memulai
    /// persiapan ini; generasi lain (basi) diabaikan tanpa mengubah state.
    pub fn receiver_ready(
        &mut self,
        now: Instant,
        offer: OfferId,
        attempt: u64,
        position: Result<Option<(u32, u64)>, SetupError>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Preparing || x.flags.attempt != attempt {
            return out;
        }
        if x.deadline.is_some_and(|deadline| now >= deadline) {
            return self.tick(now);
        }
        let peer = x.peer;
        match position {
            Err(e) => {
                let (why, text) = match e {
                    SetupError::NoSpace => (RejectReason::NoSpace, "no_space".to_owned()),
                    SetupError::Failed(s) => (RejectReason::Unsupported, s),
                };
                out.push(Effect::Send {
                    peer,
                    msg: answer(offer, false, None, Some(why)),
                });
                self.end(
                    now,
                    offer,
                    TransferState::Failed { why: text },
                    CleanupReason::Failed,
                    None,
                    None,
                    &mut out,
                );
            }
            Ok(pos) => {
                if !self.offer_allowed(offer) {
                    out.push(Effect::Send {
                        peer,
                        msg: answer(offer, false, None, Some(RejectReason::NoPermission)),
                    });
                    self.revoke_quiet(now, offer, &mut out);
                    return out;
                }
                let x = self.xfers.get_mut(&offer).expect("ada");
                x.done = done_from(&x.entries, x.total, pos).unwrap_or(0);
                x.setup = None;
                x.phase = Phase::Accepted;
                x.deadline = x.clipboard_deadline(now);
                out.push(Effect::Send {
                    peer,
                    msg: answer(offer, true, pos, None),
                });
                self.emit(now, offer, true, &mut out);
            }
        }
        out
    }

    /// Seluruh isi terverifikasi di staging (penerima). Mengirim
    /// `TransferVerified`, memeriksa izin, lalu `Effect::Publish` semua entri.
    /// `attempt` = `flags.attempt` Effect `StartReceive` pelapor; basi diabaikan.
    pub fn receive_complete(&mut self, now: Instant, offer: OfferId, attempt: u64) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get_mut(&offer) else {
            return out;
        };
        if x.role != Role::In
            || x.flags.attempt != attempt
            || !matches!(x.phase, Phase::Accepted | Phase::Running)
        {
            return out;
        }
        x.done = x.total;
        x.phase = Phase::Verified;
        x.deadline = x.clipboard_deadline(now);
        let peer = x.peer;
        out.push(Effect::Send {
            peer,
            msg: Message::TransferVerified { offer },
        });
        self.emit(now, offer, true, &mut out);
        let all: Vec<(u32, PublishAction)> = self
            .xfers
            .get(&offer)
            .map(|x| {
                x.top
                    .iter()
                    .map(|(i, _)| (*i, PublishAction::Keep))
                    .collect()
            })
            .unwrap_or_default();
        self.begin_publish(now, offer, all, &mut out);
        out
    }

    /// Cancellation or an I/O error can race the worker after its first atomic
    /// move. Only that attempt's receiver can complete the local result summary,
    /// even if a different transfer has since reused this offer ID.
    pub(crate) fn interrupted_publication(
        &mut self,
        offer: OfferId,
        cancel: &Arc<AtomicBool>,
        tops: Vec<(u32, String)>,
        completed: Vec<(u32, PublishOutcome)>,
    ) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        if x.role != Role::In
            || x.purpose == Purpose::Clipboard
            || !Arc::ptr_eq(cancel, &x.flags.cancel)
            || !matches!(x.phase, Phase::Publishing | Phase::Terminal)
            || matches!(x.terminal, Some(TransferState::Done { .. }))
        {
            return;
        }
        let outcomes = completed
            .into_iter()
            .filter_map(|(idx, o)| final_outcome(o).map(|o| (idx, o)))
            .collect();
        let entries = entry_results(&tops, &outcomes);
        if !entries.is_empty() {
            x.partial = Some(PartialTransfer {
                total: tops.len(),
                entries,
                unfinished: super::unfinished_names(tops, &outcomes),
            });
        }
    }

    /// Hasil `Effect::Publish`.
    pub fn publish_finished(
        &mut self,
        now: Instant,
        offer: OfferId,
        results: Vec<(u32, PublishOutcome)>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get_mut(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Publishing {
            return out;
        }
        for (idx, res) in results {
            if x.name_of(idx).is_none() || x.outcomes.contains_key(&idx) {
                continue;
            }
            if let Some(outcome) = final_outcome(res) {
                x.conflicts.remove(&idx);
                x.outcomes.insert(idx, outcome);
            } else {
                x.conflicts.insert(idx);
            }
        }
        // Entri tanpa hasil dan tanpa konflik dianggap gagal (tidak menggantung).
        for (idx, _) in &x.top {
            if !x.conflicts.contains(idx) {
                x.outcomes.entry(*idx).or_insert(EntryOutcome::Failed);
            }
        }
        if !x.conflicts.is_empty() {
            x.phase = Phase::Conflict;
            let deadline = *x.conflict_deadline.get_or_insert(now + CONFLICT_TIMEOUT);
            x.deadline = Some(deadline);
            if x.purpose != Purpose::Clipboard && !x.outcomes.is_empty() {
                x.partial = Some(PartialTransfer {
                    total: x.top.len(),
                    entries: entry_results(&x.top, &x.outcomes),
                    unfinished: Vec::new(),
                });
            }
            if now >= deadline {
                self.expire_conflict(now, offer, &mut out);
                return out;
            }
            self.emit(now, offer, true, &mut out);
            return out;
        }
        self.finish_done(now, offer, &mut out);
        out
    }

    pub(super) fn decline_in(
        &mut self,
        now: Instant,
        offer: OfferId,
        why: RejectReason,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let peer = x.peer;
        out.push(Effect::Send {
            peer,
            msg: answer(offer, false, None, Some(why)),
        });
        let term = rejection_state(why);
        self.terminals.insert(
            (peer, offer),
            super::RetainedReply {
                purpose: x.purpose,
                record: TerminalRecord::Rejected(why),
                at: now,
            },
        );
        self.end(now, offer, term, CleanupReason::Cancelled, None, None, out);
    }

    pub(super) fn accept_in(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        if x.purpose == Purpose::Clipboard {
            x.phase = Phase::Preparing;
            x.deadline = x.clipboard_deadline(now);
        } else {
            x.prepare_destination(now, 0, out);
        }
        out.push(Effect::StartReceive {
            offer,
            peer: x.peer,
            entries: x.entries.clone(),
            hashes: x.hashes.clone(),
            resume: false,
            flags: x.flags.clone(),
            route: self
                .peers
                .get(&x.peer)
                .map_or(RouteClass::Slow, |e| e.route),
        });
        self.emit(now, offer, true, out);
    }

    fn begin_publish(
        &mut self,
        now: Instant,
        offer: OfferId,
        actions: Vec<(u32, PublishAction)>,
        out: &mut Vec<Effect>,
    ) {
        if !self.offer_allowed(offer) {
            self.revoke(now, offer, out);
            return;
        }
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Publishing;
        x.deadline = x.clipboard_deadline(now);
        out.push(Effect::Publish {
            offer,
            peer: x.peer,
            actions,
        });
        self.emit(now, offer, true, out);
    }

    fn finish_done(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let peer = x.peer;
        let wire: Vec<(u32, EntryOutcome)> =
            x.outcomes.iter().map(|(i, o)| (*i, o.clone())).collect();
        let results = entry_results(&x.top, &x.outcomes);
        let msg = transfer_done_bounded(offer, wire);
        self.terminals.insert(
            (peer, offer),
            super::RetainedReply {
                purpose: x.purpose,
                record: TerminalRecord::Done(msg.clone()),
                at: now,
            },
        );
        out.push(Effect::Send { peer, msg });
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
