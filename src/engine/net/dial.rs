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
    ) -> Result<(Connection, Message, Option<SocketAddr>), DialError> {
        let opened = self
            .open(target, connect_timeout)
            .map_err(|e| dial_error_io(&e))?;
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

    pub fn has_control_route(&self, peer: DeviceId) -> bool {
        self.routes.has_targets(peer, self.ble.is_some())
            || (self.ble.is_some() && !self.ble_cands.is_empty())
    }

    pub(in crate::engine) fn tailnet_only(&self, peer: DeviceId) -> bool {
        use crate::proto::RouteKind;
        let mut has_tailnet = false;
        for (target, source) in self.routes.attempt_order(peer) {
            match routes::route_kind(&target, source) {
                RouteKind::Lan | RouteKind::Loopback => return false,
                RouteKind::Tailscale => has_tailnet = true,
                RouteKind::Ble => {}
            }
        }
        has_tailnet
    }

    /// Dial kendali ke `peer` menurut `RouteBook::attempt_order(peer)` (snapshot saat
    /// dipanggil). Pekerja: resolve (`Host`) -> `TcpStream::connect_timeout` ->
    /// `transport::connect_trusted(.., Channel::Control, handshake_timeout)` ->
    /// bacaan awal (lihat dokumentasi modul) -> `NetEvent::Dialed`; semua gagal ->
    /// `NetEvent::DialFailed`. TIDAK memanggil `mark_ok/mark_failed` (aktor yang
    /// memutuskan setelah `Hello`; lihat [`Net::note_connected`]).
    /// Satu pekerja per peer sekaligus; aktor menegakkan lewat `DialState.inflight`.
    /// ponytail: gagal membuat thread pekerja tak dilaporkan (aktor tak boleh mengirim
    /// ke kanalnya sendiri secara blocking); `DialState.inflight` aktor perlu tenggat sendiri.
    pub fn dial_control(&mut self, peer: DeviceId) -> bool {
        let mut order = self.routes.attempt_order(peer);
        if self.ble.is_some() {
            // Coba kandidat BLE yang belum tercatat sesudah rute IP. Sertifikat
            // tetap dipaku ke peer, termasuk saat pengenal BLE berubah.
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
        let cx = self.dial_cx();
        let started = spawn_named("tetituts-dial", move || {
            let mut errors = Vec::new();
            let ip_budget = Instant::now() + cx.timeout.saturating_mul(4);
            for (target, _source) in order {
                if !matches!(target, RouteTarget::Ble(_)) && Instant::now() >= ip_budget {
                    continue;
                }
                let timeout = control_connect_timeout(&target, promoted, cx.timeout);
                match cx.control(peer, &target, timeout) {
                    Ok((conn, first, remote)) => {
                        cx.ev.net(NetEvent::Dialed {
                            peer,
                            target,
                            conn,
                            first,
                            remote,
                        });
                        return;
                    }
                    Err(error) => errors.push((target, error)),
                }
            }
            cx.ev.net(NetEvent::DialFailed { peer, errors });
        })
        .is_ok();
        if !started {
            if let Some(addr) = promoted {
                self.lan_retry.remove(&(peer, addr));
            }
        }
        started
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
    /// bila benar). Closure `DataDialer::from_fn`, dijalankan di pekerja milik kait:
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
        Some(DataDialer::from_fn(move |offer: OfferId| {
            // Rute dipilih SAAT open (K30-12): koneksi kendali yang sama.
            let target = lock(&targets).get(&peer).cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "The data route is unavailable")
            })?;
            let (stream, timeout) = cx.data_stream(&target, peer)?;
            let mut conn = connect_trusted(
                stream,
                &cx.identity,
                &cx.trust,
                peer,
                Channel::Data,
                timeout,
            )
            .map_err(io_of)?;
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
