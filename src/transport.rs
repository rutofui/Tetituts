//! Authenticated, bounded IP transport for pre-paired peers.

use crate::link::{ControlBinding, NbConnection, NbIo, DATA_BIND_CONTEXT, EXPORTER_CONTROL_BIND};
use crate::pairing::fingerprint;
use crate::ports::DuplexIo;
use crate::proto::{DeviceId, OfferId, ALPN_CONTROL, ALPN_DATA, ALPN_PAIR, ALPN_PAIR_V2};
use ring::hmac;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

mod duplex;
mod multi;
mod verify;

pub use duplex::{BlockingDuplex, DuplexShutdown};
pub use multi::{accept_any, connect_pairing, connect_trusted, is_unknown_ca, Accepted};
pub use verify::PairAcceptGate;

pub const MAX_FRAME_BYTES: usize = 64 * 1024;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Control,
    Data,
    /// Kanal pairing (ALPN `pair/1` atau `pair/2`): frame diizinkan setelah jabat tangan,
    /// tanpa pengikatan data, `control_binding` atau `into_nonblocking`.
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
            Some(ALPN_CONTROL) => Ok(Self::Control),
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
        config.alpn_protocols = vec![ALPN_CONTROL.to_vec(), ALPN_DATA.to_vec()];
        let tls = ServerConnection::new(Arc::new(config))?;
        self.handshake(tls.into(), socket, timeout)
    }

    fn handshake(
        &self,
        mut tls: rustls::Connection,
        socket: TcpStream,
        timeout: Duration,
    ) -> Result<Connection> {
        // Tenggat penyiapan absolut dimulai di sini.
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

/// Aliran bawah koneksi: soket TCP atau aliran dupleks non-blocking.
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

/// Jalankan jabat tangan TLS sampai selesai di atas `io` (tenggat `io`).
/// Alert TLS yang tertunda ditulis sebelum galat dikembalikan.
fn handshake_io(tls: &mut rustls::Connection, io: &mut Io) -> io::Result<()> {
    while tls.is_handshaking() {
        if let Err(error) = tls.complete_io(io) {
            // `complete_io` sudah menulis alert saat galat protokol; pastikan
            // sisa antrean tertulis (abaikan galat tulis).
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

/// Penghitung generasi sesi global, monoton, mulai dari 1.
fn next_generation() -> u64 {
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
    /// Byte frame yang sudah terbaca tetapi belum utuh (header + muatan); dipakai
    /// bersama oleh `read_frame` dan `poll_frame` agar tenggat tidak membuang byte.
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
    /// Koneksi siap pakai setelah jabat tangan; pemanggil sudah memeriksa
    /// sertifikat peer dan ALPN. Control dan Pair memakai tenggat per frame
    /// sejak sekarang; Data tetap pada anggaran penyiapan absolut `io` sampai
    /// `bind_data_with` sukses atau `set_io_timeout`.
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

    /// Pegangan untuk memutus koneksi dari thread lain (membangunkan pembaca yang
    /// menunggu). Berlaku untuk `Connection` blocking. Setelah `into_nonblocking`,
    /// pegangan untuk aliran dupleks menjadi no-op (aliran sudah dipindah ke mux),
    /// sedangkan untuk TCP klon soket masih mematikan aliran; jangan bergantung
    /// pada keduanya: pembatalan koneksi non-blocking memakai `MuxHandle::close`.
    pub fn shutdown_handle(&self) -> io::Result<ShutdownHandle> {
        match &self.io.kind {
            IoKind::Tcp(socket) => socket.try_clone().map(ShutdownKind::Tcp),
            IoKind::Duplex(duplex) => Ok(ShutdownKind::Duplex(duplex.shutdown_handle())),
        }
        .map(ShutdownHandle)
    }

    /// Ubah koneksi kendali menjadi `NbConnection` untuk mux non-blocking.
    /// Hanya kanal Control yang hidup. Token umur sesi pindah ke
    /// `NbConnection::lifetime`; ini SATU-SATUNYA tempat produksi yang membuat
    /// token umur dan memanggil `control_binding` (generasi dari penghitung
    /// global monoton mulai 1).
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
        // Byte parsial tidak ikut pindah ke NbConnection: jangan dibuang diam-diam.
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

    /// Hanya gunakan usulan izin jika kedua sisi menyepakati `pair/2`.
    pub(crate) fn pairing_v2(&self) -> bool {
        self.tls.alpn_protocol() == Some(ALPN_PAIR_V2)
    }

    /// Saat kedua pihak memutuskan bersamaan, Confirm yang belum dibaca
    /// dapat memicu RST saat soket ditutup dan menghilangkan Abort terakhir.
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

    /// Baca NON-DESTRUKTIF: tunggu paling lama `wait` untuk satu frame utuh.
    /// `Ok(None)` bila belum ada frame utuh; koneksi tetap hidup dan byte parsial
    /// disimpan untuk pembacaan berikutnya (`poll_frame`/`read_frame`). EOF atau
    /// galat nyata (frame tak valid, soket putus) menutup koneksi seperti
    /// `read_frame`. Tenggat absolut penyiapan (bila masih berlaku) tetap galat.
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

    /// `DeviceId` (sidik jari sertifikat) peer koneksi ini. Dipakai pendengar
    /// untuk memilih `ControlBinding` koneksi data yang baru diterima.
    pub fn peer_device(&self) -> io::Result<DeviceId> {
        self.tls
            .peer_certificates()
            .and_then(|chain| chain.first())
            .map(fingerprint)
            .ok_or_else(|| invalid_data("missing peer certificate"))
    }

    /// Ganti tenggat I/O per frame untuk operasi berikutnya (setelah
    /// koneksi data terikat, anggaran penyiapan 2 detik diganti nilai kelas
    /// rute, cepat 30 detik, lambat 120 detik). Nol ditolak `InvalidInput`.
    /// Sejak panggilan ini sukses, tenggat berlaku per frame: dihitung ulang di
    /// awal setiap baca/tulis frame. Sebelumnya (kanal Data setelah
    /// `bind_data_with`) berlaku SATU tenggat absolut sejak `accept`/`connect`
    /// yang tidak di-restart per frame. Tenggat habis muncul sebagai `TimedOut`
    /// (galat tenggat TCP dinormalkan).
    ///
    /// Koneksi data yang BELUM terikat ditolak `InvalidInput`: sebelum
    /// `bind_data_with` sukses berlaku anggaran penyiapan D-06 (2 detik), dan
    /// pemanggil tidak boleh memperpanjangnya.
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

    /// Satu usaha baca frame dengan tenggat `io` saat ini; byte parsial bertahan di `partial`.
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

/// Aliran bertenggat absolut. `Io::new` memulai tenggat; tenggat hanya
/// dimulai ulang per frame bila `per_frame` menyala.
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
                // Tutup hanya sisi tulis agar frame keluar yang sudah terkirim tidak dibatalkan RST di Windows.
                let _ = socket.shutdown(Shutdown::Write);
            }
            IoKind::Duplex(duplex) => duplex.shutdown_handle().shutdown(),
        }
    }

    /// Tutup tanpa membuang alert TLS atau frame terakhir: flush, tutup
    /// sisi tulis, kuras baca sampai EOF (maksimal ~250 ms atau sisa tenggat),
    /// baru tutup penuh. Tanpa ini RST TCP dapat menghapus alert di peer.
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

/// Baca satu frame; byte yang sudah masuk disimpan di `partial` sehingga galat
/// (mis. tenggat) tidak membuangnya dan pemanggilan berikutnya melanjutkan.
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
            let (_owner, binding) = session(&control, 1);
            let offer = data.read_data_offer().unwrap();
            assert_eq!(offer, OFFER);
            data.bind_data_with(&binding, offer).unwrap();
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
        let (owner, binding) = session(&control, 1);
        data.send_data_offer(OFFER).unwrap();
        data.bind_data_with(&binding, OFFER).unwrap();
        data.write_frame(b"request").unwrap();
        assert_eq!(data.read_frame().unwrap(), b"reply");
        drop(owner);
        assert_eq!(
            data.write_frame(b"late").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        handle.join().unwrap();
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

    fn dial(
        credentials: &Credentials,
        address: SocketAddr,
        channel: Channel,
        timeout: Duration,
    ) -> Result<Connection> {
        credentials.connect(
            TcpStream::connect_timeout(&address, TIMEOUT).unwrap(),
            ServerName::try_from(NAME).unwrap(),
            channel,
            timeout,
        )
    }

    fn error_kind(error: &(dyn std::error::Error + Send + Sync + 'static)) -> io::ErrorKind {
        error
            .downcast_ref::<io::Error>()
            .map_or(io::ErrorKind::Other, io::Error::kind)
    }

    fn is_timeout(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::TimedOut
    }

    #[test]
    fn channels_negotiate_the_proto_alpn_names() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let data = accept(&server, &listener);
            (
                control.tls.alpn_protocol().map(<[u8]>::to_vec),
                data.tls.alpn_protocol().map(<[u8]>::to_vec),
            )
        });
        let control = connect(&client, address, Channel::Control);
        let data = connect(&client, address, Channel::Data);
        assert_eq!(control.tls.alpn_protocol(), Some(ALPN_CONTROL));
        assert_eq!(data.tls.alpn_protocol(), Some(ALPN_DATA));
        let (server_control, server_data) = handle.join().unwrap();
        assert_eq!(server_control.as_deref(), Some(ALPN_CONTROL));
        assert_eq!(server_data.as_deref(), Some(ALPN_DATA));
        assert_eq!(ALPN_CONTROL, b"tetituts/control/2");
        for channel in [Channel::Control, Channel::Data, Channel::Pair] {
            assert_eq!(
                Channel::from_protocol(Some(channel.protocol())).unwrap(),
                channel
            );
        }
        assert!(Channel::from_protocol(Some(b"tetituts/control/1")).is_err());
        assert!(Channel::from_protocol(None).is_err());
    }

    #[test]
    fn acceptor_setup_budget_is_one_absolute_deadline_not_per_frame() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let step = Duration::from_millis(450);
        let setup = Duration::from_secs(1);
        // Hostile data dialer: handshake, then opener, proof and a late reply,
        // each step slower than nothing but below the timeout (3 x 0.45 s).
        let handle = thread::spawn(move || {
            let _control = dial(&client, address, Channel::Control, TIMEOUT).unwrap();
            let mut data = dial(&client, address, Channel::Data, TIMEOUT).unwrap();
            thread::sleep(step);
            data.send_data_offer(OFFER).unwrap();
            thread::sleep(step);
            thread::sleep(step);
            let _ = data.write_raw(&[0u8; 32]);
            thread::sleep(Duration::from_millis(300));
        });
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        let (socket, _) = listener.accept().unwrap();
        let started = Instant::now();
        let mut data = server.accept(socket, setup).unwrap();
        let offer = data.read_data_offer().unwrap();
        let error = data.bind_data_with(&binding, offer).unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(
            error_kind(error.as_ref()),
            io::ErrorKind::TimedOut,
            "{error}"
        );
        assert!(elapsed >= Duration::from_millis(900), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(2500), "{elapsed:?}");
        handle.join().unwrap();
    }

    #[test]
    fn dialer_setup_budget_is_one_absolute_deadline_from_connect() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let setup = Duration::from_secs(1);
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            let (socket, _) = listener.accept().unwrap();
            // Slow acceptor: handshake at ~0.6 s, proof only at ~1.2 s.
            thread::sleep(Duration::from_millis(600));
            let mut data = server.accept(socket, TIMEOUT).unwrap();
            let offer = data.read_data_offer().unwrap();
            thread::sleep(Duration::from_millis(600));
            let _ = data.bind_data_with(&binding, offer);
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        let started = Instant::now();
        let mut data = dial(&client, address, Channel::Data, setup).unwrap();
        data.send_data_offer(OFFER).unwrap();
        let error = data.bind_data_with(&binding, OFFER).unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(
            error_kind(error.as_ref()),
            io::ErrorKind::TimedOut,
            "{error}"
        );
        assert!(elapsed >= Duration::from_millis(900), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(2500), "{elapsed:?}");
        handle.join().unwrap();
    }

    #[test]
    fn budget_survives_bind_with_until_set_io_timeout_then_restarts_per_frame() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let setup = Duration::from_secs(1);
        let gap = Duration::from_millis(1300);
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            // Connection 1: only the absolute budget applies. The frame arrives
            // ~0.7 s after binding, inside a restarted 1 s budget but after the
            // absolute one (started at dial, ~0.5 s spent before binding).
            let (socket, _) = listener.accept().unwrap();
            let mut data = server.accept(socket, TIMEOUT).unwrap();
            let offer = data.read_data_offer().unwrap();
            data.bind_data_with(&binding, offer).unwrap();
            thread::sleep(Duration::from_millis(700));
            let _ = data.write_frame(b"late");
            // Connection 2: per-frame after set_io_timeout.
            let (socket, _) = listener.accept().unwrap();
            let mut data = server.accept(socket, TIMEOUT).unwrap();
            let offer = data.read_data_offer().unwrap();
            data.bind_data_with(&binding, offer).unwrap();
            data.set_io_timeout(Duration::from_secs(5)).unwrap();
            thread::sleep(gap);
            data.write_frame(b"one").unwrap();
            thread::sleep(gap);
            data.write_frame(b"two").unwrap();
            let _ = data.read_frame();
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);

        let mut data = dial(&client, address, Channel::Data, setup).unwrap();
        data.send_data_offer(OFFER).unwrap();
        thread::sleep(Duration::from_millis(500));
        data.bind_data_with(&binding, OFFER).unwrap();
        let started = Instant::now();
        // A per-frame restart after `bind_data_with` would give a fresh 1 s and
        // receive "late" (~0.7 s): only the absolute deadline makes this time out.
        let error = data
            .read_frame()
            .expect_err("bind_data_with must not restart the setup budget");
        let elapsed = started.elapsed();
        assert!(is_timeout(&error), "{error:?}");
        assert!(elapsed < Duration::from_millis(600), "{elapsed:?}");

        let mut data = dial(&client, address, Channel::Data, setup).unwrap();
        data.send_data_offer([5; 16]).unwrap();
        data.bind_data_with(&binding, [5; 16]).unwrap();
        data.set_io_timeout(Duration::from_millis(2000)).unwrap();
        let started = Instant::now();
        assert_eq!(data.read_frame().unwrap(), b"one");
        assert!(started.elapsed() >= Duration::from_millis(1000));
        // 2.6 s since the first frame's start exceeds 2 s: only per-frame restart passes.
        assert_eq!(data.read_frame().unwrap(), b"two");
        assert!(started.elapsed() >= Duration::from_millis(2400));
        drop(data);
        handle.join().unwrap();
    }

    #[test]
    fn control_deadline_restarts_per_frame() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let timeout = Duration::from_secs(1);
        let handle = thread::spawn(move || {
            let mut control = server
                .accept(listener.accept().unwrap().0, timeout)
                .unwrap();
            control.write_frame(b"a").unwrap();
            control.write_frame(b"b").unwrap();
            thread::sleep(Duration::from_millis(3500));
        });
        let mut control = dial(&client, address, Channel::Control, timeout).unwrap();
        assert_eq!(control.read_frame().unwrap(), b"a");
        thread::sleep(Duration::from_millis(1300));
        assert_eq!(control.read_frame().unwrap(), b"b");
        // Waiting inside one frame still ends at the per-frame timeout.
        let started = Instant::now();
        let error = control.read_frame().unwrap_err();
        assert!(is_timeout(&error), "{error:?}");
        assert!(started.elapsed() >= Duration::from_millis(900));
        drop(control);
        handle.join().unwrap();
    }

    #[test]
    fn into_nonblocking_moves_the_session_token_and_refuses_data() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let client_fingerprint = fingerprint(&client.certificate);
        let server_fingerprint = fingerprint(&server.certificate);
        let handle = thread::spawn(move || {
            let first = accept(&server, &listener);
            let second = accept(&server, &listener);
            let data = accept(&server, &listener);
            let first = first.into_nonblocking().unwrap();
            let second = second.into_nonblocking().unwrap();
            assert!(matches!(first.io, NbIo::Tcp(_)));
            assert_eq!(first.peer, client_fingerprint);
            assert_eq!(first.binding.peer(), client_fingerprint);
            (
                first,
                second,
                data.into_nonblocking().err().map(|e| e.kind()),
            )
        });
        let control = connect(&client, address, Channel::Control);
        let _second = connect(&client, address, Channel::Control);
        let _data = connect(&client, address, Channel::Data);
        let (first, second, refused) = handle.join().unwrap();
        assert_eq!(refused, Some(io::ErrorKind::InvalidInput));
        assert_eq!(first.binding.peer(), client_fingerprint);
        assert_eq!(control.peer_device().unwrap(), server_fingerprint);
        let local = control.control_binding(Weak::new(), 1).unwrap();
        assert_eq!(local.secret(), first.binding.secret());
        assert_ne!(first.binding.secret(), second.binding.secret());
        assert!(first.binding.generation() >= 1);
        assert!(second.binding.generation() > first.binding.generation());
        assert!(first.binding.is_alive());
        let watcher = first.binding.clone();
        let NbConnection { lifetime, .. } = first;
        assert!(watcher.is_alive());
        drop(lifetime);
        assert!(!watcher.is_alive());
        assert!(second.binding.is_alive());
    }

    #[test]
    fn close_gracefully_is_bounded_and_ends_with_eof_for_the_peer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let peer = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
        let (socket, _) = listener.accept().unwrap();
        let mut io = Io::new(Stream::Tcp(socket), TIMEOUT).unwrap();
        // Silent peer: drain stops at ~250 ms, far below the setup budget.
        let started = Instant::now();
        io.close_gracefully();
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
        let mut peer = peer;
        peer.set_read_timeout(Some(TIMEOUT)).unwrap();
        assert_eq!(peer.read(&mut [0u8; 8]).unwrap(), 0);
    }

    fn poll_until(connection: &mut Connection) -> io::Result<Vec<u8>> {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(frame) = connection.poll_frame(Duration::from_millis(20))? {
                return Ok(frame);
            }
            assert!(Instant::now() < end, "frame tidak datang");
        }
    }

    /// Tulis byte mentah (frame sebagian) lewat TLS, tanpa pembungkus frame.
    fn write_plain(connection: &mut Connection, bytes: &[u8]) {
        let Connection { tls, io, .. } = connection;
        let result = match tls {
            rustls::Connection::Client(tls) => {
                let mut stream = rustls::Stream::new(tls, io);
                stream.write_all(bytes).and_then(|()| stream.flush())
            }
            rustls::Connection::Server(tls) => {
                let mut stream = rustls::Stream::new(tls, io);
                stream.write_all(bytes).and_then(|()| stream.flush())
            }
        };
        result.unwrap();
    }

    #[test]
    fn poll_frame_without_data_returns_none_and_keeps_the_connection_open() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let mut control = accept(&server, &listener);
            wait.recv().unwrap();
            control.write_frame(b"late").unwrap();
            control.write_frame(b"next").unwrap();
        });
        let mut control = connect(&client, address, Channel::Control);
        for _ in 0..3 {
            assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
        }
        go.send(()).unwrap();
        assert_eq!(poll_until(&mut control).unwrap(), b"late");
        // Tidak ditutup: pembacaan blocking biasa tetap jalan.
        assert_eq!(control.read_frame().unwrap(), b"next");
        handle.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn idle_polls_do_not_shorten_the_windows_receive_timeout_before_a_reply() {
        let (mut client, mut server) = crate::testkit::net::tcp_connection_pair().unwrap();
        fn socket(io: &Io) -> &TcpStream {
            let IoKind::Tcp(socket) = &io.kind else {
                unreachable!()
            };
            socket
        }
        // As with a pairing dialog, the peer is waiting for our decision.
        // There must be no timed recv on an idle socket between polls.
        socket(&client.io).set_read_timeout(Some(TIMEOUT)).unwrap();
        for _ in 0..3 {
            assert_eq!(client.poll_frame(Duration::from_millis(25)).unwrap(), None);
            assert_eq!(socket(&client.io).read_timeout().unwrap(), Some(TIMEOUT));
        }
        write_plain(&mut server, &[0, 0]);
        assert_eq!(client.poll_frame(Duration::from_millis(50)).unwrap(), None);
        client.write_frame(b"decision").unwrap();
        assert_eq!(server.read_frame().unwrap(), b"decision");
        write_plain(&mut server, &[0, 1, b'x']);
        assert_eq!(client.read_frame().unwrap(), b"x");
    }

    #[test]
    fn into_nonblocking_refuses_to_drop_partial_bytes() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let (sent, sent_rx) = std::sync::mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let mut control = accept(&server, &listener);
            write_plain(&mut control, &[0, 0, 0, 5, b'a']);
            sent.send(()).unwrap();
            thread::sleep(Duration::from_millis(300));
        });
        let mut control = connect(&client, address, Channel::Control);
        sent_rx.recv().unwrap();
        for _ in 0..3 {
            assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
        }
        let error = control.into_nonblocking().err().expect("harus ditolak");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        handle.join().unwrap();
    }

    #[test]
    fn poll_frame_keeps_partial_bytes_for_the_next_read() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let (sent, sent_rx) = std::sync::mpsc::channel::<()>();
        let (go, go_rx) = std::sync::mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let mut control = accept(&server, &listener);
            // Header 5 byte + 2 byte muatan, sisanya menyusul.
            write_plain(&mut control, &[0, 0, 0, 5, b'a', b'b']);
            sent.send(()).unwrap();
            go_rx.recv().unwrap();
            write_plain(&mut control, b"cde");
            write_plain(&mut control, &[0, 0]);
            sent.send(()).unwrap();
            go_rx.recv().unwrap();
            write_plain(&mut control, &[0, 1, b'z']);
        });
        let mut control = connect(&client, address, Channel::Control);
        sent_rx.recv().unwrap();
        for _ in 0..3 {
            assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
        }
        go.send(()).unwrap();
        assert_eq!(poll_until(&mut control).unwrap(), b"abcde");
        // Header sebagian (2 dari 4 byte) juga bertahan.
        sent_rx.recv().unwrap();
        assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
        go.send(()).unwrap();
        // Dilanjutkan oleh pembacaan blocking biasa.
        assert_eq!(control.read_frame().unwrap(), b"z");
        handle.join().unwrap();
    }

    #[test]
    fn poll_frame_reports_eof_and_invalid_length_as_errors_and_closes() {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            drop(control);
        });
        let mut control = connect(&client, address, Channel::Control);
        handle.join().unwrap();
        let error = poll_until(&mut control).unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::TimedOut, "{error:?}");
        assert_eq!(
            control
                .poll_frame(Duration::from_millis(10))
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe,
            "koneksi gagal tertutup"
        );

        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let mut control = accept(&server, &listener);
            let too_big = (MAX_FRAME_BYTES as u32 + 1).to_be_bytes();
            write_plain(&mut control, &too_big);
            thread::sleep(Duration::from_millis(300));
        });
        let mut control = connect(&client, address, Channel::Control);
        let error = poll_until(&mut control).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        handle.join().unwrap();
    }
}
