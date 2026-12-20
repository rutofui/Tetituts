//! One local file cursor per desktop, independent of keyboard/mouse leases.
//! The receiver supplies a one-use destination after a matching release.
use super::*;
use crate::proto::FolderGesture as G;
use api::{DragNotice, FileEdge};
use std::path::PathBuf;

type Key = (DeviceId, u64, OfferId);

#[derive(Default)]
pub(super) struct Drags {
    incoming: Option<(Key, Instant, bool)>,
    outgoing: Option<(Key, Instant, bool)>,
    placed: Option<Key>,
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

    pub(super) fn revoke(&mut self, peer: DeviceId) {
        if self.incoming.is_some_and(|(k, ..)| k.0 == peer) {
            self.incoming = None;
        }
        if self.outgoing.is_some_and(|(k, ..)| k.0 == peer) {
            self.outgoing = None;
        }
        if self.placed.is_some_and(|k| k.0 == peer) {
            self.placed = None;
        }
        self.destinations.retain(|k, _| k.0 != peer);
    }
}

impl Core {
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
                self.core.drags.placed = None;
                self.core.drags.outgoing = Some((key, now + Duration::from_secs(45), false));
            }
            G::Move { .. } if active => {}
            G::Release { .. } if active => {
                self.core.drags.outgoing = Some((key, now + Duration::from_secs(6), true));
            }
            G::Cancel => {
                let drags = &mut self.core.drags;
                if drags.outgoing.is_some_and(|(k, ..)| k == key) {
                    drags.outgoing = None;
                }
                if drags.placed == Some(key) {
                    drags.placed = None;
                }
            }
            _ => return Err(invalid("This file drag has ended.")),
        }
        self.core.drag_msg(edge.peer, offer, event)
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
                drags.placed = (event == G::Placed).then_some(key);
            }
            G::Enter {
                monitor,
                count: 1..=10000,
                ..
            } if self.core.local_monitors.iter().any(|m| m.id == *monitor)
                && !drags.incoming.is_some_and(|(_, until, _)| now < until) =>
            {
                drags.incoming = Some((key, now + Duration::from_secs(2), false));
            }
            G::Enter { .. } => {
                let _ = self.core.drag_msg(peer, offer, G::Rejected);
                return;
            }
            G::Move { .. } | G::Release { .. } if active => {
                drags.incoming = Some((
                    key,
                    now + Duration::from_secs(2),
                    matches!(event, G::Release { .. }),
                ));
            }
            G::Cancel => {
                // Only a pending preview needs a native cancellation notice.
                if !drags.cancel_incoming(key) {
                    return;
                }
            }
            _ => return,
        }
        if let Some(tx) = &self.core.cfg.folder_drag {
            let _ = tx.try_send(DragNotice {
                peer,
                session,
                offer,
                event,
            });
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
                    k == key && now < until && (folder.is_none() || released)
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
        self.core.drag_msg(n.peer, n.offer, event)
    }

    pub(super) fn send_drop(
        &mut self,
        edge: Box<FileEdge>,
        offer: OfferId,
        paths: Vec<PathBuf>,
    ) -> Result<Reply, EngineError> {
        if self.core.drags.placed != Some((edge.peer, edge.session, offer))
            || !edge.cross_screen
            || !self.build_state().bound_file_edges().contains(&edge)
            || paths.is_empty()
        {
            return Err(invalid("The destination did not accept this gesture."));
        }
        self.core.drags.placed = None;
        self.forward_to_hooks(&Cmd::SendDroppedFiles { edge, offer, paths })
            .filter(|id| *id == offer)
            .map(|offer| Reply::Offer { offer })
            .ok_or_else(|| invalid("Could not send the dropped files."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
