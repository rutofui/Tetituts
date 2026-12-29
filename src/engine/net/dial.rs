//! Sambungan keluar TCP dan BLE untuk kendali, pairing, dan data.

use super::*;
use crate::netdiag::tcp_candidates;
use crate::transport::Stream;
use std::net::ToSocketAddrs;

/// Galat jabat tangan kendali/data (`connect_trusted`): alert `unknown_ca` di sini
/// belum datang dari server terverifikasi (penyerang di rute dapat mengirimnya
/// polos), jadi TIDAK ditandai `unknown_ca`. Penolakan sah sertifikat kita baru
/// dipercaya dari bacaan pertama (`read_first_msg`) setelah server lolos pin.
fn dial_error_unverified(e: BoxErr) -> DialError {
    DialError {
        unknown_ca: false,
        ..dial_error_box(e)
    }
}

fn dial_error_box(e: BoxErr) -> DialError {
    let unknown_ca = transport::is_unknown_ca(&*e);
    let kind = e
        .downcast_ref::<io::Error>()
        .map_or(io::ErrorKind::Other, io::Error::kind);
    DialError {
        kind,
        unknown_ca,
        duplicate: false,
        detail: kind.to_string(),
    }
}

pub(super) fn control_connect_timeout(
    target: &RouteTarget,
    promoted: Option<SocketAddr>,
    normal: Duration,
) -> Duration {
    if matches!(target, RouteTarget::Ip(addr) if Some(*addr) == promoted) {
        normal.min(Duration::from_secs(1))
    } else {
        normal
    }
}

fn resolve(target: &RouteTarget, timeout: Duration) -> io::Result<Vec<SocketAddr>> {
    match target {
        RouteTarget::Ip(addr) => Ok(vec![*addr]),
        RouteTarget::Host { host, port } => {
            static LOOKUPS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(|| Slots::new(8));
            let permit = LOOKUPS.try_acquire().ok_or(io::ErrorKind::WouldBlock)?;
            let query = (host.clone(), *port);
            let (tx, rx) = mpsc::sync_channel(1);
            spawn_named("tetituts-resolve", move || {
                let _permit = permit;
                let _ = tx.send(query.to_socket_addrs().map(tcp_candidates));
            })?;
            let addrs = rx
                .recv_timeout(timeout)
                .map_err(|_| io::ErrorKind::TimedOut)??;
            if addrs.is_empty() {
                return Err(io::ErrorKind::AddrNotAvailable.into());
            }
            Ok(addrs)
        }
        RouteTarget::Ble(_) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "BLE routing is unavailable",
        )),
    }
}

/// Resolusi + `connect_timeout`; soket diberi `TCP_NODELAY` (latensi input).
/// ponytail: `TCP_NOTSENT_LOWAT` tidak dipasang (keputusan D2/K30-29); angka akhir GF-PERF.
fn tcp_connect(target: &RouteTarget, timeout: Duration) -> io::Result<(TcpStream, SocketAddr)> {
    let deadline = Instant::now() + timeout;
    let addrs = resolve(target, timeout)?;
    connect_resolved(&addrs, deadline, TcpStream::connect_timeout)
}

fn connect_resolved(
    addrs: &[SocketAddr],
    deadline: Instant,
    mut connect: impl FnMut(&SocketAddr, Duration) -> io::Result<TcpStream>,
) -> io::Result<(TcpStream, SocketAddr)> {
    let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
    for (index, &addr) in addrs.iter().enumerate() {
        // A silent first address must not consume the entire target timeout.
        // A fast refusal leaves the unused time for the remaining addresses.
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = remaining / (addrs.len() - index) as u32;
        if timeout.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Tes saja: alamat tailnet 100.x tidak dapat diikat di loopback; dialihkan ke
        // pendengar lokal (verifikasi sertifikat tetap berjalan seperti biasa).
        #[cfg(test)]
        let addr = test_remap::get(addr);
        match connect(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok((stream, addr));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

// A receiver that opens the data socket cannot re-offer a transfer. A
// transient connection failure here would otherwise leave the sender waiting
// for its data watchdog. Never retry after the offer could have been claimed.
fn before_data_offer<T>(
    tcp: bool,
    check: impl Fn() -> io::Result<()>,
    mut connect: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    use io::ErrorKind::*;
    check()?;
    let conn = match connect() {
        Err(e)
            if tcp
                && matches!(
                    e.kind(),
                    ConnectionRefused
                        | ConnectionReset
                        | ConnectionAborted
                        | BrokenPipe
                        | UnexpectedEof
                        | TimedOut
                ) =>
        {
            // One bounded retry on the network worker, never on the actor.
            check()?;
            thread::sleep(Duration::from_millis(150));
            check()?;
            connect()?
        }
        other => other?,
    };
    check()?;
    Ok(conn)
}

/// Baca satu frame kendali dan dekode sebagai `Msg` (tag 6).
fn read_first_msg(conn: &mut Connection) -> io::Result<Message> {
    let frame = conn.read_frame()?;
    match frame.split_first() {
        Some((&tag, body)) if tag == FrameTag::Msg.as_u8() => proto::decode_msg_frame(body),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The first frame is not a message",
        )),
    }
}

/// Rute BLE (lambat; connect + TLS bisa puluhan detik) dicoba paling akhir bila ada target IP;
/// urutan relatif lainnya tetap (sort stabil). Peer yang hanya punya BLE tak berubah.
pub(super) fn ble_last(order: &mut [(RouteTarget, RouteSource)]) {
    order.sort_by_key(|(t, _)| matches!(t, RouteTarget::Ble(_)));
}

pub(super) struct DialCx {
    identity: Arc<Identity>,
    trust: TrustStore,
    timeout: Duration,
    pub(super) ev: EvTx,
    ble: Option<Arc<BleShared>>,
}

// During pairing only the stream is needed. For control, retain the transport
// metadata until TLS verification and the first message have both succeeded.
enum Remote<'a> {
    Tcp(SocketAddr),
    Ble(&'a BleShared, BleLink),
}

struct Opened<'a> {
    stream: Stream,
    timeout: Duration,
    remote: Remote<'a>,
}

impl DialCx {
    fn alternate(
        &self,
        peer: DeviceId,
        target: &RouteTarget,
        legacy: bool,
        attempt: &DialAttempt,
    ) -> Option<Alternate> {
        let started = Instant::now();
        let opened = self
            .open(target, self.timeout.min(Duration::from_millis(1200)))
            .ok()?;
        let latency = started.elapsed();
        if attempt.stopped() {
            return None;
        }
        if legacy {
            // A control handshake would replace the current session on an
            // older receiver. Verify the server pin without claiming an offer.
            connect_trusted(
                opened.stream,
                &self.identity,
                &self.trust,
                peer,
                Channel::Data,
                opened.timeout,
            )
            .ok()?;
            return Some(Alternate::Legacy(latency));
        }
        let conn = transport::connect_standby(
            opened.stream,
            &self.identity,
            &self.trust,
            peer,
            opened.timeout,
        )
        .ok()?;
        let (remote, link) = match opened.remote {
            Remote::Tcp(addr) => (Some(addr), None),
            Remote::Ble(_, link) => (None, Some(link)),
        };
        Some(Alternate::Standby {
            conn: Box::new(conn),
            remote,
            link,
        })
    }

    fn open(&self, target: &RouteTarget, connect_timeout: Duration) -> io::Result<Opened<'_>> {
        match target {
            RouteTarget::Ble(id) => {
                let ble = self.ble.as_deref().ok_or(io::ErrorKind::Unsupported)?;
                let (link, io) = ble.open_control(id)?;
                Ok(Opened {
                    stream: io.into(),
                    timeout: ble.timeout,
                    remote: Remote::Ble(ble, link),
                })
            }
            _ => {
                let (stream, remote) = tcp_connect(target, connect_timeout)?;
                Ok(Opened {
                    stream: stream.into(),
                    timeout: self.timeout,
                    remote: Remote::Tcp(remote),
                })
            }
        }
    }

    pub(super) fn pair(
        &self,
        target: &RouteTarget,
    ) -> Result<(Connection, CertificateDer<'static>), DialError> {
        let opened = self
            .open(target, self.timeout)
            .map_err(|e| dial_error_io(&e))?;
        connect_pairing(opened.stream, &self.identity, opened.timeout).map_err(dial_error_box)
    }

    fn control(
        &self,
        peer: DeviceId,
        target: &RouteTarget,
        connect_timeout: Duration,
        attempt: &DialAttempt,
    ) -> Result<(Connection, Message, Option<SocketAddr>), DialError> {
        let opened = self
            .open(target, connect_timeout)
            .map_err(|e| dial_error_io(&e))?;
        // Resolution, TCP connect and GATT setup can outlive a reverse dial.
        if attempt.stopped() {
            return Err(dial_error_io(&io::ErrorKind::Interrupted.into()));
        }
        let mut conn = connect_trusted(
            opened.stream,
            &self.identity,
            &self.trust,
            peer,
            Channel::Control,
            opened.timeout,
        )
        .map_err(dial_error_unverified)?;
        // TLS 1.3: penolakan sertifikat kita baru tampak di bacaan pertama.
        let first = read_first_msg(&mut conn).map_err(|e| dial_error_io(&e))?;
        let remote = match opened.remote {
            Remote::Tcp(remote) => Some(remote),
            Remote::Ble(ble, link) => {
                lock(&ble.dialed).insert(peer, link);
                None
            }
        };
        Ok((conn, first, remote))
    }

    fn data_stream(&self, target: &RouteTarget, peer: DeviceId) -> io::Result<(Stream, Duration)> {
        if matches!(target, RouteTarget::Ble(_)) {
            let ble = self.ble.as_ref().ok_or_else(|| {
                io::Error::new(io::ErrorKind::Unsupported, "BLE routing is unavailable")
            })?;
            // Unlike control/pairing, data reuses the authenticated BLE link.
            return Ok((ble.open_data(peer)?.into(), ble.timeout));
        }
        let (stream, _) = tcp_connect(target, self.timeout)?;
        Ok((stream.into(), self.timeout))
    }
}

impl Net {
    pub(super) fn dial_cx(&self) -> DialCx {
        DialCx {
            identity: self.identity.clone(),
            trust: self.trust.clone(),
            timeout: self.init_tuning.handshake_timeout,
            ev: self.ev.clone(),
            ble: self.ble.clone(),
        }
    }

    // ---- dial kendali ----

    pub(in crate::engine) fn control_targets(
        &self,
        peer: DeviceId,
    ) -> Vec<(RouteTarget, RouteSource)> {
        let mut targets = self.routes.attempt_order(peer);
        if self.init_tuning.bluetooth_control_only {
            targets.retain(|(target, _)| matches!(target, RouteTarget::Ble(_)));
        }
        targets
    }

    pub(in crate::engine) fn take_ble_hint(&mut self, peer: DeviceId) -> Option<RouteTarget> {
        self.recovery.hints.remove(&peer).map(RouteTarget::Ble)
    }

    pub(in crate::engine) fn dial_alternate(
        &self,
        peer: DeviceId,
        target: RouteTarget,
        legacy: bool,
    ) -> Option<DialAttempt> {
        // Independent budgets prevent slow GATT setup from blocking IP.
        static IP: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(|| Slots::new(8));
        static RADIO: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(|| Slots::new(2));
        let slot = if matches!(target, RouteTarget::Ble(_)) {
            RADIO.try_acquire()?
        } else {
            IP.try_acquire()?
        };
        let cx = self.dial_cx();
        let handle = DialAttempt::default();
        let attempt = handle.clone();
        spawn_named("tetituts-alternate", move || {
            let _slot = slot;
            let result = cx.alternate(peer, &target, legacy, &attempt);
            if !attempt.stopped() {
                cx.ev.net(NetEvent::Alternate {
                    peer,
                    attempt,
                    result,
                });
            }
        })
        .ok()?;
        Some(handle)
    }

    pub fn has_control_route(&self, peer: DeviceId) -> bool {
        if self.init_tuning.bluetooth_control_only {
            return self.ble.is_some()
                && (!self.ble_cands.is_empty() || !self.control_targets(peer).is_empty());
        }
        self.routes.has_targets(peer, self.ble.is_some())
            || (self.ble.is_some() && (!self.ble_cands.is_empty() || self.has_ble_hint(peer)))
    }

    pub(in crate::engine) fn has_lan_route(&self, peer: DeviceId) -> bool {
        self.control_targets(peer).iter().any(|(target, source)| {
            routes::route_kind(target, *source) == crate::proto::RouteKind::Lan
        })
    }

    pub(in crate::engine) fn has_alternative(
        &self,
        peer: DeviceId,
        failed: Option<crate::proto::RouteKind>,
    ) -> bool {
        self.multi_route()
            && self.control_targets(peer).iter().any(|(target, source)| {
                (!matches!(target, RouteTarget::Ble(_)) || self.ble.is_some())
                    && Some(routes::route_kind(target, *source)) != failed
            })
    }

    // Explicit requests bypass the initial Tailscale delay. After a link
    // returns, give mDNS a bounded head start over both fallback transports,
    // including on Reconnect. A discovery hint alone never replaces a session.
    pub(in crate::engine) fn lan_ready_at(
        &self,
        peer: DeviceId,
        now: Instant,
        startup: Option<Instant>,
    ) -> Instant {
        use crate::proto::RouteKind;
        let recovery = self.lan_recovery_until(now);
        let Some(until) = recovery.or_else(|| startup.filter(|t| now < *t)) else {
            return now;
        };
        let mut fallback = recovery.is_some() && self.ble.is_some() && !self.ble_cands.is_empty();
        for (target, source) in self.control_targets(peer) {
            match routes::route_kind(&target, source) {
                RouteKind::Lan | RouteKind::Loopback => return now,
                RouteKind::Tailscale => fallback = true,
                RouteKind::Ble => fallback |= recovery.is_some(),
            }
        }
        if fallback {
            until
        } else {
            now
        }
    }

    /// Dial kendali ke `peer` menurut `RouteBook::attempt_order(peer)` (snapshot saat
    /// dipanggil). Pekerja: resolve (`Host`) -> `TcpStream::connect_timeout` ->
    /// `transport::connect_trusted(.., Channel::Control, handshake_timeout)` ->
    /// bacaan awal (lihat dokumentasi modul) -> `NetEvent::Dialed`; semua gagal ->
    /// `NetEvent::DialFailed`. TIDAK memanggil `mark_ok/mark_failed` (aktor yang
    /// memutuskan setelah `Hello`; lihat [`Net::note_connected`]).
    /// Satu pekerja per peer sekaligus; aktor menegakkan lewat `DialState.inflight`.
    /// `None` jika pekerja gagal dimulai. Aktor langsung menjadwalkan percobaan
    /// berikutnya tanpa menunggu hasil dari pekerja yang tidak berjalan.
    #[cfg(test)]
    pub fn dial_control(&mut self, peer: DeviceId) -> Option<DialAttempt> {
        self.dial_after_loss(peer, None)
    }

    pub(in crate::engine) fn dial_after_loss(
        &mut self,
        peer: DeviceId,
        failed: Option<crate::proto::RouteKind>,
    ) -> Option<DialAttempt> {
        let mut order = self.control_targets(peer);
        if self.ble.is_some() {
            // Try a fresh radio endpoint before a stale address, still after
            // IP routes. DialCx::control verifies the original peer on each.
            if let Some(id) = self.recovery.hints.remove(&peer) {
                let target = RouteTarget::Ble(id);
                order.retain(|(t, _)| t != &target);
                order.insert(0, (target, RouteSource::Ble));
            }
            let candidates = self
                .ble_cands
                .iter()
                .map(|c| RouteTarget::Ble(c.id.clone()))
                .filter(|candidate| !order.iter().any(|(t, _)| t == candidate))
                .take(routes::MAX_BLE_TARGETS)
                .map(|target| (target, RouteSource::Ble))
                .collect::<Vec<_>>();
            order.extend(candidates);
        } else {
            order.retain(|(target, _)| !matches!(target, RouteTarget::Ble(_)));
        }
        ble_last(&mut order);
        let promoted = self.promote_lan(peer, &mut order, Instant::now());
        if let Some(failed) = failed {
            // Try the other transports before spending the whole IP budget
            // on the link that just failed. This affects one batch only.
            order.sort_by_key(|(target, source)| routes::route_kind(target, *source) == failed);
        }
        self.start_dial(peer, order, promoted)
    }

    pub(in crate::engine) fn dial_upgrade(
        &mut self,
        peer: DeviceId,
        target: RouteTarget,
    ) -> Option<DialAttempt> {
        self.start_dial(peer, vec![(target, RouteSource::Manual)], None)
    }

    fn start_dial(
        &mut self,
        peer: DeviceId,
        order: Vec<(RouteTarget, RouteSource)>,
        promoted: Option<SocketAddr>,
    ) -> Option<DialAttempt> {
        let cx = self.dial_cx();
        let handle = DialAttempt::default();
        let attempt = handle.clone();
        let started = spawn_named("tetituts-dial", move || {
            let mut errors = Vec::new();
            let ip_budget = Instant::now() + cx.timeout.saturating_mul(4);
            for (target, _source) in order {
                if attempt.stopped() {
                    break;
                }
                if !matches!(target, RouteTarget::Ble(_)) && Instant::now() >= ip_budget {
                    continue;
                }
                let timeout = control_connect_timeout(&target, promoted, cx.timeout);
                match cx.control(peer, &target, timeout, &attempt) {
                    Ok((conn, first, remote)) => {
                        cx.ev.net(NetEvent::Dialed {
                            peer,
                            attempt,
                            target,
                            conn,
                            first: Box::new(first),
                            remote,
                        });
                        return;
                    }
                    Err(error) => errors.push((target, error)),
                }
            }
            cx.ev.net(NetEvent::DialFailed {
                peer,
                attempt,
                errors,
            });
        })
        .is_ok();
        if !started {
            if let Some(addr) = promoted {
                self.lan_retry.remove(&(peer, addr));
            }
        }
        started.then_some(handle)
    }

    // Reserve a retry window before dispatch, since a successful fallback
    // hides earlier failures. Authentication or a new advert clears it.
    pub(super) fn promote_lan(
        &mut self,
        peer: DeviceId,
        order: &mut [(RouteTarget, RouteSource)],
        now: Instant,
    ) -> Option<SocketAddr> {
        use crate::proto::RouteKind;
        let (first, source) = order.first()?;
        if routes::route_kind(first, *source) != RouteKind::Tailscale {
            return None;
        }
        self.lan_retry.retain(|_, until| *until > now);
        let (i, addr) = order.iter().enumerate().find_map(|(i, (target, source))| {
            let RouteTarget::Ip(addr) = target else {
                return None;
            };
            // A saved private address can still work when Wi-Fi blocks mDNS.
            // Do not promote arbitrary public endpoints entered by the user.
            let manual_lan = *source == RouteSource::Manual
                && match addr.ip().to_canonical() {
                    IpAddr::V4(ip) => ip.is_private(),
                    IpAddr::V6(ip) => ip.is_unique_local(),
                };
            ((*source == RouteSource::Lan || manual_lan)
                && matches!(
                    routes::route_kind(target, *source),
                    RouteKind::Lan | RouteKind::Loopback
                )
                && !self.lan_retry.contains_key(&(peer, *addr)))
            .then_some((i, *addr))
        })?;
        order.get_mut(..=i)?.rotate_right(1);
        self.lan_retry
            .insert((peer, addr), now + Duration::from_secs(180));
        Some(addr)
    }

    /// `HookCtx::data_dialer`: HANYA bila kita klien TLS koneksi kendali hidup untuk
    /// `peer` (aktor memeriksa `LiveSession.dialer_is_local` dan memanggil ini hanya
    /// bila benar). Closure `DataDialer::cancellable`, dijalankan di pekerja milik kait:
    /// dial `RouteBook::active_target(peer)` yang sama dengan koneksi kendali ->
    /// `connect_trusted(.., Channel::Data, handshake_timeout)` ->
    /// `send_data_offer(offer)` -> `bind_data_with(&binding, offer)` ->
    /// `set_io_timeout(routes::params(class, ..).data_io_timeout)`. Rute tak
    /// tersedia (mis. link BLE sudah putus) = `open` gagal, BUKAN `None`. Rute BLE membuka
    /// kanal data logis pada link kendali yang sama (`BleShared::open_data`).
    pub fn data_dialer(
        &self,
        peer: DeviceId,
        binding: ControlBinding,
        class: RouteClass,
    ) -> Option<DataDialer> {
        let cx = self.dial_cx();
        let targets = self.dial_targets.clone();
        let io_timeout = routes::params(class, &Limits::default()).data_io_timeout;
        Some(DataDialer::cancellable(move |offer: OfferId, cancel| {
            // Rute dipilih SAAT open (K30-12): koneksi kendali yang sama.
            let target = lock(&targets).get(&peer).cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "The data route is unavailable")
            })?;
            let mut conn = before_data_offer(
                !matches!(target, RouteTarget::Ble(_)),
                || {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    if !binding.is_alive() || lock(&targets).get(&peer) != Some(&target) {
                        return Err(io::ErrorKind::NotConnected.into());
                    }
                    Ok(())
                },
                || {
                    let (stream, timeout) = cx.data_stream(&target, peer)?;
                    connect_trusted(
                        stream,
                        &cx.identity,
                        &cx.trust,
                        peer,
                        Channel::Data,
                        timeout,
                    )
                    .map_err(io_of)
                },
            )?;
            conn.send_data_offer(offer)?;
            conn.bind_data_with(&binding, offer).map_err(io_of)?;
            conn.set_io_timeout(io_timeout)?;
            Ok(conn)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_setup_retries_once_only_for_early_tcp_transport_failures() {
        use io::ErrorKind::*;
        for (tcp, kind, expected) in [
            (true, ConnectionReset, 2),
            (false, ConnectionReset, 1),
            (true, PermissionDenied, 1),
            (true, InvalidData, 1),
            (true, NotConnected, 1),
            (true, Interrupted, 1),
        ] {
            let mut calls = 0;
            let result = before_data_offer(
                tcp,
                || Ok(()),
                || {
                    calls += 1;
                    Err::<(), _>(kind.into())
                },
            );
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(calls, expected);
        }
    }

    #[test]
    fn cancelled_or_replaced_transfer_stops_before_retry_or_sending_the_offer() {
        use std::cell::Cell;
        for connected in [false, true] {
            let calls = Cell::new(0);
            let result = before_data_offer(
                true,
                || {
                    if calls.get() > 0 {
                        Err(io::ErrorKind::Interrupted.into())
                    } else {
                        Ok(())
                    }
                },
                || {
                    calls.set(calls.get() + 1);
                    if connected {
                        Ok(())
                    } else {
                        Err(io::ErrorKind::ConnectionRefused.into())
                    }
                },
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn silent_first_address_leaves_time_for_loopback_fallback() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let reachable = listener.local_addr().unwrap();
        let silent = SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], reachable.port()));
        let budget = Duration::from_secs(2);
        let mut tried = Vec::new();
        let (stream, connected) = connect_resolved(
            &[silent, reachable],
            Instant::now() + budget,
            |addr, timeout| {
                tried.push(*addr);
                if *addr == silent {
                    assert!(timeout <= budget / 2);
                    return Err(io::ErrorKind::TimedOut.into());
                }
                TcpStream::connect_timeout(addr, timeout)
            },
        )
        .unwrap();
        assert_eq!(tried, [silent, reachable]);
        assert_eq!(connected, reachable);
        assert!(stream.nodelay().unwrap());
        let result = connect_resolved(&[reachable], Instant::now(), |_, _| panic!("expired"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}

#[cfg(test)]
pub(crate) mod test_remap {
    use std::net::SocketAddr;
    use std::sync::Mutex;
    static MAP: Mutex<Vec<(SocketAddr, SocketAddr)>> = Mutex::new(Vec::new());
    pub fn set(from: SocketAddr, to: SocketAddr) {
        MAP.lock().unwrap().push((from, to));
    }
    pub fn get(a: SocketAddr) -> SocketAddr {
        MAP.lock()
            .unwrap()
            .iter()
            .find(|(f, _)| *f == a)
            .map_or(a, |(_, t)| *t)
    }
}
