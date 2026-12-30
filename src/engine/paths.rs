//! One input session per peer. Other transports run only the mux keepalive
//! and standby/1 selection protocol until the new session exchanges Hello.
//! Under crossed dials both ends prefer the same (smaller) initiator. The
//! smaller device ID alone selects a path, independently of who dialed it.

use super::sessions::SessionLink;
use super::*;
use crate::ble_link::BleLink;
use crate::link::Inbound;
use crate::proto::{RouteSwitch, PROTO_VERSION};
use crate::routes::{self, RouteSource};
use std::collections::HashMap;

const POLL: Duration = Duration::from_millis(200);
const SWITCH_TIMEOUT: Duration = Duration::from_secs(3);
const SETTLE: Duration = Duration::from_secs(8);
const FLAP_PAUSE: Duration = Duration::from_secs(30);

/// An EWMA of RTT and absolute variation, in microseconds. Never compare
/// a new candidate based on a single fast reply, or count a poll as a reply.
#[derive(Default)]
struct Quality {
    seq: u32,
    consecutive: u8,
    rtt: u32,
    jitter: u32,
    missed: u8,
}

impl Quality {
    fn sample(&mut self, (seq, micros): (u32, u32)) {
        if self.seq == seq {
            return;
        }
        self.seq = seq;
        if micros == 0 {
            self.consecutive = 0;
            self.missed = self.missed.saturating_add(1);
            return;
        }
        let us = micros.min(6_000_000);
        if self.rtt == 0 {
            self.rtt = us;
        } else {
            self.jitter = (self.jitter * 3 + us.abs_diff(self.rtt)) / 4;
            self.rtt = (self.rtt * 3 + us) / 4;
        }
        self.missed = 0;
        self.consecutive = self.consecutive.saturating_add(1);
    }

    fn score(&self, kind: RouteKind, direct: Option<bool>) -> u32 {
        // Small transport costs break near ties in favour of greater
        // throughput. A sufficiently slow or erratic LAN can still lose.
        let cost = match kind {
            RouteKind::Lan | RouteKind::Loopback => 0,
            RouteKind::Tailscale if direct == Some(false) => 12_000,
            RouteKind::Tailscale => 5_000,
            RouteKind::Ble => 25_000,
        };
        self.rtt + self.jitter * 2 + cost + u32::from(self.missed) * 250_000
    }

    fn beats(&self, score: u32, active: &Self, current: u32) -> bool {
        self.consecutive >= 2
            && active.seq != 0
            && (active.missed >= 2
                || (active.consecutive >= 2 && score + (current / 5).max(2_000) < current))
    }
}

struct Pending {
    target: RouteTarget,
    attempt: net::DialAttempt,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.attempt.stop_retries();
    }
}

#[derive(Default)]
struct Retry {
    pending: Option<Pending>,
    next: Option<Instant>,
    failures: u32,
    legacy: Option<(RouteTarget, Quality)>,
}

impl Retry {
    fn failed(&mut self, now: Instant) {
        self.pending = None;
        self.legacy = None;
        self.failures = self.failures.saturating_add(1);
        self.next = Some(now + Duration::from_secs(3 << (self.failures - 1).min(3)));
    }

    /// A handshake succeeded. The failures stay until [`Retry::answered`], since
    /// the other computer can still close the link, for example because it turned
    /// off automatic connections. Forgetting them here would redial it forever.
    fn connected(&mut self) {
        self.pending = None;
        self.next = None;
        self.legacy = None;
    }

    /// The other computer answered a keepalive on the spare link.
    fn answered(&mut self) {
        self.failures = 0;
    }
}

struct Spare {
    kind: RouteKind,
    target: Option<RouteTarget>,
    remote: Option<SocketAddr>,
    ble: Option<BleLink>,
    link: SessionLink,
    quality: Quality,
    requested: Option<Instant>,
    better_since: Option<u32>,
}

impl Spare {
    fn signal(&self, action: RouteSwitch) -> bool {
        self.link.mux.send_msg(Message::RouteSwitch(action)).is_ok()
    }
}

#[derive(Default)]
pub(super) struct Paths {
    spares: Vec<Spare>,
    retry: HashMap<RouteKind, Retry>,
    active: Quality,
    poll_at: Option<Instant>,
    settle_until: Option<Instant>,
    lost_until: Option<Instant>,
    notify_loss: bool,
    pub(super) failed: Option<RouteKind>,
}

impl Paths {
    pub(super) fn ready(&self) -> Vec<RouteKind> {
        self.spares
            .iter()
            .filter(|s| s.quality.consecutive > 0)
            .map(|s| s.kind)
            .collect()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.poll_at
    }

    pub(super) fn recovering(&self) -> bool {
        self.lost_until.is_some()
    }

    pub(super) fn needs_radio(&self, known: bool) -> bool {
        !self.spares.iter().any(|s| s.kind == RouteKind::Ble)
            && self.retry.get(&RouteKind::Ble).map_or(!known, |r| {
                r.pending.is_none() && (!known || r.failures > 0)
            })
    }

    pub(super) fn new_control(&mut self) {
        *self = Self {
            settle_until: self.settle_until,
            ..Self::default()
        };
    }

    pub(super) fn online(&mut self, now: Instant) {
        self.poll_at = Some(now + POLL);
        self.lost_until = None;
        self.failed = None;
        self.notify_loss = false;
        self.active = Quality::default();
    }

    pub(super) fn transport_lost(
        &mut self,
        now: Instant,
        kind: Option<RouteKind>,
        lived: Duration,
    ) {
        self.retry.clear();
        self.failed = kind;
        self.settle_until = Some(now + if lived < SETTLE { FLAP_PAUSE } else { SETTLE });
        self.spares.retain(|s| s.link.mux.binding().is_alive());
        self.lost_until = (!self.spares.is_empty()).then_some(now + SWITCH_TIMEOUT);
        self.notify_loss = self.recovering();
        self.poll_at = self.lost_until.map(|_| now);
    }

    fn check_spares(
        &mut self,
        now: Instant,
        leader: bool,
        busy: bool,
        ble: bool,
        active: Option<RouteKind>,
    ) -> Option<(Spare, Option<Message>)> {
        let mut i = 0;
        while i < self.spares.len() {
            let s = &mut self.spares[i];
            s.quality.sample(s.link.mux.rtt_sample());
            if s.quality.consecutive > 0 {
                if let Some(retry) = self.retry.get_mut(&s.kind) {
                    retry.answered();
                }
            }
            let usable = (s.kind != RouteKind::Ble || ble)
                && s.link.mux.binding().is_alive()
                && s.requested.is_none_or(|at| now < at + SWITCH_TIMEOUT);
            // Never forward input, offers, or ordinary messages from a spare.
            // A follower's first Hello is the acknowledgement of a selection.
            let keep = usable
                && match s.link.inbound.try_recv() {
                    Ok(Inbound::Msg(Message::RouteSwitch(RouteSwitch::ActiveLost(kind))))
                        if leader =>
                    {
                        // The same loss can be reported on several spares. A
                        // delayed report must not displace the new session.
                        self.notify_loss |= active == Some(kind);
                        true
                    }
                    Ok(Inbound::Msg(Message::RouteSwitch(RouteSwitch::Busy)))
                        if leader && s.requested.is_some() =>
                    {
                        self.settle_until = Some(now + Duration::from_secs(2));
                        s.requested = None;
                        true
                    }
                    Ok(Inbound::Msg(Message::RouteSwitch(
                        action @ (RouteSwitch::Upgrade | RouteSwitch::Failover),
                    ))) if !leader => {
                        if action == RouteSwitch::Upgrade && busy && self.lost_until.is_none() {
                            s.signal(RouteSwitch::Busy)
                        } else {
                            return Some((self.spares.swap_remove(i), None));
                        }
                    }
                    Ok(Inbound::Msg(
                        hello @ Message::Hello {
                            version: PROTO_VERSION,
                            ..
                        },
                    )) if leader && s.requested.is_some() => {
                        return Some((self.spares.swap_remove(i), Some(hello)));
                    }
                    Err(mpsc::TryRecvError::Empty) => true,
                    _ => false,
                };
            if keep {
                i += 1;
            } else {
                self.retry.entry(s.kind).or_default().failed(now);
                self.spares.swap_remove(i);
            }
        }
        None
    }

    fn choose(
        &mut self,
        net: &Net,
        now: Instant,
        leader: bool,
        busy: bool,
        active: Option<api::PeerRoute>,
    ) {
        if !leader {
            if self.notify_loss {
                if let Some(kind) = self.failed {
                    for s in &self.spares {
                        s.signal(RouteSwitch::ActiveLost(kind));
                    }
                }
                self.notify_loss = false;
            }
            return;
        }
        let lost = self.notify_loss || self.recovering();
        if self.spares.iter().any(|s| s.requested.is_some())
            || (!lost && (busy || self.settle_until.is_some_and(|t| t > now)))
        {
            return;
        }
        let current = active.map(|r| self.active.score(r.kind, r.direct));
        let best = self
            .spares
            .iter_mut()
            .filter_map(|s| {
                let score = s.quality.score(s.kind, net.direct_for(s.remote));
                if !lost {
                    if !current.is_some_and(|v| s.quality.beats(score, &self.active, v)) {
                        s.better_since = None;
                        return None;
                    }
                    // Require the advantage to persist across another reply,
                    // unless the active path has already missed two replies.
                    if self.active.missed < 2
                        && *s.better_since.get_or_insert(s.quality.seq) == s.quality.seq
                    {
                        return None;
                    }
                }
                Some(((s.quality.consecutive == 0, score), s))
            })
            .min_by_key(|(rank, _)| *rank);
        if let Some((_, spare)) = best {
            let action = if lost {
                RouteSwitch::Failover
            } else {
                RouteSwitch::Upgrade
            };
            if spare.signal(action) {
                spare.requested = Some(now);
                self.notify_loss = false;
            } else {
                spare.link.mux.close();
            }
        }
    }

    fn probe(
        &mut self,
        net: &mut Net,
        peer: DeviceId,
        active: RouteKind,
        legacy: bool,
        now: Instant,
    ) {
        let mut targets = net.control_targets(peer);
        if !legacy
            && active != RouteKind::Ble
            && self
                .retry
                .get(&RouteKind::Ble)
                .is_none_or(|r| r.pending.is_none() && r.next.is_none_or(|t| t <= now))
        {
            if let Some(target) = net.take_ble_hint(peer) {
                targets.retain(|(t, _)| t != &target);
                targets.insert(0, (target, RouteSource::Ble));
            }
        }
        // One worker per missing transport, rotating among addresses after
        // failures. No speculative control dial against a legacy listener.
        for kind in [
            RouteKind::Lan,
            RouteKind::Loopback,
            RouteKind::Tailscale,
            RouteKind::Ble,
        ] {
            if kind == active
                || self.spares.iter().any(|s| s.kind == kind)
                || (kind == RouteKind::Ble && (legacy || net.ble_view().is_none()))
                || (legacy && !legacy_upgrade(active, kind))
            {
                continue;
            }
            let mut candidates = targets
                .iter()
                .filter(|(t, src)| routes::route_kind(t, *src) == kind);
            let count = candidates.clone().count();
            if count == 0 {
                continue;
            }
            let r = self.retry.entry(kind).or_default();
            if r.pending.is_some() || r.next.is_some_and(|t| t > now) {
                continue;
            }
            let index = if kind == RouteKind::Ble {
                0
            } else {
                r.failures as usize % count
            };
            let target = candidates.nth(index).unwrap().0.clone();
            if let Some(attempt) = net.dial_alternate(peer, target.clone(), legacy) {
                r.pending = Some(Pending { target, attempt });
            } else {
                r.failed(now);
            }
        }
    }
}

fn legacy_upgrade(active: RouteKind, kind: RouteKind) -> bool {
    match active {
        RouteKind::Ble => kind != RouteKind::Ble,
        RouteKind::Tailscale => matches!(kind, RouteKind::Lan | RouteKind::Loopback),
        _ => false,
    }
}

impl Engine {
    fn path_allowed(&self, peer: DeviceId) -> bool {
        !self.lifecycle.fenced()
            && !self.core.shutting_down
            && self.core.net.multi_route()
            && self.core.peers.get(&peer).is_some_and(|e| !e.dial.hold)
            && self
                .core
                .trust
                .get(&peer)
                .is_some_and(|p| !p.pending && p.options.auto_connect)
    }

    fn path_busy(&self, peer: DeviceId) -> bool {
        let c = &self.core;
        c.incoming.is_some_and(|(id, _, _)| id == peer)
            || c.outgoing.contains_key(&peer)
            || c.shared_incoming.contains_key(&peer)
            || c.focus == FocusView::Peer(peer)
            || c.broadcast.is_some()
            || c.drags.busy(self.now())
            || self.hooks.lifecycle_busy()
    }

    pub(super) fn manage_paths(&mut self, now: Instant) {
        if self.lifecycle.fenced() || self.core.shutting_down {
            for entry in self.core.peers.values_mut() {
                entry.paths = Paths::default();
            }
            return;
        }
        let peers: Vec<_> = self
            .core
            .peers
            .values()
            .filter(|e| {
                e.paths.poll_at.is_some_and(|at| at <= now)
                    || (e.paths.poll_at.is_none() && e.live.as_ref().is_some_and(|l| l.exposed))
            })
            .map(|e| e.id)
            .collect();
        for peer in peers {
            if !self.path_allowed(peer) {
                self.entry_mut(peer).paths = Paths::default();
                continue;
            }
            let busy = self.path_busy(peer);
            let leader = self.core.id < peer;
            let net = &mut self.core.net;
            let e = self.core.peers.get_mut(&peer).unwrap();
            let paths = &mut e.paths;
            paths.poll_at = Some(now + POLL);
            let before = paths.ready();
            let route = e.live.as_ref().filter(|s| s.exposed).and_then(|s| {
                paths.active.sample(s.mux.rtt_sample());
                net.socket_route(peer, s.remote)
            });
            if let Some((spare, first)) = paths.check_spares(
                now,
                leader,
                busy,
                net.ble_view().is_some(),
                route.map(|r| r.kind),
            ) {
                self.promote(peer, spare, first);
                continue;
            }
            let ready = paths.ready();
            if before != ready {
                self.core.snapshot.mark();
            }
            if paths
                .lost_until
                .is_some_and(|t| t <= now || paths.spares.is_empty())
            {
                let failed = paths.failed;
                paths.new_control();
                paths.failed = failed;
                continue;
            }
            paths.choose(net, now, leader, busy, route);
            if let Some(active) = route {
                let legacy = !e
                    .last_hello
                    .as_ref()
                    .is_some_and(|h| h.caps.contains(Caps::MULTI_ROUTE));
                if e.dial.inflight.is_none() && (!legacy || !busy) {
                    paths.probe(net, peer, active.kind, legacy, now);
                }
                // A confirmed spare must survive an app restart even if IP
                // stays up for the entire session. Never persist a scan alone.
                if !before.contains(&RouteKind::Ble) && ready.contains(&RouteKind::Ble) {
                    if let Some(target @ RouteTarget::Ble(_)) = paths
                        .spares
                        .iter()
                        .find(|s| s.kind == RouteKind::Ble)
                        .and_then(|s| s.target.clone())
                    {
                        if net.try_add_manual(peer, target).is_ok()
                            && self
                                .core
                                .trust
                                .get(&peer)
                                .is_some_and(|p| p.addresses != net.persisted_addresses(peer))
                            && self.commit_peers(None, None).is_err()
                        {
                            self.notice(
                                notice::STORE_FAILED,
                                "Could not save the Bluetooth address.",
                            );
                        }
                    }
                }
            } else if !paths.recovering() {
                paths.poll_at = None;
            }
        }
    }

    pub(super) fn accept_standby(&mut self, peer: DeviceId, conn: Connection, remote: SocketAddr) {
        let kind = self.core.net.incoming_kind(remote);
        self.park(
            peer,
            kind,
            None,
            net::Alternate::Standby {
                conn: Box::new(conn),
                remote: Some(remote),
                link: None,
            },
        );
    }

    fn park(
        &mut self,
        peer: DeviceId,
        kind: RouteKind,
        target: Option<RouteTarget>,
        result: net::Alternate,
    ) {
        let net::Alternate::Standby { conn, remote, link } = result else {
            return;
        };
        if !self.path_allowed(peer)
            || !conn.is_standby()
            || (kind == RouteKind::Ble && self.core.net.ble_view().is_none())
        {
            return;
        }
        if link.as_ref().is_some_and(BleLink::is_closed) {
            // Only our own attempt counts. An incoming link must not cancel it.
            if target.is_some() {
                let now = self.now();
                let paths = &mut self.entry_mut(peer).paths;
                paths.retry.entry(kind).or_default().failed(now);
            }
            return;
        }
        let Some(active) = self
            .core
            .exposed(&peer)
            .and_then(|l| self.core.net.socket_route(peer, l.remote))
        else {
            return;
        };
        let e = self.core.peers.get_mut(&peer).unwrap();
        if !e
            .last_hello
            .as_ref()
            .is_some_and(|h| h.caps.contains(Caps::MULTI_ROUTE))
            || active.kind == kind
        {
            return;
        }
        let paths = &mut e.paths;
        let duplicate = paths.spares.iter().position(|s| s.kind == kind);
        if let Some(i) = duplicate {
            let old = &paths.spares[i];
            if old.link.mux.binding().is_alive()
                && (old.requested.is_some()
                    || old.target.is_some() == target.is_some()
                    || target.is_some() != (self.core.id < peer))
            {
                return;
            }
        }
        let class = routes::route_class(kind, self.core.net.direct_for(remote));
        let Ok(session) = SessionLink::open(*conn, class, kind == RouteKind::Ble) else {
            paths
                .retry
                .entry(kind)
                .or_default()
                .failed(self.core.clock.now());
            return;
        };
        if let Some(i) = duplicate {
            paths.spares.swap_remove(i);
        }
        // Keep a possible crossed outbound handshake until the smaller
        // initiator wins at both ends.
        if target.is_some() || self.core.id > peer {
            if let Some(retry) = paths.retry.get_mut(&kind) {
                retry.connected();
            }
        }
        paths.spares.push(Spare {
            kind,
            target,
            remote,
            ble: link,
            link: session,
            quality: Quality::default(),
            requested: None,
            better_since: None,
        });
        self.core.cfg.diagnostics.record(Diagnostic::Connection {
            peer,
            event: ConnectionEvent::Standby(kind),
        });
    }

    pub(super) fn on_alternate(
        &mut self,
        peer: DeviceId,
        attempt: net::DialAttempt,
        result: Option<net::Alternate>,
    ) {
        if !self.path_allowed(peer) || self.core.exposed(&peer).is_none() {
            return;
        }
        let now = self.now();
        let e = self.core.peers.get_mut(&peer).unwrap();
        let Some((&kind, retry)) = e.paths.retry.iter_mut().find(|(_, r)| {
            r.pending
                .as_ref()
                .is_some_and(|p| p.attempt.same_as(&attempt))
        }) else {
            return;
        };
        let target = retry.pending.take().unwrap().target.clone();
        match result {
            None => retry.failed(now),
            Some(alt @ net::Alternate::Standby { remote, .. }) => {
                let actual = remote
                    .filter(|a| is_tailscale_addr(a.ip()))
                    .map_or(kind, |_| RouteKind::Tailscale);
                if actual != kind {
                    retry.failed(now);
                }
                self.park(peer, actual, Some(target), alt);
            }
            Some(net::Alternate::Legacy(elapsed)) => {
                if retry.legacy.as_ref().is_none_or(|(t, _)| *t != target) {
                    retry.legacy = Some((target.clone(), Quality::default()));
                }
                let quality = &mut retry.legacy.as_mut().unwrap().1;
                quality.sample((
                    quality.seq + 1,
                    elapsed.as_micros().clamp(1, 6_000_000) as u32,
                ));
                let live = e.live.as_ref().unwrap();
                let Some(active) = self.core.net.socket_route(peer, live.remote) else {
                    return;
                };
                let better = quality.beats(
                    quality.score(kind, None),
                    &e.paths.active,
                    e.paths.active.score(active.kind, active.direct),
                );
                retry.next =
                    Some(now + Duration::from_secs(if quality.consecutive < 3 { 2 } else { 12 }));
                if better
                    && e.dial.inflight.is_none()
                    && e.paths.settle_until.is_none_or(|t| now >= t)
                    && !self.path_busy(peer)
                {
                    self.upgrade_legacy(peer, target, kind);
                }
            }
        }
    }

    fn upgrade_legacy(&mut self, peer: DeviceId, target: RouteTarget, kind: RouteKind) {
        // Old versions treat a new control session from the same initiator as
        // a replacement. If their outgoing connection would win a crossed
        // dial, release it first, only after both verified checks passed.
        if self.core.id > peer && self.core.exposed(&peer).is_some_and(|l| !l.dialer_is_local) {
            self.end_session(peer, Some(ByeReason::Duplicate), CloseWhy::Local);
        }
        let now = self.now();
        let attempt = self.core.net.dial_upgrade(peer, target);
        let entry = self.entry_mut(peer);
        entry.dial.inflight = attempt;
        entry.paths.settle_until = Some(now + SETTLE);
        self.core.cfg.diagnostics.record(Diagnostic::Connection {
            peer,
            event: ConnectionEvent::Switching(kind),
        });
    }

    fn promote(&mut self, peer: DeviceId, mut spare: Spare, first: Option<Message>) {
        let now = self.now();
        let mut paths = std::mem::take(&mut self.entry_mut(peer).paths);
        paths.retry.clear();
        paths.lost_until = None;
        paths.poll_at = None;
        paths.failed = None;
        paths.notify_loss = false;
        for other in &mut paths.spares {
            other.better_since = None;
        }
        paths.settle_until = paths.settle_until.max(Some(now + SETTLE));
        // Preserve the other warm links, but retire the previous generation
        // and release all of its leases before exposing the new Hello.
        self.end_session(peer, None, CloseWhy::Local);
        self.entry_mut(peer).paths = paths;
        if let Some(link) = spare.ble {
            self.core.net.stage_ble(peer, link);
        }
        self.core
            .net
            .note_connected(peer, spare.target.as_ref(), spare.remote);
        self.core.cfg.diagnostics.record(Diagnostic::Connection {
            peer,
            event: ConnectionEvent::Switching(spare.kind),
        });
        spare.link.mux.activate_standby();
        self.start_session(peer, spare.link, spare.target, spare.remote, first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RouteKind::*;

    fn measured(ms: &[u32]) -> Quality {
        let mut q = Quality::default();
        for (i, ms) in ms.iter().enumerate() {
            q.sample((i as u32 + 1, ms * 1000));
        }
        q
    }

    #[test]
    fn path_ranking_uses_distinct_replies_variation_and_a_switch_margin() {
        let ble = measured(&[40, 41]);
        let mut lan = measured(&[2]);
        let wins = |q: &Quality| q.beats(q.score(Lan, None), &ble, ble.score(Ble, None));
        lan.sample((1, 2000));
        assert!(!wins(&lan), "the same keepalive cannot count twice");
        lan.sample((2, 3000));
        assert!(wins(&lan));
        lan.sample((3, 0));
        assert!(!wins(&lan));
        let steady = measured(&[9, 10, 9, 10]);
        let noisy = measured(&[3, 60, 4, 90]);
        assert!(steady.beats(
            steady.score(Tailscale, Some(true)),
            &noisy,
            noisy.score(Lan, None)
        ));
        assert!(!noisy.beats(
            noisy.score(Lan, None),
            &steady,
            steady.score(Tailscale, Some(true))
        ));
        assert!(!steady.beats(10_000, &steady, 11_000));
        assert!(ble.beats(ble.score(Ble, None), &measured(&[3, 0, 0]), 500_000));
        assert!(!ble.beats(ble.score(Ble, None), &measured(&[3, 0]), 250_000));
    }

    #[test]
    fn a_flapping_link_waits_longer_before_another_voluntary_switch() {
        let now = Instant::now();
        let mut paths = Paths::default();
        paths.transport_lost(now, Some(Lan), Duration::from_secs(1));
        assert_eq!(paths.settle_until, Some(now + FLAP_PAUSE));
        assert!(
            !paths.recovering(),
            "no spare, start normal dials immediately"
        );
        paths.new_control();
        paths.online(now);
        assert_eq!(paths.settle_until, Some(now + FLAP_PAUSE));
        paths.transport_lost(now, Some(Tailscale), Duration::from_secs(60));
        assert_eq!(paths.settle_until, Some(now + SETTLE));
        assert!(legacy_upgrade(Ble, Lan) && legacy_upgrade(Ble, Tailscale));
        assert!(legacy_upgrade(Tailscale, Lan) && !legacy_upgrade(Lan, Ble));
    }

    #[test]
    fn a_spare_link_that_never_answers_is_dialed_less_and_less_often() {
        let now = Instant::now();
        let mut retry = Retry::default();
        let mut wait = || {
            retry.connected();
            assert_eq!(retry.next, None);
            retry.failed(now);
            (retry.next.unwrap() - now).as_secs()
        };
        assert_eq!([wait(), wait(), wait(), wait(), wait()], [3, 6, 12, 24, 24]);
        retry.connected();
        retry.answered();
        retry.failed(now);
        assert_eq!(retry.next, Some(now + Duration::from_secs(3)));
    }
}
