//! Check local routing and consent before letting the manager admit an offer.

use super::{Bridge, Kind, Meta, XferPart, META_MAX};
use crate::engine::api::{HookCtx, PeerName};
use crate::proto::{DeviceId, Message, Purpose, RejectReason};
use crate::transfer_mgr::ReceivedOffer;
use std::path::PathBuf;

#[derive(Default)]
struct LocalApproval {
    preapproved: bool,
    drop_dir: Option<PathBuf>,
}

impl XferPart {
    pub fn on_message(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        msg: &Message,
        clip_expects: bool,
    ) {
        let now = cx.now();
        let Some(incoming) = ReceivedOffer::from_message(peer, msg) else {
            if let Message::TransferPreparing { offer, .. } = msg {
                if !cx
                    .negotiated_caps(peer)
                    .contains(super::Caps::TRANSFER_PREPARATION)
                    || !self.meta.get(offer).is_some_and(|m| {
                        m.leg(peer)
                            .is_some_and(|leg| Self::session_ok(cx, peer, m.gen[leg]))
                    })
                {
                    return;
                }
            }
            if let Message::TransferAnswer {
                offer,
                accept: false,
                ..
            } = msg
            {
                if self.take_parked(*offer, peer).is_some() {
                    self.ev("park_declined_dropped");
                }
            }
            let cancel;
            let msg = if let Message::TransferCancel { offer, why } = msg {
                cancel = Message::TransferCancel {
                    offer: *offer,
                    why: why.for_session(cx.negotiated_caps(peer)),
                };
                &cancel
            } else {
                msg
            };
            let effects = self.mgr.on_message(now, peer, msg);
            self.run(cx, effects);
            return;
        };

        let approval = match self.check_offer(cx, &incoming, clip_expects) {
            Ok(approval) => approval,
            Err(why) => {
                let _ = cx.send(peer, incoming.rejection(why));
                return;
            }
        };
        let offer = incoming.id;
        let was_live = self.mgr.offer_record(&offer).is_some_and(|(_, live)| live);
        let effects = self.mgr.on_offer(now, &incoming, approval.preapproved);
        // Remember only offers the manager kept for this peer. Workers started
        // by the effects below must already see the right generation and folder.
        if let Some((owner, live)) = self.mgr.offer_record(&offer) {
            if owner == peer {
                // A new transfer may reuse an ID. Replays of a terminal answer
                // and resumes keep their original metadata, including saved files.
                if live && !was_live {
                    self.meta.remove(&offer);
                }
                self.remember(cx, &incoming, approval.drop_dir);
            }
        }
        if incoming.purpose == Purpose::Clipboard {
            self.bridges
                .push(if self.meta.get(&offer).is_some_and(|m| m.peer == peer) {
                    Bridge::Manifest(offer)
                } else {
                    Bridge::Failed { from: peer, offer }
                });
        }
        self.run(cx, effects);
    }

    fn check_offer(
        &mut self,
        cx: &mut HookCtx<'_>,
        incoming: &ReceivedOffer<'_>,
        clip_expects: bool,
    ) -> Result<LocalApproval, RejectReason> {
        let ReceivedOffer {
            peer,
            id,
            origin,
            destination,
            purpose,
            ..
        } = *incoming;
        let direct = origin.id == peer && destination == self.me.id;
        // Only a direct drag can consume a one-shot local folder selection.
        let drop_dir = if purpose == Purpose::Drag {
            if !direct {
                return Err(RejectReason::Declined);
            }
            if self.mgr.known_drag(cx.now(), peer, id) {
                // A retry can only resume the original receiver or replay its
                // answer. Never resolve the folder again, even after reconnect.
                None
            } else if self.available(id) {
                Some(
                    cx.take_drop_folder(peer, id)
                        .ok_or(RejectReason::Declined)?,
                )
            } else {
                return Err(RejectReason::Declined);
            }
        } else {
            None
        };
        if destination != self.me.id {
            if !cx.is_controller()
                || !cx.perms(peer).is_some_and(|(ours, _)| ours.files_receive)
                || !cx
                    .perms(destination)
                    .is_some_and(|(_, theirs)| theirs.control && theirs.files_receive)
            {
                return Err(RejectReason::NoPermission);
            }
            return Ok(LocalApproval::default());
        }
        let preapproved = match purpose {
            Purpose::Clipboard if !clip_expects => {
                self.ev("clip_offer_unexpected");
                return Err(RejectReason::Declined);
            }
            Purpose::Clipboard => true,
            // A forwarded offer cannot borrow the hub's direct-file opt-in.
            Purpose::Drop | Purpose::Drag => direct && cx.accepts_direct_files(peer),
        };
        Ok(LocalApproval {
            preapproved,
            drop_dir,
        })
    }

    fn remember(
        &mut self,
        cx: &HookCtx<'_>,
        incoming: &ReceivedOffer<'_>,
        drop_dir: Option<PathBuf>,
    ) {
        let ReceivedOffer {
            peer,
            id,
            origin,
            destination,
            purpose,
            entries,
            ..
        } = *incoming;
        if self.meta.get(&id).is_some_and(|m| m.peer != peer) {
            return;
        }
        let now = cx.now();
        if self.meta.len() >= META_MAX && !self.meta.contains_key(&id) {
            self.prune(now);
            if self.meta.len() >= META_MAX {
                return;
            }
        }
        let gen = cx.binding(peer).map_or(0, |b| b.generation());
        let relay = destination != self.me.id;
        let m = self.meta.entry(id).or_insert_with(|| Meta {
            kind: if relay { Kind::Relay } else { Kind::In },
            peer,
            peer2: relay.then_some(destination),
            purpose,
            origin: (relay || origin.id != peer).then(|| PeerName {
                device: origin.id,
                name: origin.name.clone(),
            }),
            entries: None,
            gen: [gen, 0],
            pending_placement: None,
            at: now,
            saved_dir: None,
            drop_dir: None,
        });
        if relay {
            // Cleanup releases the relay manifest even while its view remains.
            m.entries.get_or_insert_with(|| entries.to_vec());
        }
        if drop_dir.is_some() {
            m.drop_dir = drop_dir;
        }
        m.at = now;
        m.gen[0] = gen;
    }
}
