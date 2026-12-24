//! Validation, admission, resume and relay of incoming offers.

use super::{
    answer, label_of, offer_msg, receive_allowed, send_allowed, top_level, BTreeMap, CleanupReason,
    DeviceId, Effect, EntryKindWire, EntryWire, Instant, JobFlags, Message, OfferId, Origin, Phase,
    Purpose, RejectReason, Role, RouteClass, TerminalRecord, TransferMgr, TransferState,
    ValidatedManifest, Xfer, ANSWER_TIMEOUT, MAX_PENDING_PROMPTS, MAX_XFERS_PER_PEER,
};

/// Borrow the wire payload until the offer has passed admission. The authenticated
/// sender is separate from the origin reported in the message.
pub(crate) struct ReceivedOffer<'a> {
    pub peer: DeviceId,
    pub id: OfferId,
    pub origin: &'a Origin,
    pub destination: DeviceId,
    pub purpose: Purpose,
    pub entries: &'a [EntryWire],
    pub hashes: &'a [[u8; 32]],
}

impl<'a> ReceivedOffer<'a> {
    pub(crate) fn from_message(peer: DeviceId, msg: &'a Message) -> Option<Self> {
        let Message::TransferOffer {
            offer,
            origin,
            destination,
            purpose,
            entries,
            hashes,
        } = msg
        else {
            return None;
        };
        Some(Self {
            peer,
            id: *offer,
            origin,
            destination: *destination,
            purpose: *purpose,
            entries,
            hashes,
        })
    }

    pub(crate) fn rejection(&self, why: RejectReason) -> Message {
        answer(self.id, false, None, Some(why))
    }

    fn validate(&self, limit: u64) -> Result<u64, RejectReason> {
        if self.entries.is_empty() {
            return Err(RejectReason::InvalidManifest);
        }
        let manifest = ValidatedManifest::from_wire(self.entries)
            .map_err(|_| RejectReason::InvalidManifest)?;
        let mut files = self
            .entries
            .iter()
            .filter(|e| e.kind == EntryKindWire::File);
        if files.clone().count() != self.hashes.len() {
            return Err(RejectReason::InvalidManifest);
        }
        if files.any(|e| e.size > limit) {
            return Err(RejectReason::Unsupported);
        }
        Ok(manifest.total_file_bytes())
    }
}

impl TransferMgr {
    fn retained_reply(
        &self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
    ) -> Option<&super::RetainedReply> {
        let retain = super::Duration::from_secs(self.limits.suspend_retain_secs);
        self.terminals
            .get(&(peer, offer))
            .filter(|reply| now.saturating_duration_since(reply.at) < retain)
    }

    /// A drag's local folder grant was consumed by its original offer. Only a
    /// live transfer or a retained reply can be handled without a new grant.
    pub(crate) fn known_drag(&self, now: Instant, peer: DeviceId, offer: OfferId) -> bool {
        // History rows can be evicted earlier than the protocol's reply cache.
        self.retained_reply(now, peer, offer)
            .is_some_and(|r| r.purpose == Purpose::Drag)
            || self.xfers.get(&offer).is_some_and(|x| {
                x.role == Role::In
                    && x.peer == peer
                    && x.purpose == Purpose::Drag
                    && !x.is_terminal()
            })
    }

    /// A local approval belongs only to this offer. It skips the prompt, never
    /// the sender, permission, manifest or capacity checks.
    pub(crate) fn on_offer(
        &mut self,
        now: Instant,
        incoming: &ReceivedOffer<'_>,
        preapproved: bool,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let auto_accept = self.auto_accept || preapproved;
        if let Err(why) = self.admit_offer(now, incoming, auto_accept, &mut out) {
            out.push(Effect::Send {
                peer: incoming.peer,
                msg: incoming.rejection(why),
            });
        }
        out
    }

    fn admit_offer(
        &mut self,
        now: Instant,
        incoming: &ReceivedOffer<'_>,
        auto_accept: bool,
        out: &mut Vec<Effect>,
    ) -> Result<(), RejectReason> {
        let ReceivedOffer {
            peer,
            id: offer,
            destination,
            purpose,
            ..
        } = *incoming;
        let sender = self.peers.get(&peer).ok_or(RejectReason::NoPermission)?;
        if incoming.origin.id != peer && !sender.peer_is_controller {
            out.push(Effect::CloseConnection {
                peer,
                why: "transfer_origin_spoofed",
            });
            return Ok(());
        }

        if !receive_allowed(&sender.perms, purpose) {
            return Err(RejectReason::NoPermission);
        }
        // A relay must be able to receive from the first leg and send on the second.
        let mut limit = self.limits.max_file_bytes(sender.route);
        let (role, throttle) = if destination == self.me.id {
            (Role::In, false)
        } else {
            let recipient = self
                .peers
                .get(&destination)
                .filter(|e| e.connected && destination != peer && !sender.peer_is_controller)
                .ok_or(RejectReason::Unsupported)?;
            if !send_allowed(&recipient.perms, purpose) {
                return Err(RejectReason::NoPermission);
            }
            limit = limit.min(self.limits.max_file_bytes(recipient.route));
            (Role::Relay, recipient.lease_active)
        };
        // Replays still require current permission, but do not take another slot.
        if self.handle_known_offer(now, incoming, role, out)? {
            return Ok(());
        }
        let total = incoming.validate(limit)?;
        let needs_prompt = role == Role::In && !auto_accept;
        if !self.has_slot((purpose == Purpose::Clipboard).then_some(offer))
            || (needs_prompt && self.prompt_queue_full())
            || !self.make_room(peer, offer)
        {
            return Err(RejectReason::Busy);
        }

        let top = top_level(incoming.entries);
        let transfer = Xfer {
            seq: self.bump(),
            offer,
            role,
            peer,
            peer2: (role == Role::Relay).then_some(destination),
            destination,
            origin: incoming.origin.clone(),
            purpose,
            phase: if role == Role::Relay {
                Phase::Offered
            } else {
                Phase::AwaitUser
            },
            terminal: None,
            paths: Vec::new(),
            entries: incoming.entries.to_vec(),
            hashes: incoming.hashes.to_vec(),
            label: label_of(&top, |(_, name)| name.clone()),
            top,
            total,
            done: 0,
            flags: JobFlags::new(throttle),
            deadline: Some(now + ANSWER_TIMEOUT),
            conflict_deadline: None,
            setup: None,
            data_accepted: false,
            claimed: [false; 2],
            retries: 0,
            retry_high_water: 0,
            conflicts: Default::default(),
            outcomes: BTreeMap::new(),
            partial: None,
            last_emit: None,
            dirty: false,
            finished_at: None,
        };
        self.xfers.insert(offer, transfer);
        if role == Role::Relay {
            out.push(Effect::Send {
                peer: destination,
                msg: offer_msg(&self.xfers[&offer]),
            });
        } else if auto_accept {
            self.accept_in(now, offer, out);
            return Ok(());
        }
        self.emit(now, offer, true, out);
        Ok(())
    }

    fn prompt_queue_full(&self) -> bool {
        self.xfers
            .values()
            .filter(|x| x.phase == Phase::AwaitUser)
            .take(MAX_PENDING_PROMPTS)
            .count()
            == MAX_PENDING_PROMPTS
    }

    /// Only the final receiver can resume a transfer or replay the terminal answer.
    fn handle_known_offer(
        &mut self,
        now: Instant,
        incoming: &ReceivedOffer<'_>,
        role: Role,
        out: &mut Vec<Effect>,
    ) -> Result<bool, RejectReason> {
        let ReceivedOffer {
            peer, id: offer, ..
        } = *incoming;
        if role == Role::In {
            if let Some(reply) = self.retained_reply(now, peer, offer) {
                if reply.purpose != incoming.purpose {
                    return Err(RejectReason::Declined);
                }
                let msg = match &reply.record {
                    TerminalRecord::Done(msg) => msg.clone(),
                    TerminalRecord::Rejected(why) => answer(offer, false, None, Some(*why)),
                    TerminalRecord::Cancelled(why) => Message::TransferCancel { offer, why: *why },
                };
                out.push(Effect::Send { peer, msg });
                return Ok(true);
            }
        }
        let Some(x) = self.xfers.get(&offer).filter(|x| !x.is_terminal()) else {
            return Ok(false);
        };
        if x.role != role
            || x.peer != peer
            || x.purpose != incoming.purpose
            || x.origin.id != incoming.origin.id
            || x.destination != incoming.destination
        {
            return Err(RejectReason::Declined);
        }
        if role == Role::In {
            if x.deadline.is_some_and(|deadline| now >= deadline) {
                out.extend(self.tick(now));
                return Ok(true);
            }
            match x.phase {
                Phase::Accepted | Phase::Running | Phase::Suspended => {
                    self.resume_in(now, offer, incoming.entries, incoming.hashes, out)
                }
                Phase::Verified | Phase::Publishing | Phase::Conflict => out.push(Effect::Send {
                    peer,
                    msg: Message::TransferVerified { offer },
                }),
                _ => {}
            }
        }
        Ok(true)
    }

    /// Pastikan ada tempat untuk catatan tawaran baru `offer` dari `peer`
    /// (`MAX_XFERS_PER_PEER`): gusur catatan berakhir tertua milik peer itu bila
    /// perlu. `false` = semua catatan peer itu masih aktif.
    fn make_room(&mut self, peer: DeviceId, offer: OfferId) -> bool {
        if self.xfers.contains_key(&offer) {
            return true; // menimpa catatan berakhir dengan id sama
        }
        let mine = |x: &&Xfer| x.peer == peer && x.role != Role::Out;
        if self.xfers.values().filter(mine).count() < MAX_XFERS_PER_PEER {
            return true;
        }
        let oldest = self
            .xfers
            .values()
            .filter(mine)
            .filter(|x| x.is_terminal())
            .min_by_key(|x| (x.finished_at, x.seq))
            .map(|x| x.offer);
        match oldest {
            Some(o) => {
                self.xfers.remove(&o);
                true
            }
            None => false,
        }
    }

    fn resume_in(
        &mut self,
        now: Instant,
        offer: OfferId,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let peer = x.peer;
        if x.entries != entries || x.hashes != hashes {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(RejectReason::InvalidManifest)),
            });
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "manifest_changed".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                out,
            );
            return;
        }
        self.renew_flags(offer);
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Preparing;
        x.deadline = x.clipboard_deadline(now).or(Some(now + ANSWER_TIMEOUT));
        out.push(Effect::StartReceive {
            offer,
            peer,
            entries: x.entries.clone(),
            hashes: x.hashes.clone(),
            resume: true,
            flags: x.flags.clone(),
            route: self.peers.get(&peer).map_or(RouteClass::Slow, |e| e.route),
        });
        self.emit(now, offer, true, out);
    }
}
