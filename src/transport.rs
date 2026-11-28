//! Authenticated, bounded IP transport for pre-paired peers.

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
