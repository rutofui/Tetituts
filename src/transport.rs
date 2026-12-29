//! Authenticated, bounded IP transport for pre-paired peers.

use crate::link::{ControlBinding, NbConnection, NbIo, DATA_BIND_CONTEXT, EXPORTER_CONTROL_BIND};
use crate::pairing::fingerprint;
use crate::ports::DuplexIo;
use crate::proto::{
    DeviceId, OfferId, ALPN_CONTROL, ALPN_DATA, ALPN_PAIR, ALPN_PAIR_V2, ALPN_STANDBY,
};
use ring::hmac;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{
    ClientConfig, ClientConnection, ConfigBuilder, RootCertStore, ServerConfig, ServerConnection,
    WantsVerifier,
};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

mod duplex;
mod multi;
mod verify;

pub use duplex::{BlockingDuplex, DuplexShutdown};
pub(crate) use multi::connect_standby;
pub use multi::{accept_any, connect_pairing, connect_trusted, is_unknown_ca, Accepted};
pub use verify::PairAcceptGate;

pub const MAX_FRAME_BYTES: usize = 64 * 1024;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type TlsBuilderResult<Side> =
    std::result::Result<ConfigBuilder<Side, WantsVerifier>, rustls::Error>;

// D-07 pins ring for the core. Keep its provider local so that other users of
// rustls in the desktop process cannot change how Tetituts verifies peers.
#[allow(deprecated)] // rustls 0.23.48 deprecated ring's provider for lack of post-quantum support.
static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> =
    LazyLock::new(|| Arc::new(rustls::crypto::ring::default_provider()));

pub(crate) fn tls_client_builder() -> TlsBuilderResult<ClientConfig> {
    ClientConfig::builder_with_provider(Arc::clone(&PROVIDER))
        .with_protocol_versions(&[&rustls::version::TLS13])
}

fn tls_server_builder() -> TlsBuilderResult<ServerConfig> {
    ServerConfig::builder_with_provider(Arc::clone(&PROVIDER))
        .with_protocol_versions(&[&rustls::version::TLS13])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Control,
    Data,
    /// Pairing channel (ALPN `pair/1` or `pair/2`). Frames are allowed after the handshake. Data
    /// binding, `control_binding` and `into_nonblocking` are unavailable.
    Pair,
}

impl Channel {
    fn protocol(self) -> &'static [u8] {
        match self {
            Self::Control => ALPN_CONTROL,
            Self::Data => ALPN_DATA,
            Self::Pair => ALPN_PAIR,
        }
    }

    fn from_protocol(protocol: Option<&[u8]>) -> io::Result<Self> {
        match protocol {
            Some(ALPN_CONTROL | ALPN_STANDBY) => Ok(Self::Control),
            Some(ALPN_DATA) => Ok(Self::Data),
            Some(ALPN_PAIR | ALPN_PAIR_V2) => Ok(Self::Pair),
            _ => Err(invalid_data("missing Tetituts channel")),
        }
    }
}

/// Provision both certificates through a verified pairing outside this layer.
pub struct Credentials {
    pub certificate: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
    pub peer: CertificateDer<'static>,
}

impl Credentials {
    fn peer_roots(&self) -> Result<RootCertStore> {
        let mut roots = RootCertStore::empty();
        roots.add(self.peer.clone())?;
        Ok(roots)
    }

    pub(crate) fn client_config(&self, channel: Channel) -> Result<Arc<ClientConfig>> {
        let mut config = tls_client_builder()?
            .with_root_certificates(self.peer_roots()?)
            .with_client_auth_cert(vec![self.certificate.clone()], self.key.clone_key())?;
        config.alpn_protocols = vec![channel.protocol().to_vec()];
        Ok(Arc::new(config))
    }

    pub(crate) fn server_config(&self, channels: &[Channel]) -> Result<Arc<ServerConfig>> {
        let verifier = WebPkiClientVerifier::builder_with_provider(
            Arc::new(self.peer_roots()?),
            Arc::clone(&PROVIDER),
        )
        .build()?;
        let mut config = tls_server_builder()?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![self.certificate.clone()], self.key.clone_key())?;
        config.alpn_protocols = channels.iter().map(|c| c.protocol().to_vec()).collect();
        Ok(Arc::new(config))
    }

    pub fn connect(
        &self,
        socket: TcpStream,
        server_name: ServerName<'static>,
        channel: Channel,
        timeout: Duration,
    ) -> Result<Connection> {
        let tls = ClientConnection::new(self.client_config(channel)?, server_name)?;
        self.handshake(tls.into(), socket, timeout)
    }

    pub fn accept(&self, socket: TcpStream, timeout: Duration) -> Result<Connection> {
        let tls = ServerConnection::new(self.server_config(&[Channel::Control, Channel::Data])?)?;
        self.handshake(tls.into(), socket, timeout)
    }

    fn handshake(
        &self,
        mut tls: rustls::Connection,
        socket: TcpStream,
        timeout: Duration,
    ) -> Result<Connection> {
        // The absolute setup deadline starts here.
        let mut io = Io::new(Stream::Tcp(socket), timeout)?;
        handshake_io(&mut tls, &mut io)?;
        let certificate = tls.peer_certificates().and_then(|chain| chain.first());
        if certificate != Some(&self.peer) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unexpected peer certificate",
            )
            .into());
        }
        let channel = Channel::from_protocol(tls.alpn_protocol())?;
        Ok(Connection::from_parts(tls, io, channel))
    }
}

/// Underlying TCP socket or nonblocking duplex stream.
pub enum Stream {
    Tcp(TcpStream),
    Duplex(Box<dyn DuplexIo>),
}

impl From<TcpStream> for Stream {
    fn from(socket: TcpStream) -> Self {
        Self::Tcp(socket)
    }
}

impl From<Box<dyn DuplexIo>> for Stream {
    fn from(io: Box<dyn DuplexIo>) -> Self {
        Self::Duplex(io)
    }
}

/// Complete the TLS handshake over `io` using its deadline. Flush pending TLS alerts before
/// returning an error.
fn handshake_io(tls: &mut rustls::Connection, io: &mut Io) -> io::Result<()> {
    while tls.is_handshaking() {
        if let Err(error) = tls.complete_io(io) {
            // On protocol errors `complete_io` already writes the alert. Try to flush any
            // remaining bytes and ignore write failures.
            while tls.wants_write() {
                match tls.write_tls(io) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            return Err(error);
        }
    }
    Ok(())
}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Global monotonic session generation counter starting at one.
pub(crate) fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// A framing connection for one peer. Callers authorize operations carried in frames.
pub struct Connection {
    tls: rustls::Connection,
    io: Io,
    channel: Channel,
    control_lifetime: Option<Arc<()>>,
    bound_control: Option<Weak<()>>,
    /// Opener sent (dialer) or read (acceptor) on a data connection; one use.
    data_offer: Option<OfferId>,
    /// Preserve partial frame headers and payloads across deadlines. Both `read_frame` and
    /// `poll_frame` use this buffer.
    partial: Vec<u8>,
    failed: bool,
}

/// A cancellable connection handle with no access to unencrypted I/O.
pub struct ShutdownHandle(ShutdownKind);

enum ShutdownKind {
    Tcp(TcpStream),
    Duplex(DuplexShutdown),
}

impl ShutdownHandle {
    pub fn shutdown(&self) -> io::Result<()> {
        match &self.0 {
            ShutdownKind::Tcp(socket) => socket.shutdown(Shutdown::Both),
            ShutdownKind::Duplex(handle) => {
                handle.shutdown();
                Ok(())
            }
        }
    }
}

impl Connection {
    /// The caller has checked the peer certificate and ALPN after the handshake. Control and Pair
    /// now use per-frame deadlines. Data keeps the absolute setup budget from `io` through binding
    /// until `set_io_timeout` changes it.
    fn from_parts(tls: rustls::Connection, mut io: Io, channel: Channel) -> Self {
        io.per_frame = channel != Channel::Data;
        Self {
            tls,
            io,
            channel,
            control_lifetime: (channel == Channel::Control).then(|| Arc::new(())),
            bound_control: None,
            data_offer: None,
            partial: Vec::new(),
            failed: false,
        }
    }

    /// Interrupt a blocking `Connection` from another thread and wake a waiting reader. After
    /// `into_nonblocking` the duplex stream moves to the mux and its handle becomes inert. A TCP
    /// socket clone can still shut down the stream. Always cancel nonblocking connections through
    /// `MuxHandle::close`.
    pub fn shutdown_handle(&self) -> io::Result<ShutdownHandle> {
        match &self.io.kind {
            IoKind::Tcp(socket) => socket.try_clone().map(ShutdownKind::Tcp),
            IoKind::Duplex(duplex) => Ok(ShutdownKind::Duplex(duplex.shutdown_handle())),
        }
        .map(ShutdownHandle)
    }

    /// Convert a live Control channel to an `NbConnection` for the nonblocking mux. Transfer the
    /// session token to `NbConnection::lifetime`. This is the only production path that creates
    /// the lifetime token and calls `control_binding`. Generations come from a global monotonic
    /// counter starting at one.
    pub fn into_nonblocking(mut self) -> io::Result<NbConnection> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "connection closed",
            ));
        }
        if self.channel != Channel::Control {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only a control connection can go non-blocking",
            ));
        }
        // NbConnection cannot take partial bytes. Prevent silent loss.
        if !self.partial.is_empty() {
            return Err(invalid_data("partial frame pending"));
        }
        let lifetime = self
            .control_lifetime
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "connection closed"))?;
        let binding = self.control_binding(Arc::downgrade(&lifetime), next_generation())?;
        let peer = self.peer_device()?;
        let Self { tls, io, .. } = self;
        let io = match io.kind {
            IoKind::Tcp(socket) => {
                socket.set_nonblocking(true)?;
                NbIo::Tcp(mio::net::TcpStream::from_std(socket))
            }
            IoKind::Duplex(duplex) => NbIo::Generic(duplex.into_inner()?),
        };
        Ok(NbConnection {
            tls,
            io,
            peer,
            lifetime,
            binding,
        })
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    pub(crate) fn is_standby(&self) -> bool {
        self.tls.alpn_protocol() == Some(ALPN_STANDBY)
    }

    /// Use proposed permissions only when both sides negotiate `pair/2`.
    pub(crate) fn pairing_v2(&self) -> bool {
        self.tls.alpn_protocol() == Some(ALPN_PAIR_V2)
    }

    /// If both users decide simultaneously, an unread Confirm can cause a reset on close and
    /// discard the final Abort.
    pub(crate) fn finish_pairing(mut self) {
        debug_assert_eq!(self.channel, Channel::Pair);
        if matches!(self.io.kind, IoKind::Tcp(_)) {
            self.io.close_gracefully();
        }
    }

    /// Data frames are available only after binding to an authorized control connection.
    pub fn read_frame(&mut self) -> io::Result<Vec<u8>> {
        self.require_ready()?;
        let result = self.read_raw();
        self.finish_io(result)
    }

    /// Wait up to `wait` for a full frame. `Ok(None)` keeps the connection open and preserves
    /// partial bytes for `poll_frame` or `read_frame`. EOF, invalid frames and socket failures
    /// close the connection as in `read_frame`. An expired absolute setup deadline remains an
    /// error.
    pub fn poll_frame(&mut self, wait: Duration) -> io::Result<Option<Vec<u8>>> {
        self.require_ready()?;
        let saved = self.io.deadline;
        let per_frame = self.io.per_frame;
        let until = Instant::now()
            .checked_add(wait)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "wait too large"))?;
        self.io.deadline = if per_frame { until } else { until.min(saved) };
        #[cfg(windows)]
        {
            self.io.polling = true;
        }
        let result = self.read_step();
        #[cfg(windows)]
        {
            self.io.polling = false;
        }
        if !per_frame {
            self.io.deadline = saved;
        }
        match result {
            Err(e) if e.kind() == io::ErrorKind::TimedOut && (per_frame || until <= saved) => {
                Ok(None)
            }
            other => self.finish_io(other).map(Some),
        }
    }

    /// TLS 1.3 can complete on the client before the server rejects pairing.
    /// If the event loop was delayed, writing first can reset TCP and discard
    /// the queued alert. Let rustls process available bytes without waiting for
    /// a response from an open window. It retains partial records and frames.
    pub(crate) fn check_pairing_rejection(&mut self) -> io::Result<()> {
        debug_assert_eq!(self.channel, Channel::Pair);
        let IoKind::Tcp(socket) = &mut self.io.kind else {
            return Ok(());
        };
        socket.set_nonblocking(true)?;
        let pending = self.tls.read_tls(socket);
        socket.set_nonblocking(false)?;
        match pending {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => self
                .tls
                .process_new_packets()
                .map(|_| ())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn write_frame(&mut self, payload: &[u8]) -> io::Result<()> {
        self.require_ready()?;
        let result = self.write_raw(payload);
        self.finish_io(result)
    }

    /// TLS exporter of this connection (RFC 5705 / 8446 section 7.5), 32 bytes.
    pub fn exporter(&self, label: &[u8], context: &[u8]) -> io::Result<[u8; 32]> {
        self.tls
            .export_keying_material([0u8; 32], label, Some(context))
            .map_err(|_| invalid_data("TLS exporter unavailable"))
    }

    /// Derive the binding for data connections from this control connection.
    /// Call before the TLS state moves elsewhere. `lifetime` is the weak side of
    /// the session token held strongly only by the session owner.
    pub fn control_binding(
        &self,
        lifetime: Weak<()>,
        generation: u64,
    ) -> io::Result<ControlBinding> {
        if self.channel != Channel::Control || self.failed {
            return Err(invalid_data(
                "control binding needs a live control connection",
            ));
        }
        let secret = self
            .tls
            .export_keying_material([0u8; 32], EXPORTER_CONTROL_BIND, None)
            .map_err(|_| invalid_data("TLS exporter unavailable"))?;
        Ok(ControlBinding::new(
            secret,
            lifetime,
            self.peer_device()?,
            generation,
        ))
    }

    /// Peer `DeviceId` derived from its certificate fingerprint. The listener uses it to select a
    /// `ControlBinding` for a new data connection.
    pub fn peer_device(&self) -> io::Result<DeviceId> {
        self.tls
            .peer_certificates()
            .and_then(|chain| chain.first())
            .map(fingerprint)
            .ok_or_else(|| invalid_data("missing peer certificate"))
    }

    /// Set the timeout for subsequent frame I/O. After data binding, replace the two-second setup
    /// budget with 30 seconds on fast routes or 120 seconds on slow routes. Zero yields
    /// `InvalidInput`. Each frame read or write starts a fresh deadline once this call succeeds.
    /// Until then, even after `bind_data_with`, Data uses one absolute deadline from `accept` or
    /// `connect`. Normalize TCP timeout errors to `TimedOut`.
    ///
    /// An unbound data channel returns `InvalidInput` so the caller cannot extend the two-second
    /// D-06 setup budget before `bind_data_with` succeeds. A failed connection returns
    /// `BrokenPipe`. Control accepts the value, although the WS-12 mux uses `into_nonblocking` and
    /// its own deadlines.
    pub fn set_io_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "connection already failed",
            ));
        }
        if self.channel == Channel::Data && self.bound_control.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "data connection not bound yet",
            ));
        }
        if timeout.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero I/O timeout",
            ));
        }
        Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "I/O timeout too large"))?;
        self.io.timeout = timeout;
        self.io.per_frame = true;
        Ok(())
    }

    fn is_client(&self) -> bool {
        matches!(self.tls, rustls::Connection::Client(_))
    }

    /// Dialer of a data connection: first frame, exactly 16 bytes, once, before binding.
    pub fn send_data_offer(&mut self, offer: OfferId) -> io::Result<()> {
        if self.channel != Channel::Data
            || !self.is_client()
            || self.bound_control.is_some()
            || self.data_offer.is_some()
            || self.failed
        {
            return Err(invalid_data("data offer not allowed here"));
        }
        let result = self.write_raw(&offer);
        self.finish_io(result)?;
        self.data_offer = Some(offer);
        Ok(())
    }

    /// Acceptor of a data connection: reads the opener once, bounded by the
    /// single absolute setup deadline that started at `accept` (not restarted).
    pub fn read_data_offer(&mut self) -> io::Result<OfferId> {
        if self.channel != Channel::Data
            || self.is_client()
            || self.bound_control.is_some()
            || self.data_offer.is_some()
            || self.failed
        {
            return Err(invalid_data("data offer not allowed here"));
        }
        let result = self.read_raw();
        let frame = self.finish_io(result)?;
        let Ok(offer) = OfferId::try_from(frame.as_slice()) else {
            self.close_failed();
            return Err(invalid_data("data offer must be 16 bytes"));
        };
        self.data_offer = Some(offer);
        Ok(offer)
    }

    /// Both ends call this after the opener, with the binding derived from the
    /// control connection of the same peer. Afterwards the connection holds only
    /// a `Weak` of the session token and refuses I/O once it is gone.
    pub fn bind_data_with(&mut self, binding: &ControlBinding, offer: OfferId) -> Result<()> {
        if self.channel != Channel::Data || self.bound_control.is_some() || self.failed {
            return Err(invalid_data("expected an unbound data connection").into());
        }
        let result = self.exchange_binding_with(binding, offer);
        if result.is_err() {
            self.close_failed();
        }
        result?;
        self.bound_control = Some(binding.lifetime());
        Ok(())
    }

    fn exchange_binding_with(&mut self, binding: &ControlBinding, offer: OfferId) -> Result<()> {
        if self.data_offer != Some(offer) {
            return Err(invalid_data("offer differs from the opener").into());
        }
        if !binding.is_alive() {
            return Err(invalid_data("control session is gone").into());
        }
        if self.peer_device()? != binding.peer() {
            return Err(invalid_data("data peer differs from the control peer").into());
        }
        let data_context = self.exporter(b"EXPORTER-Tetituts-Data-v1", &offer)?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, binding.secret());
        let proof = |role: &[u8]| {
            let mut input = Vec::with_capacity(DATA_BIND_CONTEXT.len() + 32 + role.len());
            input.extend_from_slice(DATA_BIND_CONTEXT);
            input.extend_from_slice(&data_context);
            input.extend_from_slice(role);
            hmac::sign(&key, &input)
        };
        let (own, expected) = if self.is_client() {
            (proof(b"client"), proof(b"server"))
        } else {
            (proof(b"server"), proof(b"client"))
        };
        self.write_raw(own.as_ref())?;
        let peer = self.read_raw()?;
        if !bool::from(peer.as_slice().ct_eq(expected.as_ref())) {
            return Err(invalid_data("data binding did not match the control session").into());
        }
        Ok(())
    }

    fn require_ready(&self) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "connection closed",
            ));
        }
        if self.channel == Channel::Data {
            let control = self.bound_control.as_ref().ok_or_else(|| {
                io::Error::new(io::ErrorKind::PermissionDenied, "data channel is unbound")
            })?;
            if control.upgrade().is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "control connection closed",
                ));
            }
        }
        Ok(())
    }

    fn finish_io<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.close_failed();
        }
        result
    }

    fn close_failed(&mut self) {
        self.failed = true;
        self.control_lifetime = None;
        self.io.shutdown_write();
    }

    fn read_raw(&mut self) -> io::Result<Vec<u8>> {
        self.io.restart_if_per_frame()?;
        self.read_step()
    }

    /// Attempt one frame read with the current `io` deadline. Keep partial bytes in `partial`.
    fn read_step(&mut self) -> io::Result<Vec<u8>> {
        match &mut self.tls {
            rustls::Connection::Client(tls) => read_frame_resumable(
                &mut rustls::Stream::new(tls, &mut self.io),
                &mut self.partial,
            ),
            rustls::Connection::Server(tls) => read_frame_resumable(
                &mut rustls::Stream::new(tls, &mut self.io),
                &mut self.partial,
            ),
        }
    }

    fn write_raw(&mut self, payload: &[u8]) -> io::Result<()> {
        self.io.restart_if_per_frame()?;
        match &mut self.tls {
            rustls::Connection::Client(tls) => {
                write_frame(&mut rustls::Stream::new(tls, &mut self.io), payload)
            }
            rustls::Connection::Server(tls) => {
                write_frame(&mut rustls::Stream::new(tls, &mut self.io), payload)
            }
        }
    }
}

enum IoKind {
    Tcp(TcpStream),
    Duplex(BlockingDuplex),
}

/// Stream with an absolute deadline set by `Io::new`. Only `per_frame` mode restarts it for each
/// frame.
struct Io {
    kind: IoKind,
    timeout: Duration,
    deadline: Instant,
    per_frame: bool,
    #[cfg(windows)]
    polling: bool,
}

impl Io {
    fn new(stream: Stream, timeout: Duration) -> io::Result<Self> {
        let kind = match stream {
            Stream::Tcp(socket) => {
                socket.set_nodelay(true)?;
                IoKind::Tcp(socket)
            }
            Stream::Duplex(duplex) => IoKind::Duplex(BlockingDuplex::new(duplex)),
        };
        let mut io = Self {
            kind,
            timeout,
            deadline: Instant::now(),
            per_frame: false,
            #[cfg(windows)]
            polling: false,
        };
        io.restart()?;
        Ok(io)
    }

    fn restart(&mut self) -> io::Result<()> {
        if self.timeout.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero I/O timeout",
            ));
        }
        self.deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "I/O timeout too large"))?;
        Ok(())
    }

    fn restart_if_per_frame(&mut self) -> io::Result<()> {
        if self.per_frame {
            self.restart()
        } else {
            Ok(())
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "I/O deadline expired",
            ));
        }
        Ok(remaining)
    }

    fn shutdown(&self) {
        match &self.kind {
            IoKind::Tcp(socket) => {
                let _ = socket.shutdown(Shutdown::Both);
            }
            IoKind::Duplex(duplex) => duplex.shutdown_handle().shutdown(),
        }
    }

    fn shutdown_write(&self) {
        match &self.kind {
            IoKind::Tcp(socket) => {
                // Close only the write side so a Windows reset cannot discard sent frames.
                let _ = socket.shutdown(Shutdown::Write);
            }
            IoKind::Duplex(duplex) => duplex.shutdown_handle().shutdown(),
        }
    }

    /// Flush, shut down writes, then drain reads to EOF before fully closing. Limit the drain to
    /// about 250 ms or the remaining deadline, whichever is shorter. This prevents TCP resets from
    /// discarding TLS alerts or the final frame.
    fn close_gracefully(&mut self) {
        let _ = self.flush();
        if let IoKind::Tcp(socket) = &mut self.kind {
            let _ = socket.shutdown(Shutdown::Write);
            let limit = Instant::now() + Duration::from_millis(250);
            let limit = limit.min(self.deadline);
            let mut buffer = [0u8; 512];
            let mut drained = 0usize;
            while drained < MAX_FRAME_BYTES {
                let left = limit.saturating_duration_since(Instant::now());
                if left.is_zero() || socket.set_read_timeout(Some(left)).is_err() {
                    break;
                }
                match socket.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => drained += read,
                }
            }
        }
        self.shutdown();
    }
}

fn normalize_timeout(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            io::Error::new(io::ErrorKind::TimedOut, "I/O deadline expired")
        }
        _ => error,
    }
}

// A short SO_RCVTIMEO can leave a Windows recv pending as the pairing
// worker switches to sending a decision. Wait without issuing that recv.
#[cfg(windows)]
pub(crate) fn tcp_readable(socket: &TcpStream, timeout_ms: i32) -> io::Result<bool> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        WSAGetLastError, WSAPoll, POLLRDNORM, SOCKET_ERROR, WSAPOLLFD,
    };
    let mut fd = WSAPOLLFD {
        fd: socket.as_raw_socket() as _,
        events: POLLRDNORM,
        revents: 0,
    };
    // SAFETY: fd is a single writable descriptor and socket is live for
    // the duration of the call. A single reader consumes readiness.
    match unsafe { WSAPoll(&mut fd, 1, timeout_ms) } {
        SOCKET_ERROR => {
            // SAFETY: read the error before another Winsock call on this thread.
            Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }))
        }
        ready => Ok(ready > 0),
    }
}

impl Read for Io {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self.remaining()?;
        match &mut self.kind {
            IoKind::Tcp(socket) => {
                // Poll below rustls so already buffered data is consumed
                // immediately, even if the socket has no new bytes.
                #[cfg(windows)]
                if self.polling {
                    let mut left = remaining;
                    loop {
                        let ms = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128);
                        if tcp_readable(socket, ms as i32)? {
                            return socket.read(buffer).map_err(normalize_timeout);
                        }
                        left = self.deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Err(io::ErrorKind::TimedOut.into());
                        }
                    }
                }
                socket.set_read_timeout(Some(remaining))?;
                socket.read(buffer).map_err(normalize_timeout)
            }
            IoKind::Duplex(duplex) => {
                duplex.set_deadline(Some(self.deadline));
                duplex.read(buffer)
            }
        }
    }
}

impl Write for Io {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let remaining = self.remaining()?;
        match &mut self.kind {
            IoKind::Tcp(socket) => {
                socket.set_write_timeout(Some(remaining))?;
                socket.write(buffer).map_err(normalize_timeout)
            }
            IoKind::Duplex(duplex) => {
                duplex.set_deadline(Some(self.deadline));
                duplex.write(buffer)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.kind {
            IoKind::Tcp(socket) => socket.flush(),
            IoKind::Duplex(duplex) => duplex.flush(),
        }
    }
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
fn read_frame(input: &mut impl Read) -> io::Result<Vec<u8>> {
    read_frame_resumable(input, &mut Vec::new())
}

/// Read one frame and keep received bytes in `partial` so a later read can resume after errors
/// such as a timeout.
fn read_frame_resumable(input: &mut impl Read, partial: &mut Vec<u8>) -> io::Result<Vec<u8>> {
    loop {
        let need = match partial.get(..4) {
            None => 4,
            Some(header) => {
                let length = u32::from_be_bytes(header.try_into().expect("4 bytes")) as usize;
                if !(1..=MAX_FRAME_BYTES).contains(&length) {
                    return Err(invalid_data("invalid frame length"));
                }
                4 + length
            }
        };
        if partial.len() == need && need > 4 {
            let payload = partial.split_off(4);
            partial.clear();
            return Ok(payload);
        }
        let have = partial.len();
        partial.resize(need, 0);
        let read = input.read(&mut partial[have..]);
        match read {
            Ok(0) => {
                partial.truncate(have);
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(n) => partial.truncate(have + n),
            Err(e) => {
                partial.truncate(have);
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
}

fn write_frame(output: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    if !(1..=MAX_FRAME_BYTES).contains(&payload.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid frame length",
        ));
    }
    output.write_all(&(payload.len() as u32).to_be_bytes())?;
    output.write_all(payload)?;
    output.flush()
}

#[cfg(test)]
mod tests;
