//! Validation, admission, resume and relay of incoming offers.

use super::{
    answer, file_total, label_of, offer_msg, receive_allowed, send_allowed, top_level,
    transfer_manifest, BTreeMap, CleanupReason, DeviceId, Effect, EntryKind, EntryKindWire,
    EntryWire, Instant, JobFlags, ManifestEntry, Message, OfferId, Origin, PeerEnv, Phase, Purpose,
    RejectReason, Role, RouteClass, TerminalRecord, TransferMgr, TransferState, Xfer,
    ANSWER_TIMEOUT, MAX_PENDING_PROMPTS, MAX_XFERS_PER_PEER,
};

impl TransferMgr {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_offer(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        origin: &Origin,
        destination: DeviceId,
        purpose: Purpose,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let reject = |out: &mut Vec<Effect>, why: RejectReason| {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(why)),
            });
        };
        let Some(env) = self.peers.get(&peer).cloned() else {
            reject(out, RejectReason::NoPermission);
            return;
        };
        if origin.id != peer && !env.peer_is_controller {
            out.push(Effect::CloseConnection {
                peer,
                why: "transfer_origin_spoofed",
            });
            return;
        }
        if destination == self.me.id {
            self.offer_in(
                now, peer, &env, offer, origin, purpose, entries, hashes, out,
            );
        } else {
            self.offer_relay(
                now,
                peer,
                &env,
                offer,
                origin,
                destination,
                purpose,
                entries,
                hashes,
                out,
            );
        }
    }

    fn check_manifest(
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        limit: u64,
    ) -> Result<(), RejectReason> {
        if entries.is_empty() {
            return Err(RejectReason::InvalidManifest);
        }
        let list: Vec<ManifestEntry> = entries
            .iter()
            .map(|e| ManifestEntry {
                path: e.path.clone(),
                kind: match e.kind {
                    EntryKindWire::File => EntryKind::File,
                    EntryKindWire::Directory => EntryKind::Directory,
                },
                size: e.size,
            })
            .collect();
        transfer_manifest::validate(list).map_err(|_| RejectReason::InvalidManifest)?;
        let files = entries
            .iter()
            .filter(|e| e.kind == EntryKindWire::File)
            .count();
        if files != hashes.len() {
            return Err(RejectReason::InvalidManifest);
        }
        if entries
            .iter()
            .any(|e| e.kind == EntryKindWire::File && e.size > limit)
        {
            return Err(RejectReason::Unsupported);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn offer_in(
        &mut self,
        now: Instant,
        peer: DeviceId,
        env: &PeerEnv,
        offer: OfferId,
        origin: &Origin,
        purpose: Purpose,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let reject = |out: &mut Vec<Effect>, why: RejectReason| {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(why)),
            });
        };
        if !receive_allowed(&env.perms, purpose) {
            reject(out, RejectReason::NoPermission);
            return;
        }
        // Tawaran yang dikenal: lanjutan (Suspended) atau hasil terminal tersimpan.
        match self.terminals.get(&(peer, offer)).cloned() {
            Some((TerminalRecord::Done(msg), _)) => {
                out.push(Effect::Send { peer, msg });
                return;
            }
            Some((TerminalRecord::Cancelled(why), _)) => {
                out.push(Effect::Send {
                    peer,
                    msg: Message::TransferCancel { offer, why },
                });
                return;
            }
            None => {}
        }
        if let Some(x) = self.xfers.get(&offer) {
            if !x.is_terminal() {
                if x.role != Role::In || x.peer != peer {
                    reject(out, RejectReason::Declined);
                    return;
                }
                match x.phase {
                    Phase::Accepted | Phase::Running | Phase::Suspended => {
                        self.resume_in(now, offer, entries, hashes, out)
                    }
                    Phase::Verified | Phase::Publishing | Phase::Conflict => {
                        out.push(Effect::Send {
                            peer,
                            msg: Message::TransferVerified { offer },
                        })
                    }
                    _ => {}
                }
                return;
            }
        }
        // Tawaran baru.
        let limit = self.limits.max_file_bytes(env.route);
        if let Err(why) = Self::check_manifest(entries, hashes, limit) {
            reject(out, why);
            return;
        }
        let prompts = self
            .xfers
            .values()
            .filter(|x| x.phase == Phase::AwaitUser)
            .count();
        let full = !self.has_slot((purpose == Purpose::Clipboard).then_some(offer));
        if full
            || (!self.auto_accept && prompts >= MAX_PENDING_PROMPTS)
            || !self.make_room(peer, offer)
        {
            reject(out, RejectReason::Busy);
            return;
        }
        let top = top_level(entries);
        let names: Vec<String> = top.iter().map(|(_, n)| n.clone()).collect();
        let seq = self.bump();
        self.xfers.insert(
            offer,
            Xfer {
                seq,
                offer,
                role: Role::In,
                peer,
                peer2: None,
                destination: self.me.id,
                origin: origin.clone(),
                purpose,
                phase: Phase::AwaitUser,
                terminal: None,
                paths: Vec::new(),
                entries: entries.to_vec(),
                hashes: hashes.to_vec(),
                top,
                label: label_of(&names),
                total: file_total(entries),
                done: 0,
                flags: JobFlags::new(false),
                deadline: Some(now + ANSWER_TIMEOUT),
                conflict_deadline: None,
                claimed: [false; 2],
                retries: 0,
                conflicts: Vec::new(),
                outcomes: BTreeMap::new(),
                partial: None,
                last_emit: None,
                dirty: false,
                finished_at: None,
            },
        );
        if self.auto_accept {
            self.accept_in(now, offer, out);
        } else {
            self.emit(now, offer, true, out);
        }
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
        x.deadline = x.clipboard_deadline(now);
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

    #[allow(clippy::too_many_arguments)]
    fn offer_relay(
        &mut self,
        now: Instant,
        peer: DeviceId,
        env: &PeerEnv,
        offer: OfferId,
        origin: &Origin,
        destination: DeviceId,
        purpose: Purpose,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let reject = |out: &mut Vec<Effect>, why: RejectReason| {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(why)),
            });
        };
        let envc = self.peers.get(&destination).cloned();
        let Some(envc) =
            envc.filter(|e| e.connected && destination != peer && !env.peer_is_controller)
        else {
            reject(out, RejectReason::Unsupported);
            return;
        };
        if !receive_allowed(&env.perms, purpose) || !send_allowed(&envc.perms, purpose) {
            reject(out, RejectReason::NoPermission);
            return;
        }
        if let Some(x) = self.xfers.get(&offer) {
            if !x.is_terminal() {
                if !(x.role == Role::Relay && x.peer == peer) {
                    reject(out, RejectReason::Declined);
                }
                return;
            }
        }
        let limit = self
            .limits
            .max_file_bytes(env.route)
            .min(self.limits.max_file_bytes(envc.route));
        if let Err(why) = Self::check_manifest(entries, hashes, limit) {
            reject(out, why);
            return;
        }
        if !self.has_slot((purpose == Purpose::Clipboard).then_some(offer))
            || !self.make_room(peer, offer)
        {
            reject(out, RejectReason::Busy);
            return;
        }
        let top = top_level(entries);
        let names: Vec<String> = top.iter().map(|(_, n)| n.clone()).collect();
        let seq = self.bump();
        self.xfers.insert(
            offer,
            Xfer {
                seq,
                offer,
                role: Role::Relay,
                peer,
                peer2: Some(destination),
                destination,
                origin: origin.clone(),
                purpose,
                phase: Phase::Offered,
                terminal: None,
                paths: Vec::new(),
                entries: entries.to_vec(),
                hashes: hashes.to_vec(),
                top,
                label: label_of(&names),
                total: file_total(entries),
                done: 0,
                flags: JobFlags::new(envc.lease_active),
                deadline: Some(now + ANSWER_TIMEOUT),
                conflict_deadline: None,
                claimed: [false; 2],
                retries: 0,
                conflicts: Vec::new(),
                outcomes: BTreeMap::new(),
                partial: None,
                last_emit: None,
                dirty: false,
                finished_at: None,
            },
        );
        let msg = offer_msg(&self.xfers[&offer]);
        out.push(Effect::Send {
            peer: destination,
            msg,
        });
        self.emit(now, offer, true, out);
    }
}
