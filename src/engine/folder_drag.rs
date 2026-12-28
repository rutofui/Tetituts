//! One local file cursor per desktop, independent of keyboard/mouse leases.
//! The receiver supplies a one-use destination after a matching release.
use super::*;
use crate::proto::FolderGesture as G;
use api::{DragNotice, FileEdge, FOLDER_DROP_WAIT, FOLDER_PREVIEW_IDLE};
use std::path::PathBuf;

type Key = (DeviceId, u64, OfferId);

#[derive(Default)]
pub(super) struct Drags {
    incoming: Option<(Key, Instant, bool)>,
    outgoing: Option<(Key, Instant, bool)>,
    placed: Option<(Key, Instant)>,
    destinations: BTreeMap<Key, (Instant, PathBuf)>,
}

impl Drags {
    // Cancellation may arrive after button-up, while the file manager is
    // resolving the folder, or after it has answered. Retire only this drag.
    fn cancel_incoming(&mut self, key: Key) -> bool {
        self.destinations.remove(&key);
        if self.incoming.is_some_and(|(k, ..)| k == key) {
            self.incoming = None;
            return true;
        }
        false
    }

    pub(super) fn busy(&self, now: Instant) -> bool {
        self.incoming.is_some_and(|(_, until, _)| now < until)
            || self.outgoing.is_some_and(|(_, until, _)| now < until)
            || self.placed.is_some_and(|(_, until)| now < until)
    }

    fn take_placement(&mut self, key: Key, now: Instant) -> bool {
        self.placed
            .take_if(|(k, _)| *k == key)
            .is_some_and(|(_, until)| now < until)
    }
}

impl Core {
    fn notify_drag(&self, (peer, session, offer): Key, event: G) -> bool {
        self.cfg.folder_drag.as_ref().is_some_and(|tx| {
            tx.try_send(DragNotice {
                peer,
                session,
                offer,
                event,
            })
            .is_ok()
        })
    }

    fn end_drag(&self, key: Key, receiving: bool) {
        let (peer, session, offer) = key;
        let (local, remote) = if receiving {
            (G::Cancel, G::Rejected)
        } else {
            (G::Rejected, G::Cancel)
        };
        self.notify_drag(key, local);
        if self.exposed(&peer).is_some_and(|l| l.gen == session) {
            let _ = self.drag_msg(peer, offer, remote);
        }
    }

    // Retire previews immediately on either side. A folder already handed to
    // the transfer manager has an independent lifecycle and must not change.
    pub(super) fn cancel_previews(&mut self, peer: Option<DeviceId>) {
        let matches = |key: Key| peer.is_none_or(|id| id == key.0);
        if let Some((key, ..)) = self.drags.incoming.take_if(|(k, ..)| matches(*k)) {
            self.end_drag(key, true);
        }
        if let Some((key, ..)) = self.drags.outgoing.take_if(|(k, ..)| matches(*k)) {
            self.end_drag(key, false);
        }
        if let Some((key, _)) = self.drags.placed.take_if(|(k, _)| matches(*k)) {
            self.end_drag(key, false);
        }
    }

    pub(super) fn revoke_drags(&mut self, peer: DeviceId) {
        self.cancel_previews(Some(peer));
        self.drags.destinations.retain(|k, _| k.0 != peer);
    }

    fn drag_allowed(&self, peer: DeviceId, sending: bool) -> Option<u64> {
        let session = self.exposed(&peer)?;
        let hello = self.peers.get(&peer)?.last_hello.as_ref()?;
        let user = self.trust.get(&peer)?;
        if self.session_blocks.blocked()
            || user.pending
            || !(session.sent_caps & hello.caps).contains(Caps::FOLDER_DRAG)
        {
            return None;
        }
        let ok = if sending {
            user.options.files.cross_screen && user.perms.files_send && hello.perms.files_receive
        } else {
            user.options.files.allow_drop && user.perms.files_receive && hello.perms.files_send
        };
        ok.then_some(session.gen)
    }

    pub(super) fn take_folder(&mut self, peer: DeviceId, offer: OfferId) -> Option<PathBuf> {
        let session = self.drag_allowed(peer, false)?;
        let (until, dir) = self.drags.destinations.remove(&(peer, session, offer))?;
        (self.clock.now() < until).then_some(dir)
    }

    fn drag_msg(&self, peer: DeviceId, offer: OfferId, event: G) -> Result<Reply, EngineError> {
        if self
            .exposed(&peer)
            .is_some_and(|l| l.mux.send_msg(Message::FolderDrag { offer, event }).is_ok())
        {
            Ok(Reply::Done)
        } else {
            Err(invalid("The file drag connection was interrupted."))
        }
    }
}

impl Engine {
    pub(super) fn send_gesture(
        &mut self,
        edge: FileEdge,
        offer: OfferId,
        event: G,
    ) -> Result<Reply, EngineError> {
        let key = (edge.peer, edge.session, offer);
        let now = self.now();
        if !edge.cross_screen
            || self.core.drag_allowed(edge.peer, true) != Some(edge.session)
            || (matches!(event, G::Enter { .. })
                && !self.build_state().file_edges().contains(&edge))
            || (matches!(event, G::Release { .. })
                && !self.build_state().bound_file_edges().contains(&edge))
        {
            return Err(invalid("The file drag destination changed."));
        }
        let active = self
            .core
            .drags
            .outgoing
            .is_some_and(|(k, until, released)| k == key && now < until && !released);
        match &event {
            G::Enter {
                monitor,
                count: 1..=10000,
                ..
            } if *monitor == edge.target_monitor => {
                // A second gesture can start before the first native worker
                // finishes. Retire its preview or one-use folder *before*
                // sending Enter so the receiver can accept the replacement.
                let drags = &mut self.core.drags;
                if drags.outgoing.is_some_and(|(k, ..)| k == key)
                    || drags.placed.is_some_and(|(k, _)| k == key)
                {
                    return Err(invalid("This file drag has already started."));
                }
                if let Some((old, ..)) = drags.outgoing.take() {
                    self.core.end_drag(old, false);
                }
                if let Some((old, _)) = self.core.drags.placed.take() {
                    self.core.end_drag(old, false);
                }
                self.core.drags.outgoing = Some((key, now + Duration::from_secs(45), false));
            }
            G::Move { .. } if active => {}
            G::Release { .. } if active => {
                self.core.drags.outgoing =
                    Some((key, now + FOLDER_DROP_WAIT + Duration::from_secs(1), true));
            }
            G::Cancel => {
                let drags = &mut self.core.drags;
                if drags.outgoing.is_some_and(|(k, ..)| k == key) {
                    drags.outgoing = None;
                }
                drags.take_placement(key, now);
            }
            _ => return Err(invalid("This file drag has ended.")),
        }
        let result = self.core.drag_msg(edge.peer, offer, event);
        if result.is_err() {
            self.core.drags.outgoing.take_if(|(k, ..)| *k == key);
        }
        result
    }

    pub(super) fn receive_gesture(&mut self, peer: DeviceId, offer: OfferId, event: G) {
        let Some(live) = self.core.exposed(&peer) else {
            return;
        };
        let session = live.gen;
        let key = (peer, session, offer);
        let now = self.now();
        let reply = matches!(event, G::Placed | G::Rejected);
        if self.core.drag_allowed(peer, reply) != Some(session) {
            if matches!(event, G::Enter { .. }) && live.sent_caps.contains(Caps::FOLDER_DRAG) {
                let _ = self.core.drag_msg(peer, offer, G::Rejected);
            }
            return;
        }
        let drags = &mut self.core.drags;
        let active = drags
            .incoming
            .is_some_and(|(k, until, released)| k == key && now < until && !released);
        match &event {
            G::Placed | G::Rejected => {
                if !drags.outgoing.is_some_and(|(k, until, released)| {
                    k == key && now < until && (released || event == G::Rejected)
                }) {
                    return;
                }
                drags.outgoing = None;
                drags.placed = (event == G::Placed).then_some((key, now + FOLDER_DROP_WAIT));
            }
            G::Enter {
                monitor,
                count: 1..=10000,
                ..
            } if self.core.local_monitors.iter().any(|m| m.id == *monitor)
                && !drags.incoming.is_some_and(|(_, until, _)| now < until) =>
            {
                drags.incoming = Some((key, now + FOLDER_PREVIEW_IDLE, false));
            }
            G::Enter { .. } => {
                let _ = self.core.drag_msg(peer, offer, G::Rejected);
                return;
            }
            G::Move { .. } | G::Release { .. } if active => {
                let released = matches!(event, G::Release { .. });
                let remaining = if released {
                    FOLDER_DROP_WAIT
                } else {
                    FOLDER_PREVIEW_IDLE
                };
                drags.incoming = Some((key, now + remaining, released));
            }
            G::Cancel => {
                // Only a pending preview needs a native cancellation notice.
                if !drags.cancel_incoming(key) {
                    return;
                }
            }
            _ => return,
        }
        let placed = event == G::Placed;
        if !self.core.notify_drag(key, event) {
            // Never wait for a native decision that cannot arrive. In
            // particular, a dropped Release must not authorize a later copy.
            if placed {
                self.core.drags.take_placement(key, now);
                let _ = self.core.drag_msg(peer, offer, G::Cancel);
            } else if !reply && self.core.drags.cancel_incoming(key) {
                let _ = self.core.drag_msg(peer, offer, G::Rejected);
            }
        }
    }

    pub(super) fn answer_gesture(
        &mut self,
        n: DragNotice,
        folder: Option<PathBuf>,
    ) -> Result<Reply, EngineError> {
        let now = self.now();
        let key = (n.peer, n.session, n.offer);
        if self.core.drag_allowed(n.peer, false) != Some(n.session)
            || !self
                .core
                .drags
                .incoming
                .is_some_and(|(k, until, released)| {
                    k == key
                        && now < until
                        && (folder.is_none() || released && matches!(n.event, G::Release { .. }))
                })
        {
            return Err(invalid("This file drag is no longer active."));
        }
        self.core.drags.incoming = None;
        let folders = &mut self.core.drags.destinations;
        folders.retain(|_, (until, _)| now < *until);
        let event = if let Some(path) =
            folder.filter(|p| p.is_absolute() && folders.len() < 16 && !folders.contains_key(&key))
        {
            // Manifest preparation can take minutes for large files.
            folders.insert(key, (now + Duration::from_secs(600), path));
            G::Placed
        } else {
            G::Rejected
        };
        let result = self.core.drag_msg(n.peer, n.offer, event);
        if result.is_err() {
            self.core.drags.destinations.remove(&key);
        }
        result
    }

    pub(super) fn send_drop(
        &mut self,
        edge: Box<FileEdge>,
        offer: OfferId,
        paths: Vec<PathBuf>,
    ) -> Result<Reply, EngineError> {
        let key = (edge.peer, edge.session, offer);
        let now = self.now();
        if !self.core.drags.take_placement(key, now) {
            return Err(invalid("The destination did not accept this gesture."));
        }
        if !edge.cross_screen
            || !self.build_state().bound_file_edges().contains(&edge)
            || paths.is_empty()
        {
            self.core.end_drag(key, false);
            return Err(invalid("The file drag destination changed."));
        }
        self.forward_to_hooks(&Cmd::SendDroppedFiles { edge, offer, paths })
            .filter(|id| *id == offer)
            .map(|offer| Reply::Offer { offer })
            .ok_or_else(|| {
                self.core.end_drag(key, false);
                invalid("Could not send the dropped files.")
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmed_drop_expires_and_cannot_be_consumed_by_a_different_session() {
        let now = Instant::now();
        let key = ([1; 32], 1, [2; 16]);
        let until = now + FOLDER_DROP_WAIT;
        let mut drags = Drags {
            placed: Some((key, until)),
            ..Default::default()
        };
        assert!(drags.busy(now));
        assert!(!drags.take_placement((key.0, 2, key.2), now));
        assert!(!drags.busy(until));
        assert!(!drags.take_placement(key, until));
        assert!(drags.placed.is_none());
    }

    #[test]
    fn cancelling_a_placed_drop_releases_its_folder_but_keeps_the_next_preview() {
        let first = ([1; 32], 1, [2; 16]);
        let next = (first.0, 2, first.2);
        let until = Instant::now() + Duration::from_secs(10);
        let mut drags = Drags {
            incoming: Some((next, until, false)),
            ..Default::default()
        };
        drags.destinations.insert(first, (until, "first".into()));
        assert!(!drags.cancel_incoming(first));
        assert!(drags.destinations.is_empty());
        assert_eq!(drags.incoming, Some((next, until, false)));
        assert!(drags.cancel_incoming(next));
        assert!(!drags.cancel_incoming(next));
    }
}
