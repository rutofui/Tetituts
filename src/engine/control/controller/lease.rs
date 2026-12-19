//! Outbound leases, peer input queues and lease outcomes.

use super::*;
use crate::control_session::{LeaseEvent as LE, Out};
use crate::link::SendError;
use crate::router::LeaseEvent as RLease;
use crate::shared::{hard_deny, hard_end, Belief};
use std::sync::mpsc::TryRecvError;

impl Ctl {
    /// Laporkan hasil lease `cur` ke aktor dan, untuk peer bersama, ke keyakinan
    /// (keras vs sementara: `hard_end`/`hard_deny`; tenggat lokal = keras).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::engine::control) fn report(
        ev: &EvTx,
        belief: &mut Shared,
        shared: bool,
        edge_request: bool,
        peer: DeviceId,
        gen: u64,
        (req, purpose): (u64, LeasePurpose),
        outcome: LeaseOutcome,
        now: Instant,
    ) {
        // Lease Broadcast ke peer bersama tetap lease klasik: Notice dan
        // pengeluaran anggota jalan, keyakinan tidak disentuh.
        let shared = shared && !matches!(purpose, LeasePurpose::Broadcast { .. });
        let quiet = edge_request
            || purpose == LeasePurpose::Follow
            || (shared && !matches!(outcome, LeaseOutcome::Denied(_)));
        ev.ctl(CtlEvent::LeaseOutcome {
            peer,
            gen,
            req,
            outcome,
            quiet,
        });
        if shared {
            let hard = match outcome {
                LeaseOutcome::Granted => return,
                LeaseOutcome::Denied(why) => hard_deny(why),
                LeaseOutcome::Expired => true,
                LeaseOutcome::Ended(why) => hard_end(why),
            };
            belief.on_follow_ended(peer, hard, now);
        }
    }

    pub(super) fn request_lease(
        &mut self,
        peer: DeviceId,
        req: u64,
        purpose: LeasePurpose,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        if self.fence.is_some() || self.control_blocked() {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Denied(DenyReason::Busy),
            });
            return;
        }
        let Some(p) = self.peers.get_mut(&peer) else {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Denied(DenyReason::Unsupported),
            });
            return;
        };
        p.want = Some((req, purpose));
        let out = p.lease.request(now, purpose);
        self.handle_out(peer, out, now, q);
    }

    /// Kirim isi `Out` berurutan ke mux peer lalu terjemahkan `events`
    /// `ControllerLease` menjadi masukan router dan event aktor.
    pub(super) fn handle_out(
        &mut self,
        peer: DeviceId,
        out: Out,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        if out
            .msgs()
            .any(|m| matches!(m, Message::LeaseRequest { .. }))
        {
            p.cur = p.want.take();
        }
        let gen = p.gen;
        let shared = self.shared && p.shared;
        let mut overflow = false;
        for o in &out.send {
            let r = match o {
                Outbound::Frame(f) => p.mux.send_frame(*f),
                Outbound::Msg(m) => p.mux.send_msg(m.clone()),
            };
            overflow |= matches!(r, Err(SendError::Overflow | SendError::Backpressure));
        }
        let belief = &mut self.belief;
        let mut outcome = |ev: &EvTx, cur: (u64, LeasePurpose), o: LeaseOutcome| {
            // Router still needs stray grants to return the lease, but an old
            // denial or timeout must not evict a new selection of this peer.
            if matches!(cur.1, LeasePurpose::Broadcast { .. })
                && !self.router.broadcast_request(peer, cur.0)
            {
                return;
            }
            Self::report(
                ev,
                belief,
                shared,
                self.edges.requested(cur.0),
                peer,
                gen,
                cur,
                o,
                now,
            );
        };
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    if let Some(cur @ (req, _)) = p.cur {
                        lat(&self.latency, Some(id), LatencyEvent::Granted, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Granted,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Granted);
                    }
                }
                LE::Ended { id, why } => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Ended(why),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Ended(why));
                    }
                    self.members.remove(&peer);
                }
                LE::Denied { why } => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(why),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Denied(why));
                    }
                }
                LE::Expired(_) => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        lat(&self.latency, None, LatencyEvent::Expired, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Expired);
                    }
                    self.members.remove(&peer);
                }
                LE::CloseConnection => {
                    self.ev.ctl(CtlEvent::LinkFault {
                        peer,
                        gen,
                        fault: LinkFault::Redial,
                    });
                    // Permintaan yang ditahan tidak akan pernah terkirim.
                    if let Some(cur @ (req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Expired);
                    }
                }
                LE::Held => {}
                LE::Busy => {
                    if let Some(cur @ (req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(DenyReason::Busy),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Denied(DenyReason::Busy));
                    }
                }
                LE::ApplyFailed(_) | LE::ReleaseFailed(_) => {}
            }
        }
        if overflow {
            self.overflow(peer, now, q);
        }
    }

    /// Router meminta mengakhiri lease `req` ke `peer`.
    pub(super) fn end_lease(&mut self, peer: DeviceId, req: u64, now: Instant) {
        // Anggota Broadcast: router menaruh `Up` terakhir di antreannya tepat sebelum
        // `EndLease`; kirim dulu agar tuts di tujuan dilepas, bukan menunggu masa lease.
        if self.members.get(&peer).is_some_and(|(id, _)| *id == req) {
            let (_, queue) = self
                .members
                .remove(&peer)
                .expect("matching Broadcast member");
            if let Some(id) = self.peers.get(&peer).and_then(|p| p.lease.active_id()) {
                let mux = &self.peers[&peer].mux;
                while let Ok(input) = queue.try_recv() {
                    if mux.send_input(id, input).is_err() {
                        break;
                    }
                }
            }
        }
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        if p.want.is_some_and(|(pending, _)| pending == req) {
            p.want = None;
            p.lease.cancel_queued();
            return;
        }
        let Some(cur) = p.cur.filter(|(r, _)| *r == req) else {
            return;
        };
        let was_active = p.lease.active_id();
        let out = p.lease.end(now);
        p.cur = None;
        if let Some(id) = was_active {
            p.ending = Some((id, cur));
        }
        // `End` (bila ada) hanya upaya terbaik.
        for o in &out.send {
            if let Outbound::Frame(f) = o {
                let _ = p.mux.send_frame(*f);
            }
        }
    }

    /// Antrean tinggi mux penuh (aturan 5): akhiri lease peer itu, laporkan
    /// `Expired` ke router (fokus kembali lokal / anggota Broadcast dikeluarkan).
    fn overflow(&mut self, peer: DeviceId, now: Instant, q: &mut VecDeque<RouterIn>) {
        self.members.remove(&peer);
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        let out = p.lease.end(now);
        for o in &out.send {
            if let Outbound::Frame(f) = o {
                let _ = p.mux.send_frame(*f);
            }
        }
        p.ending = None;
        let gen = p.gen;
        let shared = self.shared && p.shared;
        if let Some(cur @ (req, _)) = p.cur.take().or_else(|| p.want.take()) {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Expired,
            });
            let expired = LeaseOutcome::Expired;
            Self::report(
                &self.ev,
                &mut self.belief,
                shared,
                self.edges.requested(cur.0),
                peer,
                gen,
                cur,
                expired,
                now,
            );
        }
        self.ev.ctl(CtlEvent::LinkFault {
            peer,
            gen,
            fault: LinkFault::Overflow,
        });
    }

    pub(super) fn send_input(
        &mut self,
        peer: DeviceId,
        input: Input,
        entry: bool,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) -> bool {
        let Some(p) = self.peers.get(&peer) else {
            return false;
        };
        // Lease sudah mati (router akan segera diberi tahu): jangan kirim.
        let Some(id) = p.lease.active_id() else {
            return false;
        };
        #[cfg(feature = "dev-hooks")]
        if let Some(log) = &self.latency {
            let n = if entry { 0 } else { self.routing_capture };
            let trace = crate::link::InputTrace {
                log: log.clone(),
                first: n,
                last: n,
                count: u64::from(n != 0),
            };
            let result = p.mux.send_traced_input(id, input, entry, trace);
            if matches!(result, Err(SendError::Overflow | SendError::Backpressure)) {
                self.overflow(peer, now, q);
            }
            return result.is_ok();
        }
        let result = if entry {
            p.mux.send_entry_input(id, input)
        } else {
            p.mux.send_input(id, input)
        };
        match result {
            Err(SendError::Overflow | SendError::Backpressure) => self.overflow(peer, now, q),
            Ok(()) | Err(SendError::Closed) => {}
        }
        result.is_ok()
    }

    /// Kuras antrean anggota Broadcast (aturan 6): anggota lambat dikeluarkan
    /// tanpa menahan yang lain.
    pub(super) fn drain_members(&mut self, now: Instant, q: &mut VecDeque<RouterIn>) {
        if self.members.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        let mut slow = Vec::new();
        for (peer, (_, queue)) in &self.members {
            let Some(p) = self.peers.get(peer) else {
                gone.push(*peer);
                continue;
            };
            loop {
                match queue.try_recv() {
                    Ok(input) => {
                        let Some(id) = p.lease.active_id() else {
                            continue;
                        };
                        match p.mux.send_input(id, input) {
                            Ok(()) => {}
                            Err(SendError::Closed) => break,
                            Err(_) => {
                                slow.push(*peer);
                                break;
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        gone.push(*peer);
                        break;
                    }
                }
            }
        }
        for peer in gone {
            self.members.remove(&peer);
        }
        for peer in slow {
            self.overflow(peer, now, q);
        }
    }

    pub(super) fn on_lease(
        &mut self,
        peer: DeviceId,
        gen: u64,
        item: LeaseItem,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        if let LeaseItem::Msg(Message::Holder { holder, epoch }) = item {
            // Keyakinan pemegang dari peer bersama pada sesi yang masih berlaku.
            if self.is_shared(peer) && self.peers[&peer].gen == gen {
                let acts = self
                    .belief
                    .on_holder_msg(peer, Belief { epoch, holder }, now);
                self.act(acts, q);
            }
            return;
        }
        let shared = self.is_shared(peer);
        let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) else {
            return;
        };
        if let LeaseItem::Msg(Message::LeaseEnded { id, why }) = &item {
            if let Some((eid, cur @ (req, _))) = p.ending {
                if eid == *id {
                    // Pengakuan atas `End` kita: `ControllerLease` mengabaikannya
                    // (sudah Idle), router (A -> B) justru menunggunya.
                    p.ending = None;
                    lat(&self.latency, Some(eid), LatencyEvent::Ended, req);
                    q.push_back(RouterIn::Lease {
                        peer,
                        req,
                        event: RLease::Ended(*why),
                    });
                    let ended = LeaseOutcome::Ended(*why);
                    if matches!(cur.1, LeasePurpose::Broadcast { .. })
                        && !self.router.broadcast_request(peer, req)
                    {
                        // The actor must retire the old lease by request ID.
                        // It must not report an eviction in a newer Broadcast.
                        self.ev.ctl(CtlEvent::LeaseOutcome {
                            peer,
                            gen,
                            req,
                            outcome: ended,
                            quiet: true,
                        });
                    } else {
                        Self::report(
                            &self.ev,
                            &mut self.belief,
                            shared,
                            false,
                            peer,
                            gen,
                            cur,
                            ended,
                            now,
                        );
                    }
                }
            }
        }
        let out = match item {
            LeaseItem::Frame(f) => p.lease.on_frame(f, now),
            LeaseItem::Msg(m) => p.lease.on_message(&m, now),
        };
        self.handle_out(peer, out, now, q);
    }
}
