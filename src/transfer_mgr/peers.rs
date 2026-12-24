//! Session changes, permission checks and suspension of direct transfers.

use super::{
    offer_msg, receive_allowed, send_allowed, Arc, AtomicBool, CancelReason, CleanupReason,
    DeviceId, Duration, Effect, Instant, JobFlags, OfferId, Ordering, PeerEnv, Phase, Role,
    TransferMgr, TransferState, Xfer, ANSWER_TIMEOUT,
};

impl TransferMgr {
    /// Perbarui keadaan `peer` (izin, rute, lease, koneksi). Menangani, berurutan:
    /// pencabutan izin (transfer yang tak lagi sah dibatalkan, termasuk yang
    /// `Suspended` atau menunggu penerbitan), bendera token bucket, putus
    /// (`connected` true -> false: penangguhan atau gagal) dan tersambung
    /// kembali (false -> true: pengirim mengirim ulang `TransferOffer` untuk
    /// tawaran `Suspended`).
    pub fn set_peer(&mut self, now: Instant, peer: DeviceId, env: PeerEnv) -> Vec<Effect> {
        let mut out = Vec::new();
        let was = self.peers.insert(peer, env.clone());
        let was_connected = was.is_some_and(|e| e.connected);
        self.enforce_perms(now, Some(peer), &mut out);
        // A connection change can arrive before the scheduled timeout. Do not
        // replace an expired deadline with a new suspension or answer timeout.
        if was_connected != env.connected
            && self
                .xfers
                .values()
                .any(|x| x.involves(peer) && x.deadline.is_some_and(|deadline| now >= deadline))
        {
            out.extend(self.tick(now));
        }
        for x in self.xfers.values().filter(|x| !x.is_terminal()) {
            let egress = match x.role {
                Role::Out => Some(x.peer),
                Role::Relay => x.peer2,
                Role::In => None,
            };
            if egress == Some(peer) {
                x.flags.throttle.store(env.lease_active, Ordering::SeqCst);
            }
        }
        if was_connected && !env.connected {
            self.on_disconnect(now, peer, &mut out);
        } else if !was_connected && env.connected {
            self.on_connect(now, peer, &mut out);
        }
        out
    }

    /// Sesi kendali ke `peer` hilang (setara `set_peer` dengan `connected: false`).
    pub fn peer_gone(&mut self, now: Instant, peer: DeviceId) -> Vec<Effect> {
        let Some(mut env) = self.peers.get(&peer).cloned() else {
            return Vec::new();
        };
        env.connected = false;
        self.set_peer(now, peer, env)
    }

    /// Kepercayaan `peer` dicabut/peer dihapus: semua tawaran peer itu (termasuk
    /// `Suspended`) dibersihkan dengan `TransferCancel{Revoked}` dan hasil
    /// terminal tersimpan dibuang.
    pub fn peer_revoked(&mut self, now: Instant, peer: DeviceId) -> Vec<Effect> {
        let mut out = Vec::new();
        self.peers.remove(&peer);
        let offers: Vec<OfferId> = self
            .xfers
            .values()
            .filter(|x| !x.is_terminal() && x.involves(peer))
            .map(|x| x.offer)
            .collect();
        for o in offers {
            self.revoke(now, o, &mut out);
        }
        self.terminals.retain(|(p, _), _| *p != peer);
        out
    }

    pub(super) fn renew_flags(&mut self, offer: OfferId) {
        if let Some(x) = self.xfers.get_mut(&offer) {
            x.flags.cancel.store(true, Ordering::SeqCst);
            x.flags = JobFlags {
                cancel: Arc::new(AtomicBool::new(false)),
                throttle: x.flags.throttle.clone(),
                attempt: x.flags.attempt + 1,
            };
            x.claimed = [false; 2];
            x.setup = None;
        }
    }

    /// `Suspended` (transfer langsung): staging dan slot dipertahankan.
    pub(super) fn suspend(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.renew_flags(offer);
        let retain = Duration::from_secs(self.limits.suspend_retain_secs);
        if let Some(x) = self.xfers.get_mut(&offer) {
            x.phase = Phase::Suspended;
            x.deadline = Some(now + retain);
        }
        self.emit(now, offer, true, out);
    }

    /// Pengirim mengirim ulang `TransferOffer` dengan OfferId yang sama.
    pub(super) fn resume_out(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        if !self.offer_allowed(offer) {
            self.revoke(now, offer, out);
            return;
        }
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Offered;
        x.deadline = Some(now + ANSWER_TIMEOUT);
        let (peer, msg) = (x.peer, offer_msg(x));
        out.push(Effect::Send { peer, msg });
        self.emit(now, offer, true, out);
    }

    fn on_disconnect(&mut self, now: Instant, peer: DeviceId, out: &mut Vec<Effect>) {
        let mut list: Vec<(u64, OfferId, Role, Phase)> = self
            .xfers
            .values()
            .filter(|x| !x.is_terminal() && x.involves(peer))
            .map(|x| (x.seq, x.offer, x.role, x.phase))
            .collect();
        list.sort_unstable_by_key(|t| t.0);
        for (_, offer, role, phase) in list {
            let relayed = self.xfers[&offer].relayed();
            match (role, phase) {
                // Once verified, local publication no longer depends on the link.
                (Role::In, Phase::Verified | Phase::Publishing | Phase::Conflict) => {}
                // A relayed offer belongs to one session, including queued and
                // hashing work at the sender and unfinished staging at the receiver.
                _ if relayed => self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "relay_broken".into(),
                    },
                    CleanupReason::Failed,
                    Some(CancelReason::PeerGone),
                    Some(peer),
                    out,
                ),
                (
                    Role::Out,
                    Phase::Offered
                    | Phase::Preparing
                    | Phase::Accepted
                    | Phase::Running
                    | Phase::Verified,
                ) => self.suspend(now, offer, out),
                (Role::In, Phase::Accepted | Phase::Running) => self.suspend(now, offer, out),
                (Role::In, Phase::AwaitUser | Phase::Preparing) => self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "peer_gone".into(),
                    },
                    CleanupReason::Failed,
                    None,
                    None,
                    out,
                ),
                // Verified/Publishing/Conflict (penerima), Queued/Manifesting
                // (pengirim): berlanjut; hasil terminal tersimpan melayani resume.
                _ => {}
            }
        }
    }

    fn on_connect(&mut self, now: Instant, peer: DeviceId, out: &mut Vec<Effect>) {
        let mut list: Vec<(u64, OfferId)> = self
            .xfers
            .values()
            .filter(|x| x.role == Role::Out && x.peer == peer && x.phase == Phase::Suspended)
            .map(|x| (x.seq, x.offer))
            .collect();
        list.sort_unstable();
        for (_, offer) in list {
            self.resume_out(now, offer, out);
        }
    }

    fn enforce_perms(&mut self, now: Instant, peer: Option<DeviceId>, out: &mut Vec<Effect>) {
        let bad: Vec<OfferId> = self
            .xfers
            .values()
            .filter(|x| !x.is_terminal() && peer.is_none_or(|p| x.involves(p)))
            .filter(|x| !self.allowed(x))
            .map(|x| x.offer)
            .collect();
        for o in bad {
            self.revoke(now, o, out);
        }
    }

    pub(super) fn revoke(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: "revoked".into(),
            },
            CleanupReason::Revoked,
            Some(CancelReason::Revoked),
            None,
            out,
        );
    }

    /// Cabut tanpa `TransferCancel` (peer sudah dijawab dengan penolakan).
    pub(super) fn revoke_quiet(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: "revoked".into(),
            },
            CleanupReason::Revoked,
            None,
            None,
            out,
        );
    }

    fn allowed(&self, x: &Xfer) -> bool {
        let p = |d: DeviceId| self.peers.get(&d).map(|e| e.perms);
        match x.role {
            Role::Out => self.peers.get(&x.peer).is_some_and(|e| {
                send_allowed(&e.perms, x.purpose)
                    && (x.destination == x.peer || (e.peer_is_controller && e.perms.control))
            }),
            Role::In => p(x.peer).is_some_and(|m| receive_allowed(&m, x.purpose)),
            Role::Relay => {
                p(x.peer).is_some_and(|m| receive_allowed(&m, x.purpose))
                    && x.peer2
                        .and_then(p)
                        .is_some_and(|m| send_allowed(&m, x.purpose))
            }
        }
    }

    pub(super) fn offer_allowed(&self, offer: OfferId) -> bool {
        self.xfers.get(&offer).is_some_and(|x| self.allowed(x))
    }
}
