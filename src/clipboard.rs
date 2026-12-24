//! Admission state for receiving shared clipboard content (text or file offers)
//! at the destination of a Tetituts link.
//!
//! The caller supplies authenticated device IDs and performs the actual local
//! clipboard read/write. This module is pure (no I/O, no clock, no threads) and
//! never exposes text except inside a [`Publication`] handed back by [`Clipboard::apply`]
//! after every admission condition has been rechecked. No `Debug` impl here
//! prints clipboard text.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::proto::{DeviceId, OfferId};

pub const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// Offered content. `Debug` is manual so text never leaks.
#[derive(Clone, PartialEq, Eq)]
pub enum Payload {
    Text(String),
    Files(OfferId),
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Payload::Text(t) => write!(f, "Text(<{} bytes>)", t.len()),
            Payload::Files(id) => f.debug_tuple("Files").field(id).finish(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    /// Authenticated connection peer (the hub, or the source for a local apply at a hub).
    pub source: DeviceId,
    /// Control-session generation of `source`.
    pub session: u64,
    pub version: u64,
    pub explicit: bool,
    pub payload: Payload,
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("source", &self.source)
            .field("session", &self.session)
            .field("version", &self.version)
            .field("explicit", &self.explicit)
            .field("payload", &self.payload)
            .finish()
    }
}

/// Who may push non-explicit content right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// Only explicit offers.
    None,
    /// Non-explicit offers only from this peer.
    Lease(DeviceId),
    /// Non-explicit offers from any trusted peer (local apply at a hub).
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prepared(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Untrusted,
    NoFocus,
    Permission,
    Paused,
    TooLarge,
    Stale,
    Session,
    Exhausted,
}

/// Content cleared to be written to the OS clipboard.
#[derive(Clone, PartialEq, Eq)]
pub struct Publication {
    pub prepared: Prepared,
    pub source: DeviceId,
    pub session: u64,
    pub version: u64,
    pub explicit: bool,
    pub payload: Payload,
    /// Clipboard change token observed at `prepare`; the write must fail if it moved.
    pub expect_token: u64,
}

impl fmt::Debug for Publication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Publication")
            .field("prepared", &self.prepared)
            .field("source", &self.source)
            .field("session", &self.session)
            .field("version", &self.version)
            .field("explicit", &self.explicit)
            .field("payload", &self.payload)
            .field("expect_token", &self.expect_token)
            .finish()
    }
}

struct Pending {
    id: Prepared,
    offer: Offer,
    focus_generation: u64,
    local_generation: u64,
    token: u64,
}

/// One serialized clipboard coordinator. Focus and local-copy generations are
/// monotonic; callers should use fresh state after process restart.
pub struct Clipboard {
    trusted: BTreeSet<DeviceId>,
    permitted: BTreeSet<DeviceId>,
    focus: Focus,
    focus_generation: u64,
    local_generation: u64,
    paused: bool,
    max_bytes: usize,
    sessions: BTreeMap<DeviceId, u64>,
    limits: BTreeMap<(DeviceId, u64), u64>,
    pending: Option<Pending>,
    next_prepared: u64,
    /// (source of last published content, token of the OS clipboard after our write).
    owned: Option<(DeviceId, u64)>,
    dropped_files: Vec<OfferId>,
}

impl Clipboard {
    pub fn new(trusted: impl IntoIterator<Item = DeviceId>, max_bytes: usize) -> Option<Self> {
        if max_bytes == 0 || max_bytes > MAX_TEXT_BYTES {
            return None;
        }
        Some(Self {
            trusted: trusted.into_iter().collect(),
            permitted: BTreeSet::new(),
            focus: Focus::None,
            focus_generation: 0,
            local_generation: 0,
            paused: false,
            max_bytes,
            sessions: BTreeMap::new(),
            limits: BTreeMap::new(),
            pending: None,
            next_prepared: 0,
            owned: None,
            dropped_files: Vec::new(),
        })
    }

    /// Add a peer only after the pairing layer has authenticated it.
    pub fn trust(&mut self, d: DeviceId) {
        self.trusted.insert(d);
    }

    /// Revoke trust: drops pending content from `d` and its write permission.
    /// Version limits are NOT cleared. Returns the release token (see
    /// [`Self::set_permission`]).
    pub fn revoke(&mut self, d: DeviceId) -> Option<u64> {
        self.trusted.remove(&d);
        self.permitted.remove(&d);
        if self.focus == Focus::Lease(d) {
            // Invalidate non-explicit work; explicit offers from `d` fail the trust recheck.
            self.focus = Focus::None;
            self.focus_generation = self.focus_generation.saturating_add(1);
        }
        self.drop_pending_if(|p| p.offer.source == d);
        self.release_token(d)
    }

    /// Per-peer permission (the peer may write my clipboard). `false` drops pending
    /// content from that peer and returns the release token like [`Self::revoke`].
    pub fn set_permission(&mut self, peer: DeviceId, allowed: bool) -> Option<u64> {
        if allowed {
            self.permitted.insert(peer);
            return None;
        }
        self.permitted.remove(&peer);
        self.drop_pending_if(|p| p.offer.source == peer);
        self.release_token(peer)
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.drop_pending();
        }
    }

    /// A change bumps the focus generation and drops pending NON-explicit content.
    pub fn set_focus(&mut self, f: Focus) -> Result<(), Reject> {
        if matches!(f, Focus::Lease(p) if !self.trusted.contains(&p)) {
            return Err(Reject::Untrusted);
        }
        if f != self.focus {
            let next = self
                .focus_generation
                .checked_add(1)
                .ok_or(Reject::Exhausted)?;
            self.focus_generation = next;
            self.focus = f;
            self.drop_pending_if(|p| !p.offer.explicit);
        }
        Ok(())
    }

    /// New control session of `peer`: pending from the old session is dropped,
    /// old version limits of the peer are forgotten. The generation is opaque
    /// (not ordered); the same value as the active one is a no-op.
    pub fn begin_session(&mut self, peer: DeviceId, session: u64) {
        if self.sessions.get(&peer) == Some(&session) {
            return;
        }
        self.drop_pending_if(|p| p.offer.source == peer);
        self.limits.retain(|(d, _), _| *d != peer);
        self.sessions.insert(peer, session);
    }

    /// The peer's session ended: no active session, pending content dropped.
    pub fn end_session(&mut self, peer: DeviceId) {
        self.sessions.remove(&peer);
        self.drop_pending_if(|p| p.offer.source == peer);
    }

    /// Every locally-originated copy (new `token` from the watcher). Drops ALL
    /// pending content. If `token` is not the one we own, ownership is forgotten.
    pub fn local_copy(&mut self, token: u64) -> Result<(), Reject> {
        let next = self
            .local_generation
            .checked_add(1)
            .ok_or(Reject::Exhausted)?;
        self.local_generation = next;
        self.drop_pending();
        if self.owned.is_some_and(|(_, t)| t != token) {
            self.owned = None;
        }
        Ok(())
    }

    /// A change in access must never make a previously refused version
    /// eligible. Record only the live session and leave unrelated work alone.
    pub(crate) fn decline_version(&mut self, peer: DeviceId, version: u64) {
        if let Some(&session) = self.sessions.get(&peer) {
            self.limits
                .entry((peer, session))
                .and_modify(|v| *v = (*v).max(version))
                .or_insert(version);
        }
    }

    /// Admit and stage one authenticated offer. Order: trusted, paused,
    /// permission, session, focus (unless explicit), size, stale. A newer version
    /// supersedes older ones of the same (source, session) even if cancelled later.
    pub fn prepare(&mut self, offer: Offer, token: u64) -> Result<Prepared, Reject> {
        if !self.trusted.contains(&offer.source) {
            return Err(Reject::Untrusted);
        }
        if self.paused {
            return Err(Reject::Paused);
        }
        if !self.permitted.contains(&offer.source) {
            return Err(Reject::Permission);
        }
        if self.sessions.get(&offer.source) != Some(&offer.session) {
            return Err(Reject::Session);
        }
        if !offer.explicit && !self.focus_allows(offer.source) {
            return Err(Reject::NoFocus);
        }
        if matches!(&offer.payload, Payload::Text(t) if t.len() > self.max_bytes) {
            return Err(Reject::TooLarge);
        }
        let key = (offer.source, offer.session);
        if self.limits.get(&key).is_some_and(|v| offer.version <= *v) {
            return Err(Reject::Stale);
        }
        let id = Prepared(self.next_prepared.checked_add(1).ok_or(Reject::Exhausted)?);
        self.next_prepared = id.0;
        self.limits.insert(key, offer.version);
        self.drop_pending();
        self.pending = Some(Pending {
            id,
            offer,
            focus_generation: self.focus_generation,
            local_generation: self.local_generation,
            token,
        });
        Ok(id)
    }

    /// Recheck every condition immediately before the OS write. An older id does
    /// not discard a newer pending offer. Success consumes the pending offer;
    /// failure drops it (unless the id differs).
    pub fn apply(&mut self, prepared: Prepared) -> Option<Publication> {
        if self.pending.as_ref()?.id != prepared {
            return None;
        }
        let p = self.pending.take()?;
        let o = &p.offer;
        let ok = !self.paused
            && self.trusted.contains(&o.source)
            && self.permitted.contains(&o.source)
            && self.sessions.get(&o.source) == Some(&o.session)
            && (o.explicit
                || (self.focus_allows(o.source) && self.focus_generation == p.focus_generation))
            && self.local_generation == p.local_generation;
        if !ok {
            if let Payload::Files(id) = o.payload {
                self.dropped_files.push(id);
            }
            return None;
        }
        Some(Publication {
            prepared: p.id,
            source: p.offer.source,
            session: p.offer.session,
            version: p.offer.version,
            explicit: p.offer.explicit,
            payload: p.offer.payload,
            expect_token: p.token,
        })
    }

    /// The OS write succeeded: remember that the clipboard (now at `new_token`)
    /// holds content from `publication.source`.
    pub fn published(&mut self, publication: &Publication, new_token: u64) {
        self.owned = Some((publication.source, new_token));
    }

    pub fn is_permitted(&self, peer: DeviceId) -> bool {
        self.permitted.contains(&peer)
    }

    pub fn owned_token(&self) -> Option<u64> {
        self.owned.map(|(_, t)| t)
    }

    /// File offers whose pending entry was dropped since the last call.
    pub fn take_dropped_files(&mut self) -> Vec<OfferId> {
        std::mem::take(&mut self.dropped_files)
    }

    pub fn pending_files(&self) -> Option<(DeviceId, OfferId)> {
        match &self.pending {
            Some(Pending {
                offer:
                    Offer {
                        source,
                        payload: Payload::Files(id),
                        ..
                    },
                ..
            }) => Some((*source, *id)),
            _ => None,
        }
    }

    fn focus_allows(&self, source: DeviceId) -> bool {
        match self.focus {
            Focus::None => false,
            Focus::Lease(p) => p == source,
            Focus::Local => true,
        }
    }

    /// Hand off the ownership token if the last published content came from `d`.
    fn release_token(&mut self, d: DeviceId) -> Option<u64> {
        match self.owned {
            Some((src, token)) if src == d => {
                self.owned = None;
                Some(token)
            }
            _ => None,
        }
    }

    pub fn drop_pending_files(&mut self, offer: OfferId) {
        self.drop_pending_if(|p| matches!(p.offer.payload, Payload::Files(id) if id == offer));
        self.dropped_files.retain(|&id| id != offer);
    }

    fn drop_pending(&mut self) {
        self.drop_pending_if(|_| true);
    }

    fn drop_pending_if(&mut self, pred: impl FnOnce(&Pending) -> bool) {
        if self.pending.as_ref().is_some_and(pred) {
            if let Some(Pending {
                offer:
                    Offer {
                        payload: Payload::Files(id),
                        ..
                    },
                ..
            }) = self.pending.take()
            {
                self.dropped_files.push(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];
    const C: DeviceId = [3; 32];
    const SESSION: u64 = 10;

    fn coordinator() -> Clipboard {
        let mut state = Clipboard::new([A, B, C], 64).unwrap();
        state.set_focus(Focus::Lease(A)).unwrap();
        state.set_permission(A, true);
        state.set_permission(B, true);
        state.begin_session(A, SESSION);
        state.begin_session(B, SESSION);
        state
    }

    fn offer(version: u64, text: &str) -> Offer {
        Offer {
            source: A,
            session: SESSION,
            version,
            explicit: false,
            payload: Payload::Text(text.into()),
        }
    }

    fn offer_from(source: DeviceId, explicit: bool) -> Offer {
        Offer {
            explicit,
            source,
            ..offer(1, "x")
        }
    }

    #[test]
    fn stale_apply_does_not_discard_newer_offer() {
        let mut state = coordinator();
        let a = state.prepare(offer(1, "first"), 0).unwrap();
        let b = state.prepare(offer(2, "second"), 0).unwrap();
        assert!(state.apply(a).is_none());
        let publication = state.apply(b).unwrap();
        assert_eq!(publication.payload, Payload::Text("second".into()));
    }

    #[test]
    fn local_copy_permission_revocation_and_peer_revocation_invalidate() {
        for mutation in 0..3 {
            let mut state = coordinator();
            let token = state.prepare(offer(1, "staged"), 0).unwrap();
            match mutation {
                0 => state.local_copy(1).unwrap(),
                1 => {
                    state.set_permission(A, false);
                }
                _ => {
                    state.revoke(A);
                }
            }
            assert!(state.apply(token).is_none());
        }
    }

    #[test]
    fn permission_is_per_peer() {
        let mut state = coordinator();
        state.set_permission(A, false);
        assert_eq!(state.prepare(offer(1, "x"), 0), Err(Reject::Permission));
        state.set_focus(Focus::Local).unwrap();
        assert!(state.prepare(offer_from(B, false), 0).is_ok());
        // C is trusted but was never granted permission; B's grant does not help.
        state.begin_session(C, SESSION);
        assert_eq!(
            state.prepare(offer_from(C, false), 0),
            Err(Reject::Permission)
        );
    }

    #[test]
    fn files_follow_prepare_apply_and_local_copy_cancels() {
        let mut state = coordinator();
        let id = [7u8; 16];
        let files = |version| Offer {
            payload: Payload::Files(id),
            version,
            ..offer(1, "")
        };
        let p = state.prepare(files(1), 5).unwrap();
        assert_eq!(state.pending_files(), Some((A, id)));
        let publication = state.apply(p).unwrap();
        assert_eq!(publication.payload, Payload::Files(id));
        assert_eq!(publication.expect_token, 5);
        assert_eq!(state.pending_files(), None);
        assert!(state.take_dropped_files().is_empty());

        state.prepare(files(2), 5).unwrap();
        state.local_copy(6).unwrap();
        assert_eq!(state.take_dropped_files(), vec![id]);
        assert!(state.take_dropped_files().is_empty());
        assert_eq!(state.pending_files(), None);

        // Replacing a pending Files offer reports the older one as dropped.
        state.prepare(files(3), 6).unwrap();
        state.prepare(offer(4, "t"), 6).unwrap();
        assert_eq!(state.take_dropped_files(), vec![id]);
    }

    #[test]
    fn lease_focus_accepts_only_its_peer() {
        let mut state = coordinator();
        assert!(state.prepare(offer_from(A, false), 0).is_ok());
        assert_eq!(state.prepare(offer_from(B, false), 0), Err(Reject::NoFocus));
        assert_eq!(
            state.set_focus(Focus::Lease([9; 32])),
            Err(Reject::Untrusted)
        );
    }

    #[test]
    fn focus_none_rejects_non_explicit_but_accepts_explicit() {
        let mut state = coordinator();
        state.set_focus(Focus::None).unwrap();
        assert_eq!(state.prepare(offer_from(A, false), 0), Err(Reject::NoFocus));
        let p = state.prepare(offer_from(A, true), 0).unwrap();
        assert!(state.apply(p).is_some());
        // All other checks still apply to explicit offers.
        state.set_paused(true);
        assert_eq!(
            state.prepare(
                Offer {
                    version: 2,
                    ..offer_from(A, true)
                },
                0
            ),
            Err(Reject::Paused)
        );
        state.set_paused(false);
        state.set_permission(A, false);
        assert_eq!(
            state.prepare(
                Offer {
                    version: 2,
                    ..offer_from(A, true)
                },
                0
            ),
            Err(Reject::Permission)
        );
        state.set_permission(A, true);
        let big = Offer {
            version: 2,
            payload: Payload::Text("x".repeat(65)),
            ..offer_from(A, true)
        };
        assert_eq!(state.prepare(big, 0), Err(Reject::TooLarge));
        // The accepted version 1 above makes a repeat stale.
        assert_eq!(state.prepare(offer_from(A, true), 0), Err(Reject::Stale));
        let wrong_session = Offer {
            session: 99,
            ..offer_from(A, true)
        };
        assert_eq!(state.prepare(wrong_session, 0), Err(Reject::Session));
    }

    #[test]
    fn local_focus_accepts_any_trusted_non_explicit() {
        let mut state = coordinator();
        state.set_focus(Focus::Local).unwrap();
        assert!(state.prepare(offer_from(A, false), 0).is_ok());
        assert!(state.prepare(offer_from(B, false), 0).is_ok());
    }

    #[test]
    fn focus_change_drops_non_explicit_keeps_explicit() {
        let mut state = coordinator();
        let p = state.prepare(offer(1, "n"), 0).unwrap();
        state.set_focus(Focus::Local).unwrap();
        assert!(state.apply(p).is_none());

        let e = state
            .prepare(
                Offer {
                    explicit: true,
                    ..offer(2, "e")
                },
                0,
            )
            .unwrap();
        state.set_focus(Focus::None).unwrap();
        assert!(state.apply(e).is_some());

        // Setting the same focus changes nothing.
        let n = state
            .prepare(
                Offer {
                    explicit: true,
                    ..offer(3, "e")
                },
                0,
            )
            .unwrap();
        state.set_focus(Focus::None).unwrap();
        assert!(state.apply(n).is_some());
    }

    #[test]
    fn begin_session_resets_limits_and_drops_old_pending() {
        let mut state = coordinator();
        for v in 1..=7 {
            let p = state.prepare(offer(v, "x"), 0).unwrap();
            if v < 7 {
                assert!(state.apply(p).is_some());
            }
        }
        // Version 7 is pending from the old session.
        state.begin_session(A, 11);
        assert_eq!(state.prepare(offer(8, "x"), 0), Err(Reject::Session));
        let fresh = Offer {
            session: 11,
            ..offer(1, "new")
        };
        let p = state.prepare(fresh.clone(), 0).unwrap();
        assert!(state.apply(p).is_some());
        assert_eq!(state.prepare(fresh, 0), Err(Reject::Stale));

        // Pending from the old session is dropped when a new one begins.
        let pending = state
            .prepare(
                Offer {
                    session: 11,
                    ..offer(2, "y")
                },
                0,
            )
            .unwrap();
        state.begin_session(A, 12);
        assert!(state.apply(pending).is_none());

        state.end_session(A);
        assert_eq!(
            state.prepare(
                Offer {
                    session: 12,
                    ..offer(1, "z")
                },
                0
            ),
            Err(Reject::Session)
        );
    }

    #[test]
    fn size_boundary() {
        let mut state = Clipboard::new([A], MAX_TEXT_BYTES).unwrap();
        state.set_focus(Focus::Local).unwrap();
        state.set_permission(A, true);
        state.begin_session(A, SESSION);
        let exact = "a".repeat(MAX_TEXT_BYTES);
        assert!(state.prepare(offer(1, &exact), 0).is_ok());
        let over = "a".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(state.prepare(offer(2, &over), 0), Err(Reject::TooLarge));
        assert!(Clipboard::new([A], 0).is_none());
        assert!(Clipboard::new([A], MAX_TEXT_BYTES + 1).is_none());
    }

    #[test]
    fn expect_token_is_token_at_prepare() {
        let mut state = coordinator();
        let p = state.prepare(offer(1, "x"), 42).unwrap();
        state.set_focus(Focus::Lease(A)).unwrap();
        assert_eq!(state.apply(p).unwrap().expect_token, 42);
    }

    #[test]
    fn release_token_only_for_owner_without_foreign_copy() {
        let publish = |state: &mut Clipboard, v, new_token| {
            let p = state.prepare(offer(v, "x"), 0).unwrap();
            let publication = state.apply(p).unwrap();
            state.published(&publication, new_token);
        };
        // revoke by the owner
        let mut state = coordinator();
        publish(&mut state, 1, 100);
        assert_eq!(state.owned_token(), Some(100));
        assert_eq!(state.revoke(A), Some(100));
        assert_eq!(state.owned_token(), None);

        // set_permission(false) by the owner
        let mut state = coordinator();
        publish(&mut state, 1, 100);
        assert_eq!(state.set_permission(B, false), None);
        assert_eq!(state.set_permission(A, false), Some(100));

        // echo of our own write keeps ownership
        let mut state = coordinator();
        publish(&mut state, 1, 100);
        state.local_copy(100).unwrap();
        assert_eq!(state.revoke(A), Some(100));

        // a different token means the user copied something else
        let mut state = coordinator();
        publish(&mut state, 1, 100);
        state.local_copy(101).unwrap();
        assert_eq!(state.revoke(A), None);
        assert_eq!(state.owned_token(), None);
    }

    #[test]
    fn debug_never_leaks_text() {
        const SECRET: &str = "hunter2-rahasia";
        let mut state = coordinator();
        let o = offer(1, SECRET);
        let rendered = format!("{:?} {:?}", o, o.payload);
        let p = state.prepare(o, 0).unwrap();
        let publication = state.apply(p).unwrap();
        let rendered = format!(
            "{rendered} {:?} {:?} {:?}",
            publication,
            Reject::Stale,
            state.prepare(offer(1, SECRET), 0)
        );
        assert!(!rendered.contains(SECRET));
        assert!(rendered.contains("<15 bytes>"));
    }
}
