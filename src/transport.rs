//! Authenticated, bounded IP transport for pre-paired peers.

use crate::link::{ControlBinding, DATA_BIND_CONTEXT, EXPORTER_CONTROL_BIND};
use crate::pairing::fingerprint;
use crate::proto::{DeviceId, OfferId};
use ring::hmac;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

pub const MAX_FRAME_BYTES: usize = 64 * 1024;
const CONTROL: &[u8] = b"tetituts/control/1";
const DATA: &[u8] = b"tetituts/data/1";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Control,
    Data,
}

impl Channel {
    fn protocol(self) -> &'static [u8] {
        match self {
            Self::Control => CONTROL,
            Self::Data => DATA,
        }
    }

    fn from_protocol(protocol: Option<&[u8]>) -> io::Result<Self> {
        match protocol {
            Some(CONTROL) => Ok(Self::Control),
            Some(DATA) => Ok(Self::Data),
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

    pub fn connect(
        &self,
        socket: TcpStream,
        server_name: ServerName<'static>,
        channel: Channel,
        timeout: Duration,
    ) -> Result<Connection> {
        let mut config = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_root_certificates(self.peer_roots()?)
            .with_client_auth_cert(vec![self.certificate.clone()], self.key.clone_key())?;
        config.alpn_protocols = vec![channel.protocol().to_vec()];
        let tls = ClientConnection::new(Arc::new(config), server_name)?;
        self.handshake(tls.into(), socket, timeout)
    }

    pub fn accept(&self, socket: TcpStream, timeout: Duration) -> Result<Connection> {
        let verifier = WebPkiClientVerifier::builder(Arc::new(self.peer_roots()?)).build()?;
        let mut config = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![self.certificate.clone()], self.key.clone_key())?;
        config.alpn_protocols = vec![CONTROL.to_vec(), DATA.to_vec()];
        let tls = ServerConnection::new(Arc::new(config))?;
        self.handshake(tls.into(), socket, timeout)
    }

    fn handshake(
        &self,
        mut tls: rustls::Connection,
        socket: TcpStream,
        timeout: Duration,
    ) -> Result<Connection> {
        let mut socket = DeadlineSocket::new(socket, timeout)?;
        while tls.is_handshaking() {
            tls.complete_io(&mut socket)?;
        }
        let certificate = tls.peer_certificates().and_then(|chain| chain.first());
        if certificate != Some(&self.peer) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unexpected peer certificate",
            )
            .into());
        }
        let channel = Channel::from_protocol(tls.alpn_protocol())?;
        Ok(Connection {
            tls,
            socket,
            channel,
            control_lifetime: (channel == Channel::Control).then(|| Arc::new(())),
            bound_control: None,
            data_offer: None,
            failed: false,
        })
    }
}

/// A framing connection for one peer. Callers authorize operations carried in frames.
pub struct Connection {
    tls: rustls::Connection,
    socket: DeadlineSocket,
    channel: Channel,
    control_lifetime: Option<Arc<()>>,
    bound_control: Option<Weak<()>>,
    /// Opener sent (dialer) or read (acceptor) on a data connection; one use.
    data_offer: Option<OfferId>,
    failed: bool,
}

/// A cancellable connection handle with no access to unencrypted I/O.
pub struct ShutdownHandle(TcpStream);

impl ShutdownHandle {
    pub fn shutdown(&self) -> io::Result<()> {
        self.0.shutdown(Shutdown::Both)
    }
}

impl Connection {
    pub fn shutdown_handle(&self) -> io::Result<ShutdownHandle> {
        self.socket.socket.try_clone().map(ShutdownHandle)
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    /// Data frames are available only after binding to an authorized control connection.
    pub fn read_frame(&mut self) -> io::Result<Vec<u8>> {
        self.require_ready()?;
        let result = self.read_raw();
        self.finish_io(result)
    }

    pub fn write_frame(&mut self, payload: &[u8]) -> io::Result<()> {
        self.require_ready()?;
        let result = self.write_raw(payload);
        self.finish_io(result)
    }

    /// Both endpoints call this for a one-use offer accepted over the given
    /// control connection. The caller checks permissions, revocation and
    /// offer lifetime before calling and throughout delivery.
    pub fn bind_data(&mut self, control: &Self, offer_id: [u8; 16]) -> Result<()> {
        if self.channel != Channel::Data || self.bound_control.is_some() || self.failed {
            return Err(invalid_data("expected an unbound data connection").into());
        }
        let result = self.exchange_binding(control, offer_id);
        if result.is_err() {
            self.close_failed();
        }
        result?;
        self.bound_control = control.control_lifetime.as_ref().map(Arc::downgrade);
        Ok(())
    }

    fn exchange_binding(&mut self, control: &Self, offer_id: [u8; 16]) -> Result<()> {
        if control.control_lifetime.is_none()
            || self.tls.peer_certificates() != control.tls.peer_certificates()
        {
            return Err(invalid_data("expected the same authenticated peer on control").into());
        }
        let data_context = self.tls.export_keying_material(
            [0; 32],
            b"EXPORTER-Tetituts-Data-v1",
            Some(&offer_id),
        )?;
        let proof_pair = control.tls.export_keying_material(
            [0; 64],
            b"EXPORTER-Tetituts-Control-v1",
            Some(&data_context),
        )?;
        let (client_proof, server_proof) = proof_pair.split_at(32);
        let (own, expected) = match self.tls {
            rustls::Connection::Client(_) => (client_proof, server_proof),
            rustls::Connection::Server(_) => (server_proof, client_proof),
        };
        self.write_raw(own)?;
        let peer = self.read_raw()?;
        if !bool::from(peer.as_slice().ct_eq(expected)) {
            return Err(invalid_data("data binding did not match the control session").into());
        }
        Ok(())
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

    /// `DeviceId` (sidik jari sertifikat) peer koneksi ini. Dipakai pendengar
    /// (WS-30) untuk memilih `ControlBinding` koneksi data yang baru diterima.
    pub fn peer_device(&self) -> io::Result<DeviceId> {
        self.tls
            .peer_certificates()
            .and_then(|chain| chain.first())
            .map(fingerprint)
            .ok_or_else(|| invalid_data("missing peer certificate"))
    }

    /// Ganti tenggat I/O per frame untuk operasi berikutnya (D-13: setelah
    /// koneksi data terikat, tenggat jabat tangan 2 detik diganti nilai kelas
    /// rute, cepat 30 detik, lambat 120 detik). Nol ditolak `InvalidInput`.
    /// Tenggat berlaku per frame: dihitung ulang di awal setiap baca/tulis frame.
    /// Tenggat habis muncul sebagai `TimedOut` atau, dari soket Unix, `WouldBlock`;
    /// pemanggil memperlakukan keduanya sebagai tenggat habis.
    ///
    /// Koneksi data yang BELUM terikat ditolak `InvalidInput`: sebelum
    /// `bind_data_with` sukses berlaku anggaran penyiapan D-06 (2 detik), dan
    /// pemanggil tidak boleh memperpanjangnya (review WS-04 ulang-1 B-2).
    /// Koneksi yang sudah gagal ditolak `BrokenPipe`. Pada koneksi kendali
    /// nilai diterima (tidak dipakai jalur kait; mux WS-12 memakai
    /// `into_nonblocking` dan tenggatnya sendiri).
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
        self.socket.timeout = timeout;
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

    /// Acceptor of a data connection: reads the opener once, bounded by the socket deadline.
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
        let _ = self.socket.socket.shutdown(Shutdown::Both);
    }

    fn read_raw(&mut self) -> io::Result<Vec<u8>> {
        self.socket.restart()?;
        match &mut self.tls {
            rustls::Connection::Client(tls) => {
                read_frame(&mut rustls::Stream::new(tls, &mut self.socket))
            }
            rustls::Connection::Server(tls) => {
                read_frame(&mut rustls::Stream::new(tls, &mut self.socket))
            }
        }
    }

    fn write_raw(&mut self, payload: &[u8]) -> io::Result<()> {
        self.socket.restart()?;
        match &mut self.tls {
            rustls::Connection::Client(tls) => {
                write_frame(&mut rustls::Stream::new(tls, &mut self.socket), payload)
            }
            rustls::Connection::Server(tls) => {
                write_frame(&mut rustls::Stream::new(tls, &mut self.socket), payload)
            }
        }
    }
}

// A deadline spans the entire operation even when individual reads make progress.
struct DeadlineSocket {
    socket: TcpStream,
    timeout: Duration,
    deadline: Instant,
}

impl DeadlineSocket {
    fn new(socket: TcpStream, timeout: Duration) -> io::Result<Self> {
        socket.set_nodelay(true)?;
        let mut bounded = Self {
            socket,
            timeout,
            deadline: Instant::now(),
        };
        bounded.restart()?;
        Ok(bounded)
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
}

impl Read for DeadlineSocket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(buffer)
    }
}

impl Write for DeadlineSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_frame(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    if !(1..=MAX_FRAME_BYTES).contains(&length) {
        return Err(invalid_data("invalid frame length"));
    }
    let mut payload = vec![0; length];
    input.read_exact(&mut payload)?;
    Ok(payload)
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
mod tests {
    use super::*;
    use rcgen::{generate_simple_self_signed, CertifiedKey, KeyPair};
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use std::net::{SocketAddr, TcpListener};
    use std::thread;

    const TIMEOUT: Duration = Duration::from_secs(5);
    const NAME: &str = "tetituts.local";
    const OFFER: [u8; 16] = [7; 16];

    fn certificate() -> CertifiedKey<KeyPair> {
        generate_simple_self_signed(vec![NAME.into()]).unwrap()
    }

    fn credentials(own: &CertifiedKey<KeyPair>, peer: &CertifiedKey<KeyPair>) -> Credentials {
        Credentials {
            certificate: own.cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(own.signing_key.serialize_der()).into(),
            peer: peer.cert.der().clone(),
        }
    }

    fn connect(credentials: &Credentials, address: SocketAddr, channel: Channel) -> Connection {
        credentials
            .connect(
                TcpStream::connect_timeout(&address, TIMEOUT).unwrap(),
                ServerName::try_from(NAME).unwrap(),
                channel,
                TIMEOUT,
            )
            .unwrap()
    }

    #[test]
    fn one_listener_negotiates_both_channels_and_exchanges_frames() {
        let client_cert = certificate();
        let server_cert = certificate();
        let client = credentials(&client_cert, &server_cert);
        let server = credentials(&server_cert, &client_cert);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut control = server
                .accept(listener.accept().unwrap().0, TIMEOUT)
                .unwrap();
            assert_eq!(control.channel(), Channel::Control);
            assert_eq!(control.read_frame().unwrap(), b"offer");
            control.write_frame(b"accepted").unwrap();

            let mut data = server
                .accept(listener.accept().unwrap().0, TIMEOUT)
                .unwrap();
            assert_eq!(data.channel(), Channel::Data);
            assert_eq!(
                data.read_frame().unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            data.bind_data(&control, OFFER).unwrap();
            assert_eq!(data.read_frame().unwrap(), b"request");
            data.write_frame(b"reply").unwrap();
        });
        let mut control = connect(&client, address, Channel::Control);
        control.write_frame(b"offer").unwrap();
        assert_eq!(control.read_frame().unwrap(), b"accepted");
        let mut data = connect(&client, address, Channel::Data);
        assert_eq!(
            data.write_frame(b"unbound").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        data.bind_data(&control, OFFER).unwrap();
        data.write_frame(b"request").unwrap();
        assert_eq!(data.read_frame().unwrap(), b"reply");
        drop(control);
        assert_eq!(
            data.write_frame(b"late").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        handle.join().unwrap();
    }

    #[test]
    fn data_binding_must_match_offer_and_exact_control_connection() {
        for use_different_control in [false, true] {
            let client_cert = certificate();
            let server_cert = certificate();
            let client = credentials(&client_cert, &server_cert);
            let server = credentials(&server_cert, &client_cert);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let handle = thread::spawn(move || {
                let accept = || {
                    server
                        .accept(listener.accept().unwrap().0, TIMEOUT)
                        .unwrap()
                };
                let control = accept();
                let _other = accept();
                let mut data = accept();
                assert!(data.bind_data(&control, OFFER).is_err());
                assert_eq!(
                    data.read_frame().unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
            });
            let control = connect(&client, address, Channel::Control);
            let other = connect(&client, address, Channel::Control);
            let mut data = connect(&client, address, Channel::Data);
            let (control, offer) = if use_different_control {
                (&other, OFFER)
            } else {
                (&control, [9; 16])
            };
            assert!(data.bind_data(control, offer).is_err());
            assert_eq!(
                data.write_frame(b"replay").unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            handle.join().unwrap();
        }
    }

    struct Rig {
        client: Credentials,
        server: Credentials,
        listener: TcpListener,
        address: SocketAddr,
    }

    fn rig() -> Rig {
        let client_cert = certificate();
        let server_cert = certificate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        Rig {
            client: credentials(&client_cert, &server_cert),
            server: credentials(&server_cert, &client_cert),
            address: listener.local_addr().unwrap(),
            listener,
        }
    }

    fn accept(server: &Credentials, listener: &TcpListener) -> Connection {
        server
            .accept(listener.accept().unwrap().0, TIMEOUT)
            .unwrap()
    }

    fn session(connection: &Connection, generation: u64) -> (Arc<()>, ControlBinding) {
        let owner = Arc::new(());
        let binding = connection
            .control_binding(Arc::downgrade(&owner), generation)
            .unwrap();
        (owner, binding)
    }

    #[test]
    fn control_binding_secret_matches_and_is_control_only() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let data = accept(&server, &listener);
            let (_owner, binding) = session(&control, 3);
            (
                *binding.secret(),
                binding.peer(),
                control.exporter(b"label", b"ctx").unwrap(),
                data.control_binding(Weak::new(), 1).is_err(),
            )
        });
        let control = connect(&client, address, Channel::Control);
        let data = connect(&client, address, Channel::Data);
        let (_owner, binding) = session(&control, 3);
        assert!(data.control_binding(Weak::new(), 1).is_err());
        let (secret, server_peer, exported, data_refused) = handle.join().unwrap();
        assert!(data_refused);
        assert_eq!(&secret, binding.secret());
        assert_eq!(binding.generation(), 3);
        assert_eq!(exported, control.exporter(b"label", b"ctx").unwrap());
        assert_ne!(exported, control.exporter(b"label", b"other").unwrap());
        // Each side's peer is the other certificate.
        assert_ne!(server_peer, binding.peer());
    }

    #[test]
    fn two_data_connections_arrive_reversed_and_bind_to_their_own_offers() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let (first, second) = ([1u8; 16], [2u8; 16]);
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            let mut seen = Vec::new();
            for _ in 0..2 {
                let mut data = accept(&server, &listener);
                let offer = data.read_data_offer().unwrap();
                data.bind_data_with(&binding, offer).unwrap();
                assert_eq!(data.read_frame().unwrap(), offer);
                data.write_frame(&offer).unwrap();
                seen.push(offer);
            }
            seen
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        for offer in [second, first] {
            let mut data = connect(&client, address, Channel::Data);
            data.send_data_offer(offer).unwrap();
            data.bind_data_with(&binding, offer).unwrap();
            data.write_frame(&offer).unwrap();
            assert_eq!(data.read_frame().unwrap(), offer);
        }
        assert_eq!(handle.join().unwrap(), vec![second, first]);
    }

    #[test]
    fn wrong_offer_or_foreign_session_proof_is_rejected() {
        // (client binding, server binding, client bind offer)
        for (client_index, server_index, client_offer) in [(0, 0, [9u8; 16]), (1, 0, OFFER)] {
            let Rig {
                client,
                server,
                listener,
                address,
            } = rig();
            let handle = thread::spawn(move || {
                let control = accept(&server, &listener);
                let other = accept(&server, &listener);
                let (_o1, binding) = session(&control, 1);
                let (_o2, other_binding) = session(&other, 2);
                let bindings = [binding, other_binding];
                let mut data = accept(&server, &listener);
                let offer = data.read_data_offer().unwrap();
                assert_eq!(offer, OFFER);
                assert!(data.bind_data_with(&bindings[server_index], offer).is_err());
                assert_eq!(
                    data.read_frame().unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
            });
            let control = connect(&client, address, Channel::Control);
            let other = connect(&client, address, Channel::Control);
            let (_o1, binding) = session(&control, 1);
            let (_o2, other_binding) = session(&other, 2);
            let bindings = [binding, other_binding];
            let mut data = connect(&client, address, Channel::Data);
            data.send_data_offer(OFFER).unwrap();
            assert!(data
                .bind_data_with(&bindings[client_index], client_offer)
                .is_err());
            assert_eq!(
                data.write_frame(b"replay").unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            handle.join().unwrap();
        }
    }

    #[test]
    fn binding_without_opener_is_rejected() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let _session = session(&control, 1);
            let mut data = accept(&server, &listener);
            assert!(data.read_data_offer().is_err());
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        let mut data = connect(&client, address, Channel::Data);
        assert!(data.bind_data_with(&binding, OFFER).is_err());
        handle.join().unwrap();
    }

    #[test]
    fn data_opener_is_accepted_only_once() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            let mut data = accept(&server, &listener);
            assert!(
                data.send_data_offer(OFFER).is_err(),
                "acceptor does not send"
            );
            assert_eq!(data.read_data_offer().unwrap(), OFFER);
            assert!(data.read_data_offer().is_err());
            assert_eq!(
                data.read_frame().unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            data.bind_data_with(&binding, OFFER).unwrap();
            assert_eq!(data.read_frame().unwrap(), b"ok");
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        let mut data = connect(&client, address, Channel::Data);
        assert!(data.read_data_offer().is_err(), "dialer does not read");
        data.send_data_offer(OFFER).unwrap();
        assert!(data.send_data_offer(OFFER).is_err());
        assert_eq!(
            data.write_frame(b"early").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        // The refused second opener leaves the connection usable.
        data.bind_data_with(&binding, OFFER).unwrap();
        data.write_frame(b"ok").unwrap();
        handle.join().unwrap();
        // Control connections carry no opener at all.
        let mut control = control;
        assert!(control.send_data_offer(OFFER).is_err());
        assert!(control.read_data_offer().is_err());
    }

    #[test]
    fn data_io_dies_with_session_token_and_stale_bindings_stay_dead_after_reconnect() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let (offer_two, offer_three) = ([2u8; 16], [3u8; 16]);
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (owner, stale) = session(&control, 1);
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            data.bind_data_with(&stale, offer).unwrap();
            assert_eq!(data.read_frame().unwrap(), b"ping");
            data.write_frame(b"pong").unwrap();
            drop(owner);
            assert_eq!(
                data.read_frame().unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            let mut late = accept(&server, &listener);
            let offer = late.read_data_offer().unwrap();
            assert!(late.bind_data_with(&stale, offer).is_err());

            let control = accept(&server, &listener);
            let (_owner, fresh) = session(&control, 2);
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            data.bind_data_with(&fresh, offer).unwrap();
            assert_eq!(data.read_frame().unwrap(), b"again");
        });
        let control = connect(&client, address, Channel::Control);
        let (owner, stale) = session(&control, 1);
        let worker_copy = stale.clone();
        let mut data = connect(&client, address, Channel::Data);
        data.send_data_offer(OFFER).unwrap();
        data.bind_data_with(&stale, OFFER).unwrap();
        data.write_frame(b"ping").unwrap();
        assert_eq!(data.read_frame().unwrap(), b"pong");
        drop(owner);
        assert!(!worker_copy.is_alive());
        assert_eq!(
            data.write_frame(b"late").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        let mut late = connect(&client, address, Channel::Data);
        late.send_data_offer(offer_two).unwrap();
        assert!(late.bind_data_with(&worker_copy, offer_two).is_err());

        // Same peer reconnects: new control connection, new token.
        let control = connect(&client, address, Channel::Control);
        let (_owner, fresh) = session(&control, 2);
        assert_eq!(fresh.peer(), worker_copy.peer());
        assert!(fresh.is_alive());
        assert!(!worker_copy.is_alive());
        let mut data = connect(&client, address, Channel::Data);
        data.send_data_offer(offer_three).unwrap();
        data.bind_data_with(&fresh, offer_three).unwrap();
        data.write_frame(b"again").unwrap();
        handle.join().unwrap();
    }

    /// Client proof for `offer`, same formula as `exchange_binding_with`.
    fn client_proof(data: &Connection, binding: &ControlBinding, offer: OfferId) -> Vec<u8> {
        let context = data.exporter(b"EXPORTER-Tetituts-Data-v1", &offer).unwrap();
        let key = hmac::Key::new(hmac::HMAC_SHA256, binding.secret());
        let mut input = Vec::new();
        input.extend_from_slice(DATA_BIND_CONTEXT);
        input.extend_from_slice(&context);
        input.extend_from_slice(b"client");
        hmac::sign(&key, &input).as_ref().to_vec()
    }

    #[test]
    fn second_opener_frame_on_the_wire_fails_server_binding() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            assert!(data.bind_data_with(&binding, offer).is_err());
            assert_eq!(
                data.read_frame().unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            assert_eq!(
                data.write_frame(b"x").unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        let mut data = connect(&client, address, Channel::Data);
        data.send_data_offer(OFFER).unwrap();
        // A malicious peer repeats the opener frame instead of a proof.
        data.write_raw(&OFFER).unwrap();
        let _ = data.bind_data_with(&binding, OFFER);
        handle.join().unwrap();
    }

    #[test]
    fn proof_computed_for_another_offer_is_rejected_by_the_server_hmac() {
        let (x, y) = (OFFER, [8u8; 16]);
        // Control case (proof for the opener's offer) must succeed, which also
        // validates the helper; the Y proof must fail in the HMAC comparison.
        for (proof_offer, accepted) in [(x, true), (y, false)] {
            let Rig {
                client,
                server,
                listener,
                address,
            } = rig();
            let handle = thread::spawn(move || {
                let control = accept(&server, &listener);
                let (_owner, binding) = session(&control, 1);
                let mut data = accept(&server, &listener);
                let offer = data.read_data_offer().unwrap();
                assert_eq!(offer, x);
                let result = data.bind_data_with(&binding, offer);
                if accepted {
                    result.unwrap();
                    data.write_frame(b"ok").unwrap();
                } else {
                    let error = result.unwrap_err().to_string();
                    assert!(error.contains("did not match"), "{error}");
                    assert_eq!(
                        data.read_frame().unwrap_err().kind(),
                        io::ErrorKind::BrokenPipe
                    );
                }
            });
            let control = connect(&client, address, Channel::Control);
            let (_owner, binding) = session(&control, 1);
            let mut data = connect(&client, address, Channel::Data);
            data.send_data_offer(x).unwrap();
            let proof = client_proof(&data, &binding, proof_offer);
            data.write_raw(&proof).unwrap();
            let _ = data.read_raw();
            if accepted {
                assert_eq!(data.read_raw().unwrap(), b"ok");
            }
            handle.join().unwrap();
        }
    }

    #[test]
    fn set_io_timeout_rejects_zero_and_replaces_the_deadline_per_frame() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            data.bind_data_with(&binding, offer).unwrap();
            thread::sleep(Duration::from_millis(600));
            data.write_frame(b"late").unwrap();
            // Held open until the client is done.
            let _ = data.read_frame();
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        let mut data = connect(&client, address, Channel::Data);
        // Unbound data connection: the D-06 setup budget cannot be extended.
        assert_eq!(
            data.set_io_timeout(Duration::from_secs(30))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        data.send_data_offer(OFFER).unwrap();
        assert_eq!(
            data.set_io_timeout(Duration::from_secs(30))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        data.bind_data_with(&binding, OFFER).unwrap();
        assert_eq!(
            data.set_io_timeout(Duration::ZERO).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        // The rejected zero left the connection usable; short, then longer.
        data.set_io_timeout(Duration::from_millis(300)).unwrap();
        data.set_io_timeout(Duration::from_secs(3)).unwrap();
        let started = Instant::now();
        assert_eq!(data.read_frame().unwrap(), b"late");
        assert!(started.elapsed() >= Duration::from_millis(400));
        // Shorter deadline applies to the next frame.
        data.set_io_timeout(Duration::from_millis(300)).unwrap();
        let started = Instant::now();
        let error = data.read_frame().unwrap_err();
        let waited = started.elapsed();
        // A socket read timeout surfaces as WouldBlock on Unix, TimedOut elsewhere.
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ),
            "{error:?}"
        );
        assert!(waited >= Duration::from_millis(250), "{waited:?}");
        assert!(waited < Duration::from_millis(1500), "{waited:?}");
        drop(data);
        handle.join().unwrap();
    }

    #[test]
    fn rejects_unpaired_client() {
        let server = certificate();
        let trusted = certificate();
        let unpaired = certificate();
        let unpaired = credentials(&unpaired, &server);
        let server = credentials(&server, &trusted);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect_timeout(&listener.local_addr().unwrap(), TIMEOUT).unwrap();
        let handle = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            assert!(server.accept(socket, TIMEOUT).is_err());
        });
        if let Ok(mut connection) = unpaired.connect(
            socket,
            ServerName::try_from(NAME).unwrap(),
            Channel::Control,
            TIMEOUT,
        ) {
            assert!(connection.read_frame().is_err());
        }
        handle.join().unwrap();
    }

    #[test]
    fn checks_frame_sizes_before_reading_payload() {
        for header in [0u32, MAX_FRAME_BYTES as u32 + 1] {
            assert_eq!(
                read_frame(&mut header.to_be_bytes().as_slice())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        assert_eq!(
            read_frame(&mut [0, 0, 0, 4, b'a', b'b', b'c'].as_slice())
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
