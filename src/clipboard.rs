//! Admission state for sharing Unicode text between trusted Tetituts devices.
//!
//! The caller supplies authenticated device IDs and performs the actual local
//! clipboard read/write. This module never logs or exposes text except to the
//! synchronous apply callback after rechecking all admission conditions.

use std::collections::{BTreeMap, BTreeSet};

pub const MAX_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(pub [u8; 32]);

#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub source: DeviceId,
    pub version: u64,
    pub destination: DeviceId,
    pub text: String,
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
    Busy,
    Exhausted,
}

struct Pending {
    id: Prepared,
    source: DeviceId,
    version: u64,
    destination: DeviceId,
    focus_generation: u64,
    local_generation: u64,
    text: String,
}

/// One serialized clipboard coordinator. Focus and local-copy generations are
/// monotonic; callers should use fresh state after process restart.
pub struct Clipboard {
    trusted: BTreeSet<DeviceId>,
    focused: Option<DeviceId>,
    focus_generation: u64,
    local_generation: u64,
    local_permission: bool,
    remote_permission: bool,
    paused: bool,
    max_bytes: usize,
    versions: BTreeMap<DeviceId, u64>,
    pending: Option<Pending>,
    next_prepared: u64,
    received_echo: Option<(DeviceId, u64)>,
}

impl Clipboard {
    pub fn new(trusted: impl IntoIterator<Item = DeviceId>, max_bytes: usize) -> Option<Self> {
        if max_bytes == 0 || max_bytes > MAX_TEXT_BYTES {
            return None;
        }
        Some(Self {
            trusted: trusted.into_iter().collect(),
            focused: None,
            focus_generation: 0,
            local_generation: 0,
            local_permission: false,
            remote_permission: false,
            paused: false,
            max_bytes,
            versions: BTreeMap::new(),
            pending: None,
            next_prepared: 0,
            received_echo: None,
        })
    }

    /// Add a peer only after the pairing layer has authenticated it.
    pub fn trust(&mut self, device: DeviceId) {
        self.trusted.insert(device);
    }

    /// Revocation invalidates offers involving the peer and clears its focus.
    pub fn revoke(&mut self, device: DeviceId) -> Result<(), Reject> {
        self.trusted.remove(&device);
        let was_focused = self.focused == Some(device);
        if was_focused {
            self.focused = None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.source == device || p.destination == device)
        {
            self.pending = None;
        }
        if self
            .received_echo
            .is_some_and(|(source, _)| source == device)
        {
            self.received_echo = None;
        }
        if was_focused {
            self.focus_generation = self
                .focus_generation
                .checked_add(1)
                .ok_or(Reject::Exhausted)?;
        }
        Ok(())
    }

    pub fn set_permissions(&mut self, local: bool, remote: bool) {
        self.local_permission = local;
        self.remote_permission = remote;
        if !local || !remote {
            self.pending = None;
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.pending = None;
        }
    }

    /// Selecting a different destination invalidates every prepared offer.
    pub fn focus(&mut self, destination: Option<DeviceId>) -> Result<(), Reject> {
        if destination.is_some_and(|id| !self.trusted.contains(&id)) {
            return Err(Reject::Untrusted);
        }
        if destination != self.focused {
            self.focus_generation = self
                .focus_generation
                .checked_add(1)
                .ok_or(Reject::Exhausted)?;
            self.focused = destination;
            self.pending = None;
        }
        Ok(())
    }

    /// Call for every locally-originated copy, even if content is unchanged.
    /// This invalidates staged remote content before it can overwrite the copy.
    pub fn local_copy(&mut self) -> Result<(), Reject> {
        self.local_generation = self
            .local_generation
            .checked_add(1)
            .ok_or(Reject::Exhausted)?;
        self.pending = None;
        self.received_echo = None;
        Ok(())
    }

    /// Admit and stage one authenticated offer. Newer versions supersede older
    /// ones from the same origin even if the newer offer is later cancelled.
    pub fn prepare(&mut self, offer: Offer) -> Result<Prepared, Reject> {
        if !self.trusted.contains(&offer.source) || !self.trusted.contains(&offer.destination) {
            return Err(Reject::Untrusted);
        }
        if self.paused {
            return Err(Reject::Paused);
        }
        if !self.local_permission || !self.remote_permission {
            return Err(Reject::Permission);
        }
        if self.focused.is_none() {
            return Err(Reject::NoFocus);
        }
        if self.focused != Some(offer.destination) {
            return Err(Reject::NoFocus);
        }
        if offer.text.len() > self.max_bytes {
            return Err(Reject::TooLarge);
        }
        if self
            .versions
            .get(&offer.source)
            .is_some_and(|v| offer.version <= *v)
        {
            return Err(Reject::Stale);
        }
        let id = Prepared(self.next_prepared.checked_add(1).ok_or(Reject::Exhausted)?);
        self.next_prepared = id.0;
        self.versions.insert(offer.source, offer.version);
        self.pending = Some(Pending {
            id,
            source: offer.source,
            version: offer.version,
            destination: offer.destination,
            focus_generation: self.focus_generation,
            local_generation: self.local_generation,
            text: offer.text,
        });
        Ok(id)
    }

    /// Recheck admission immediately before synchronous clipboard publication.
    /// Callback errors consume the offer because the OS write may be uncertain.
    pub fn apply<E>(
        &mut self,
        prepared: Prepared,
        publish: impl FnOnce(&str) -> Result<(), E>,
    ) -> Result<bool, E> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(false);
        };
        // A stale token must not consume a newer staged offer.
        if pending.id != prepared {
            return Ok(false);
        }
        let Some(p) = self.pending.take() else {
            return Ok(false);
        };
        if p.id != prepared
            || self.paused
            || !self.local_permission
            || !self.remote_permission
            || !self.trusted.contains(&p.source)
            || !self.trusted.contains(&p.destination)
            || self.focused != Some(p.destination)
            || self.focus_generation != p.focus_generation
            || self.local_generation != p.local_generation
        {
            return Ok(false);
        }
        publish(&p.text)?;
        self.received_echo = Some((p.source, p.version));
        Ok(true)
    }

    /// Clipboard watchers can suppress the update just applied from this peer.
    pub fn is_received_echo(&self, source: DeviceId, version: u64) -> bool {
        self.received_echo == Some((source, version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: DeviceId = DeviceId([1; 32]);
    const B: DeviceId = DeviceId([2; 32]);

    fn coordinator() -> Clipboard {
        let mut state = Clipboard::new([A, B], 64).unwrap();
        state.focus(Some(B)).unwrap();
        state.set_permissions(true, true);
        state
    }

    fn offer(version: u64, text: &str) -> Offer {
        Offer {
            source: A,
            version,
            destination: B,
            text: text.into(),
        }
    }

    #[test]
    fn stale_apply_does_not_discard_newer_offer() {
        let mut state = coordinator();
        let a = state.prepare(offer(1, "first")).unwrap();
        let b = state.prepare(offer(2, "second")).unwrap();
        assert!(!state.apply(a, |_| Ok::<_, ()>(())).unwrap());
        let mut published = String::new();
        assert!(state
            .apply(b, |text| {
                published = text.into();
                Ok::<_, ()>(())
            })
            .unwrap());
        assert_eq!(published, "second");
    }

    #[test]
    fn local_copy_permission_revocation_and_peer_revocation_invalidate() {
        for mutation in 0..3 {
            let mut state = coordinator();
            let token = state.prepare(offer(1, "staged")).unwrap();
            match mutation {
                0 => state.local_copy().unwrap(),
                1 => state.set_permissions(false, true),
                _ => state.revoke(A).unwrap(),
            }
            let mut published = false;
            assert!(!state
                .apply(token, |_| {
                    published = true;
                    Ok::<_, ()>(())
                })
                .unwrap());
            assert!(!published);
        }
    }
}
