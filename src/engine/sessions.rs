//! Siklus sesi dari pemilihan koneksi sampai Hello, pesan, penutupan dan dial ulang.

use super::*;
use crate::ble_link::CreditPacing;

pub(super) struct SessionLink {
    pub mux: MuxHandle,
    pub inbound: Receiver<crate::link::Inbound>,
}

impl SessionLink {
    pub(super) fn open(conn: Connection, class: RouteClass, is_ble: bool) -> io::Result<Self> {
        let mut config = MuxConfig::for_route(class);
        if is_ble {
            // Leave room for Part framing and TLS in two typical GATT writes.
            config.part_bytes = 384;
        }
        let (mux, inbound) = Mux::spawn_for_link(conn.into_nonblocking()?, config, is_ble)?;
        Ok(Self { mux, inbound })
    }
}

impl Core {
    /// A live session can still be waiting for Hello.
    pub(super) fn live(&self, peer: &DeviceId) -> Option<&LiveSession> {
        self.peers.get(peer)?.live.as_ref()
    }

    /// Only sessions with a validated Hello may be exposed to the sharing hooks.
    pub(super) fn exposed(&self, peer: &DeviceId) -> Option<&LiveSession> {
        self.live(peer).filter(|l| l.exposed)
    }

    /// Ignore delayed events from a pump or lease of a replaced connection.
    pub(super) fn is_current(&self, peer: DeviceId, gen: u64) -> bool {
        self.live(&peer).is_some_and(|l| l.gen == gen)
    }
}

impl Engine {
    /// Putusan duplikat untuk koneksi baru. `true` = koneksi baru dipertahankan
    /// (yang lama sudah ditutup); `false` = koneksi baru harus ditolak.
    fn resolve_duplicate(&mut self, peer: DeviceId, new_dialer_is_local: bool) -> bool {
        let Some(existing) = self.core.live(&peer).map(|l| l.dialer_is_local) else {
            return true;
        };
        let verdict = duplicate_verdict(
            self.core.id,
            peer,
            ConnInfo {
                dialer_is_local: existing,
            },
            ConnInfo {
                dialer_is_local: new_dialer_is_local,
            },
        );
        match verdict {
            DuplicateVerdict::KeepExisting => false,
            DuplicateVerdict::KeepNew => {
                self.end_session(peer, Some(ByeReason::Duplicate), CloseWhy::Local);
                true
            }
            DuplicateVerdict::ReplaceStale => {
                self.end_session(peer, None, CloseWhy::Local);
                true
            }
        }
    }

    pub(super) fn on_incoming(&mut self, conn: Connection, peer: DeviceId, remote: SocketAddr) {
        if !self.core.trust.contains(&peer) {
            self.core.net.reject_incoming(conn, ByeReason::Revoked);
            return;
        }
        if self.entry_mut(peer).dial.hold {
            self.core.net.reject_incoming(conn, ByeReason::Shutdown);
            return;
        }
        if !self.resolve_duplicate(peer, false) {
            self.core.net.reject_incoming(conn, ByeReason::Duplicate);
            return;
        }
        self.setup_session(peer, conn, None, Some(remote), None);
    }

    pub(super) fn on_dialed(
        &mut self,
        peer: DeviceId,
        target: RouteTarget,
        conn: Connection,
        first: Message,
        remote: Option<SocketAddr>,
    ) {
        if !self.core.trust.contains(&peer) {
            return; // dicabut selama dial: `conn` dijatuhkan.
        }
        let now = self.now();
        let e = self.entry_mut(peer);
        e.dial.forced = false;
        if e.dial.hold {
            self.core.net.reject_incoming(conn, ByeReason::Shutdown);
            return;
        }
        if let Message::Bye { why } = first {
            if e.live.is_some() {
                // This was the discarded dial, not the live connection.
                return;
            }
            let note = match why {
                ByeReason::VersionMismatch => {
                    self.notice(
                        notice::VERSION_MISMATCH,
                        "The other computer uses a different protocol version.",
                    );
                    Some("protocol versions differ".to_string())
                }
                ByeReason::Revoked => Some("the other computer removed the pairing".to_string()),
                ByeReason::Shutdown => Some("the other computer shut down".to_string()),
                ByeReason::Duplicate => None,
            };
            let e = self.entry_mut(peer);
            e.last_error = note;
            e.dial.backoff.on_failure(now);
            self.dirty();
            return;
        }
        if !self.resolve_duplicate(peer, true) {
            self.core.net.reject_incoming(conn, ByeReason::Duplicate);
            return;
        }
        self.setup_session(peer, conn, Some(target), remote, Some(first));
    }

    pub(super) fn on_dial_failed(&mut self, peer: DeviceId, errors: Vec<(RouteTarget, DialError)>) {
        let now = self.now();
        let Some(e) = self.core.peers.get_mut(&peer) else {
            return;
        };
        e.dial.forced = false;
        if e.dial.hold || e.live.is_some() {
            // `PeerView.connecting` ikut berubah walau tidak ada galat baru.
            self.dirty();
            return;
        }
        // Avoid filling the local log when a peer stays offline for hours.
        if e.dial.backoff.failures() == 0 {
            if let Some((_, error)) = errors.last() {
                self.core.cfg.diagnostics.record(Diagnostic::Connection {
                    peer,
                    event: ConnectionEvent::DialFailed(error.kind),
                });
            }
        }
        self.core.net.note_dial_failed(peer, &errors);
        if errors.iter().any(|(_, e)| e.unknown_ca) {
            // Lawan tidak mengenal sertifikat kita: entri `pending` dihapus (K30-15).
            let pending = self.core.trust.get(&peer).is_some_and(|t| t.pending);
            if pending {
                self.remove_pending(
                    peer,
                    "The other computer rejected the pairing because it did not recognize the certificate. The pairing entry was removed.",
                );
                return;
            }
            self.entry_mut(peer).last_error =
                Some("rejected by the other computer (unknown certificate)".into());
        } else if errors.iter().all(|(_, e)| e.duplicate) && !errors.is_empty() {
            self.entry_mut(peer).last_error = None;
        } else {
            let text = errors
                .last()
                .map(|(_, e)| e.detail.clone())
                .unwrap_or_else(|| "no reachable addresses".to_string());
            self.entry_mut(peer).last_error = Some(text);
        }
        self.entry_mut(peer)
            .dial
            .backoff
            .after_dial_failure(now, &errors);
        self.dirty();
    }

    /// Koneksi data masuk (K30-04): sesi kendali terbuka, kita BUKAN pendialnya,
    /// pemilik sertifikat = peer, kepercayaan masih ada. Selain itu koneksi ditutup.
    pub(super) fn on_data_conn(&mut self, peer: DeviceId, offer: OfferId, conn: Connection) {
        let session_ok = self
            .core
            .live(&peer)
            .is_some_and(|l| l.exposed && !l.dialer_is_local && l.mux.binding().is_alive());
        let cert_ok = conn.peer_device().is_ok_and(|d| d == peer);
        if !(session_ok && cert_ok && self.core.trust.contains(&peer)) {
            return;
        }
        self.call_hooks(|h, cx| h.on_data_connection(cx, peer, offer, conn));
    }

    /// Dari koneksi kendali yang sudah ada menjadi sesi: `Mux` + pump. Sesi BELUM
    /// terbuka (`exposed = false`) sampai `Hello` lawan sah.
    fn setup_session(
        &mut self,
        peer: DeviceId,
        conn: Connection,
        dialed: Option<RouteTarget>,
        remote: Option<SocketAddr>,
        preread: Option<Message>,
    ) {
        self.entry_mut(peer).paths.new_control();
        self.core.net.note_connected(peer, dialed.as_ref(), remote);
        let route = self.core.net.socket_route(peer, remote);
        let class = route.map_or(RouteClass::Fast, |r| r.class);
        let is_ble = route.is_some_and(|r| r.kind == RouteKind::Ble);
        match SessionLink::open(conn, class, is_ble) {
            Ok(link) => self.start_session(peer, link, dialed, remote, preread),
            Err(e) => self.session_setup_failed(peer, dialed.as_ref(), e.kind()),
        }
    }

    pub(super) fn start_session(
        &mut self,
        peer: DeviceId,
        link: SessionLink,
        dialed: Option<RouteTarget>,
        remote: Option<SocketAddr>,
        preread: Option<Message>,
    ) {
        let now = self.now();
        let SessionLink { mux, inbound } = link;
        let gen = mux.binding().generation();
        let dialer_is_local = dialed.is_some();
        let route = self.core.net.socket_route(peer, remote);
        let class = route.map_or(RouteClass::Fast, |r| r.class);
        let is_ble = route.is_some_and(|r| r.kind == RouteKind::Ble);
        let mut hello = self.hello_info(peer);
        if is_ble
            && self
                .core
                .net
                .set_ble_credit_pacing(peer, CreditPacing::AwaitingHello)
        {
            hello.caps |= Caps::BLE_CREDIT_PACING;
        }
        let sent_metadata = (hello.name.clone(), hello.receive_label.clone());
        let sent_caps = hello.caps;
        let sent_monitors = hello.monitors.clone();
        let sent_controller = hello.controller;
        let host = Arc::new(Wiring {
            ev: self.core.ev.clone(),
            ctl: self.core.ctl.handle(),
        });
        let pump = spawn_pump(PumpParams {
            peer,
            gen,
            mux: mux.clone(),
            inbound,
            hello,
            preread,
            host,
        });
        let pump = match pump {
            Ok(h) => h,
            Err(e) => {
                mux.close();
                self.session_setup_failed(peer, dialed.as_ref(), e.kind());
                return;
            }
        };
        let lease_class = lease_class(route.map(|r| r.kind), class, remote);
        self.core.cfg.diagnostics.record(Diagnostic::Session {
            peer,
            up: true,
            class: lease_class,
        });
        self.entry_mut(peer).live = Some(LiveSession {
            gen,
            mux,
            dialer_is_local,
            dialed,
            remote,
            class,
            lease_class,
            rtt_ms: None,
            started: now,
            exposed: false,
            pump: Some(pump),
            sent_caps,
            sent_monitors,
            sent_controller,
            sent_metadata,
            advertised_routes: Vec::new(),
            layout_sent: None,
        });
        self.update_power_guard();
        self.dirty();
    }

    fn session_setup_failed(
        &mut self,
        peer: DeviceId,
        dialed: Option<&RouteTarget>,
        kind: io::ErrorKind,
    ) {
        let now = self.now();
        self.core.cfg.diagnostics.record(Diagnostic::Error(kind));
        self.core.net.note_disconnected(peer, dialed);
        let e = self.entry_mut(peer);
        e.last_error = Some(format!("could not establish the session ({kind:?})"));
        e.dial.backoff.on_failure(now);
        self.dirty();
    }

    /// Akhiri sesi hidup `peer` (bila ada): `Bye` opsional, tutup mux, beri tahu
    /// thread kendali/tujuan dan kait (hanya bila sudah terbuka), catat rute dan galat,
    /// jadwalkan sambung ulang. Mengembalikan thread pump agar pemanggil dapat join.
    pub(super) fn end_session(
        &mut self,
        peer: DeviceId,
        bye: Option<ByeReason>,
        why: CloseWhy,
    ) -> Option<JoinHandle<()>> {
        let now = self.now();
        let live = self.core.peers.get_mut(&peer)?.live.take()?;
        self.core.cfg.diagnostics.record(Diagnostic::Session {
            peer,
            up: false,
            class: live.lease_class,
        });
        if let CloseWhy::Transport(kind) = why {
            self.core.cfg.diagnostics.record(Diagnostic::Connection {
                peer,
                event: ConnectionEvent::TransportLost(kind),
            });
        }
        self.core.revoke_drags(peer);
        if let Some(b) = bye {
            let _ = live.mux.send_msg(Message::Bye { why: b });
        }
        live.mux.close();
        if live.exposed {
            self.ctl_cmd(CtlCmd::PeerDown {
                peer,
                gen: live.gen,
            });
            self.tgt_cmd(TgtCmd::PeerDown {
                peer,
                gen: live.gen,
            });
            if self
                .core
                .incoming
                .is_some_and(|(p, g, _)| p == peer && g == live.gen)
            {
                self.core.incoming = None;
                self.core.controlled_by = None;
                self.call_hooks(|h, cx| h.on_target_lease_changed(cx, None));
            }
            self.end_shared_incoming(peer, live.gen);
            if self
                .core
                .outgoing
                .get(&peer)
                .is_some_and(|(gen, _)| *gen == live.gen)
            {
                self.core.outgoing.remove(&peer);
            }
            self.call_hooks(|h, cx| h.on_peer_gone(cx, peer));
        }
        let graceful = matches!(
            why,
            CloseWhy::Local | CloseWhy::PeerBye(ByeReason::Shutdown | ByeReason::Duplicate)
        );
        let failed = live.dialed.as_ref().filter(|_| !graceful);
        let lan_timeout = live.exposed
            && matches!(why, CloseWhy::Transport(io::ErrorKind::TimedOut))
            && self
                .core
                .net
                .socket_route(peer, live.remote)
                .is_some_and(|r| r.kind == RouteKind::Lan);
        let lost_route = self
            .core
            .net
            .socket_route(peer, live.remote)
            .map(|route| route.kind);
        self.core.net.note_disconnected(peer, failed);
        if matches!(
            why,
            CloseWhy::VersionMismatch(_) | CloseWhy::PeerBye(ByeReason::VersionMismatch)
        ) {
            self.notice(
                notice::VERSION_MISMATCH,
                "The other computer uses a different protocol version.",
            );
        }
        let lived = now.saturating_duration_since(live.started);
        if let Some(e) = self.core.peers.get_mut(&peer) {
            e.last_error = close_error(&why);
            e.dial.backoff.after_session(now, lived, lan_timeout);
            if live.exposed
                && matches!(why, CloseWhy::Transport(_))
                && !e.dial.hold
                && self
                    .core
                    .trust
                    .get(&peer)
                    .is_some_and(|p| p.options.auto_connect)
            {
                e.paths.transport_lost(now, lost_route, lived);
                if e.paths.recovering() || self.core.net.has_alternative(peer, lost_route) {
                    e.dial.backoff.reset();
                }
            } else {
                e.paths = Default::default();
            }
            e.roster_sent = None;
        }
        self.refresh_target_roster();
        self.core.peers_dirty = true;
        self.update_power_guard();
        self.push_layout();
        self.dirty();
        live.pump
    }

    /// `Hello` (ekspos sesi), `Msg` (engine + kait), `LeaseRequest` (kebijakan grant),
    /// `Closed` (teardown). Laporan dengan `gen` bukan sesi hidup peer dibuang.
    pub(super) fn handle_session(&mut self, up: SessionUp) {
        let SessionUp { peer, gen, what } = up;
        if !self.core.is_current(peer, gen) {
            return;
        }
        match what {
            Upward::Hello(_) | Upward::Msg(_) if self.lifecycle.fenced() => {
                self.end_session(peer, Some(ByeReason::Shutdown), CloseWhy::Local);
            }
            Upward::Hello(info) => self.on_hello(peer, gen, info),
            Upward::Msg(msg) => self.on_peer_msg(peer, msg),
            Upward::LeaseRequest(purpose) => self.on_lease_request(peer, gen, purpose),
            Upward::Closed(why) => {
                self.end_session(peer, None, why);
            }
        }
    }

    fn on_hello(&mut self, peer: DeviceId, gen: u64, mut info: HelloInfo) {
        if !self.core.trust.contains(&peer) {
            self.end_session(peer, Some(ByeReason::Revoked), CloseWhy::Local);
            return;
        }
        clamp_monitor_ids(&mut info.monitors);
        let peer_os = info.os;
        let (mux, class, remote) = {
            let Some(e) = self.core.peers.get_mut(&peer) else {
                return;
            };
            let Some(live) = e.live.as_mut() else {
                return;
            };
            if live.exposed {
                return;
            }
            if live.sent_caps.contains(Caps::BLE_CREDIT_PACING) {
                let pacing = if info.caps.contains(Caps::BLE_CREDIT_PACING) {
                    CreditPacing::Negotiated
                } else {
                    CreditPacing::Legacy
                };
                self.core.net.set_ble_credit_pacing(peer, pacing);
            }
            live.exposed = true;
            e.paths.online(self.core.clock.now());
            // An older outbound search must not open a second connection
            // on its next address after this session is already in use.
            e.dial.stop_retries();
            // Monitor berubah antara `Hello` terkirim dan sesi terbuka: `handle_os`
            // melewatkan sesi ini, jadi susulkan daftar terbaru sekarang.
            if live.sent_monitors != self.core.local_monitors {
                live.sent_monitors = self.core.local_monitors.clone();
                let _ = live.mux.send_msg(Message::MonitorsChanged {
                    monitors: live.sent_monitors.clone(),
                });
            }
            e.last_hello = Some(info);
            e.last_error = None;
            e.dial.backoff.reset();
            (live.mux.clone(), live.class, live.remote)
        };
        // Koneksi kendali berhasil = pairing terkonfirmasi.
        let mut changed = false;
        if self.core.trust.get(&peer).is_some_and(|t| t.pending) {
            let _ = self.core.trust.update(&peer, |p| p.pending = false);
            if let Some(e) = self.core.peers.get_mut(&peer) {
                e.pending_deadline = None;
            }
            changed = true;
        }
        let addrs = self.core.net.persisted_addresses(peer);
        if self.core.trust.get(&peer).map(|p| p.addresses) != Some(addrs) {
            changed = true;
        }
        // Entri BARU: bawaan `swap_ctrl_cmd` baru bisa dihitung sekarang (OS lawan
        // ada di `Hello`). Entri lama dan pilihan pengguna tidak pernah disentuh.
        if self
            .core
            .trust
            .get(&peer)
            .is_some_and(|t| t.awaiting_peer_os)
        {
            let swap = swap_default(self.core.os, peer_os);
            let _ = self.core.trust.update(&peer, |p| {
                p.options.swap_ctrl_cmd = swap;
                p.awaiting_peer_os = false;
            });
            changed = true;
        }
        if changed && self.commit_peers(None, None).is_err() {
            self.notice(
                notice::STORE_FAILED,
                "Could not save the list of computers.",
            );
        }
        let route_kind = self.core.net.active_route(peer).map(|r| r.kind);
        if let Some(route) = self.core.net.socket_route(peer, remote) {
            self.core.cfg.diagnostics.record(Diagnostic::Connection {
                peer,
                event: ConnectionEvent::Active(route.kind),
            });
        }
        let timing = session_lease_timing(&self.core.cfg, route_kind, class, remote);
        let up = self.core.peers.get(&peer).and_then(|e| {
            let h = e.last_hello.as_ref()?;
            let tp = self.core.trust.get(&peer)?;
            Some(control::PeerUp {
                peer,
                gen,
                mux: mux.clone(),
                class,
                timing,
                input_ready: h.caps.contains(Caps::CONTROL_TARGET),
                pointer_absolute: h.caps.contains(Caps::POINTER_ABSOLUTE),
                swap_ctrl_cmd: tp.options.swap_ctrl_cmd,
                broadcast_approved: h.perms.broadcast
                    && h.perms.control
                    && h.caps.contains(Caps::BROADCAST_TARGET),
                monitors: h.monitors.clone(),
                shared: self.is_shared_peer(peer),
            })
        });
        if let Some(up) = up {
            self.ctl_cmd(CtlCmd::PeerUp(up));
            self.tgt_cmd(TgtCmd::PeerUp { peer, gen, mux });
        }
        // T3: kait melihat Hello lawan (nama, caps, peran pengendali).
        if let Some(msg) = self
            .core
            .peers
            .get(&peer)
            .and_then(|e| e.last_hello.as_ref())
            .map(HelloInfo::to_message)
        {
            self.call_hooks(|h, cx| h.on_message(cx, peer, &msg));
        }
        self.core.peers_dirty = true;
        if !self.reconcile_layout(true) {
            self.push_layout();
            self.send_layout_sync_to(peer);
        }
        self.update_power_guard();
        self.dirty();
    }

    fn on_peer_msg(&mut self, peer: DeviceId, msg: Message) {
        match msg {
            // Only standby/1 may negotiate selection, before Hello.
            Message::RouteSwitch(_) => {}
            Message::FolderDrag { offer, event } => self.receive_gesture(peer, offer, event),
            Message::AvailabilityChanged { caps } => {
                let Some(e) = self.core.peers.get_mut(&peer) else {
                    return;
                };
                let (Some(h), Some(live)) = (&mut e.last_hello, &e.live) else {
                    return;
                };
                let Some(next) = h.caps.with_availability(live.sent_caps, caps) else {
                    return;
                };
                let changed = h.caps ^ next;
                if changed.is_empty() {
                    return;
                }
                h.caps = next;
                if changed.contains(Caps::CONTROL_TARGET) {
                    e.roster_sent = None;
                }
                if changed.intersects(
                    Caps::CONTROL_TARGET | Caps::POINTER_ABSOLUTE | Caps::BROADCAST_TARGET,
                ) {
                    self.push_peer_params(peer);
                }
                if changed.contains(Caps::LAYOUT_SYNC) && next.contains(Caps::LAYOUT_SYNC) {
                    self.send_layout_sync_to(peer);
                }
                self.call_hooks(|hooks, cx| hooks.on_message(cx, peer, &msg));
                self.core.peers_dirty = true;
                self.dirty();
            }
            Message::PeerMetadata {
                ref name,
                ref receive_label,
            } => {
                let Some(e) = self.core.peers.get_mut(&peer) else {
                    return;
                };
                let (Some(h), Some(live)) = (&mut e.last_hello, &e.live) else {
                    return;
                };
                if !(live.sent_caps & h.caps).contains(Caps::PEER_METADATA)
                    || (h.name == *name && h.receive_label == *receive_label)
                {
                    return;
                }
                h.name = crate::tailscale::sanitize_name(name);
                h.receive_label.clone_from(receive_label);
                self.call_hooks(|hooks, cx| hooks.on_message(cx, peer, &msg));
                self.core.peers_dirty = true;
                self.dirty();
            }
            Message::MonitorsChanged { monitors } => {
                if let Some(h) = self
                    .core
                    .peers
                    .get_mut(&peer)
                    .and_then(|e| e.last_hello.as_mut())
                {
                    if h.monitors != monitors {
                        h.monitors = monitors;
                        self.core.cancel_previews(Some(peer));
                    }
                }
                self.push_peer_params(peer);
                // A sync-capable peer normally sends its own reflow. Recall
                // a known profile immediately, including on one-way grants
                // where its layout messages cannot be accepted locally.
                let wait_for_sync = self.is_layout_sync_peer(peer)
                    && self
                        .core
                        .trust
                        .get(&peer)
                        .is_some_and(|tp| tp.perms.control);
                if !self.reconcile_displays(true, wait_for_sync) {
                    self.push_layout();
                }
                self.core.peers_dirty = true;
                self.dirty();
            }
            Message::PermsChanged { perms } => {
                if let Some(h) = self
                    .core
                    .peers
                    .get_mut(&peer)
                    .and_then(|e| e.last_hello.as_mut())
                {
                    let control_changed = h.perms.control != perms.control;
                    let files_changed = h.perms.files_send != perms.files_send
                        || h.perms.files_receive != perms.files_receive;
                    h.perms = perms;
                    if files_changed {
                        self.core.revoke_drags(peer);
                    }
                    if control_changed {
                        self.entry_mut(peer).roster_sent = None;
                    }
                }
                self.push_peer_params(peer);
                if perms.control && !self.reconcile_layout(true) {
                    self.send_layout_sync_to(peer);
                }
                self.refresh_target_roster();
                self.core.peers_dirty = true;
                self.dirty();
            }
            Message::Roster { peers } => {
                if self.core.trust.get(&peer).is_some_and(|t| t.perms.control) {
                    if let Some(live) = self
                        .core
                        .peers
                        .get_mut(&peer)
                        .filter(|e| e.last_hello.as_ref().is_some_and(|h| h.controller))
                        .and_then(|e| e.live.as_mut())
                    {
                        let via = api::RelayRoute {
                            controller: peer,
                            session: live.gen.to_string(),
                        };
                        live.advertised_routes = peers
                            .into_iter()
                            .filter(|r| r.id != self.core.id)
                            .map(|r| RosterView {
                                via: Some(via.clone()),
                                id: r.id,
                                name: crate::tailscale::sanitize_name(&r.name),
                                files_receive: r.files_receive,
                                receive_label: r.receive_label,
                            })
                            .collect();
                        self.refresh_target_roster();
                    }
                }
            }
            Message::Identify { secs, labels } => {
                if self.core.trust.get(&peer).is_some_and(|t| t.perms.control) {
                    self.notice(notice::IDENTIFY, identify_text(secs, &labels));
                }
            }
            msg @ Message::LayoutSync { .. } => {
                if !self.is_layout_sync_peer(peer)
                    || !self
                        .core
                        .trust
                        .get(&peer)
                        .is_some_and(|tp| tp.perms.control)
                {
                    return;
                }
                let Some(incoming) = layout_sync::from_wire(&msg, self.core.id) else {
                    return;
                };
                if !layout::valid_remote_meta(
                    &self.core.layout,
                    &incoming,
                    self.core.clock.unix_ms(),
                ) {
                    return;
                }
                let local_rank = layout_sync::layout_rank(&self.core.layout, self.core.id);
                let in_rank = layout_sync::layout_rank(&incoming, self.core.id);
                if in_rank > local_rank {
                    let (online, detected) = self.layout_inputs();
                    let merged = layout_sync::smart_merge_incoming(
                        &self.core.layout,
                        &incoming,
                        self.core.id,
                        &online,
                        &detected,
                    );
                    let new_rank = layout_sync::layout_rank(&merged, self.core.id);
                    let profiles = &mut self.core.layout_profiles;
                    profiles.received(
                        &self.core.layout,
                        &incoming,
                        &merged,
                        self.core.id,
                        &detected,
                    );
                    profiles.update_status(&merged);
                    if self
                        .core
                        .store
                        .save_layout_state(&merged, &profiles.saved)
                        .is_err()
                    {
                        self.notice(
                            notice::STORE_FAILED,
                            "Could not save the layout and display profiles.",
                        );
                    }
                    self.core.cancel_previews(None);
                    self.core.layout = merged;
                    if new_rank == in_rank {
                        if let Some(live) =
                            self.core.peers.get_mut(&peer).and_then(|e| e.live.as_mut())
                        {
                            live.layout_sent = Some(new_rank);
                        }
                    }
                    self.push_layout();
                    self.broadcast_layout_sync(if new_rank == in_rank {
                        Some(peer)
                    } else {
                        None
                    });
                    self.dirty();
                } else if in_rank < local_rank {
                    self.send_layout_sync_to(peer);
                } else if let Some(live) =
                    self.core.peers.get_mut(&peer).and_then(|e| e.live.as_mut())
                {
                    live.layout_sent = Some(local_rank);
                }
            }
            other => {
                self.call_hooks(|h, cx| h.on_message(cx, peer, &other));
            }
        }
    }

    fn on_lease_request(&mut self, peer: DeviceId, gen: u64, purpose: LeasePurpose) {
        let now = self.now();
        // Peer bersama meminta `Focus`/`Follow`: aktor hanya menilai kebijakan
        // statis; "host ini sedang Local?" diputuskan thread pengendali, pemilik
        // router (bendera `controlling` berpacu), dan ia selalu menjawab.
        let shared =
            !matches!(purpose, LeasePurpose::Broadcast { .. }) && self.is_shared_peer(peer);
        let perms = self.core.trust.get(&peer).map(|t| t.perms);
        let sink = self.core.ctl.sink_caps();
        let ctx = GrantCtx {
            session_ready: self.core.exposed(&peer).is_some_and(|l| l.gen == gen),
            allow_control: perms.is_some_and(|p| p.control),
            allow_broadcast: perms.is_some_and(|p| p.broadcast),
            purpose,
            sink_usable: sink_usable(sink),
            local_monitor_count: self.core.local_monitors.len(),
            locked: self.core.session_blocks.blocked(),
            takeover_pause: self.core.takeover_until.is_some_and(|t| now < t),
            controlling_others: self.core.ctl.handle().is_controlling(),
            shared,
        };
        match if self.lifecycle.fenced() {
            Err(crate::proto::DenyReason::Busy)
        } else {
            grant_policy(&ctx)
        } {
            Ok(()) if shared => self.ctl_cmd(CtlCmd::SharedGrant { peer, gen, purpose }),
            Ok(()) => self.tgt_cmd(TgtCmd::Grant {
                peer,
                gen,
                purpose,
                shared: false,
            }),
            Err(why) => {
                if let Some(live) = self.core.live(&peer) {
                    let _ = live.mux.send_msg(Message::LeaseDenied { why });
                }
            }
        }
    }

    /// Sambungkan peer tepercaya yang memiliki rute, tanpa bergantung pada peran input.
    pub(super) fn maybe_dial(&mut self, now: Instant) {
        if self.core.shutting_down {
            return;
        }
        let due: Vec<DeviceId> = self
            .core
            .peers
            .values()
            .filter(|e| self.next_dial_at(e, now).is_some_and(|at| at <= now))
            .map(|e| e.id)
            .collect();
        for id in due {
            if !self.core.trust.contains(&id) {
                continue;
            }
            if let Some(e) = self.core.peers.get_mut(&id) {
                if e.dial.forced || e.dial.backoff.failures() == 0 {
                    self.core.cfg.diagnostics.record(Diagnostic::Connection {
                        peer: id,
                        event: ConnectionEvent::Dialing,
                    });
                }
                e.dial.forced = false;
            }
            if let Some(e) = self.core.peers.get_mut(&id) {
                e.dial.inflight = self.core.net.dial_after_loss(id, e.paths.failed.take());
                if e.dial.inflight.is_none() {
                    e.dial.backoff.on_failure(now);
                    self.core.snapshot.mark(); // `PeerView.connecting` dapat berubah
                }
            }
        }
    }
}

/// Teks pendek `PeerView.last_error` untuk sebab sesi berakhir (tanpa data pribadi);
/// `None` = akhir normal.
pub(super) fn close_error(why: &CloseWhy) -> Option<String> {
    match why {
        CloseWhy::Local => None,
        CloseWhy::PeerBye(ByeReason::Shutdown) => Some("the other computer shut down".into()),
        CloseWhy::PeerBye(ByeReason::Duplicate) => None,
        CloseWhy::PeerBye(ByeReason::Revoked) => {
            Some("the other computer removed the pairing".into())
        }
        CloseWhy::PeerBye(ByeReason::VersionMismatch) | CloseWhy::VersionMismatch(_) => {
            Some("protocol versions differ".into())
        }
        CloseWhy::Transport(kind) => Some(format!("connection dropped ({kind:?})")),
        CloseWhy::HelloTimeout => Some("the other computer did not send a Hello message".into()),
        CloseWhy::Protocol(_) => Some("protocol violation".into()),
        CloseWhy::LeaseTimeout => {
            Some("the other computer did not answer a control request in time".into())
        }
    }
}
