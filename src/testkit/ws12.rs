//! Pembantu tes milik WS-12, untuk tes `link::tests` (Mux nyata).
//! Didaftarkan WS-00 agar registri testkit tidak perlu berubah; isi ditulis WS-12.
//!
//! - [`RawPeer`]: ujung lawan TANPA mux di atas `NbConnection` `Generic`; tes
//!   mengendalikan kapan lawan membaca (`pump`), melihat urutan frame di kawat,
//!   dan dapat menyuntik frame pelanggar protokol.
//! - [`tcp_nb_pair`]: pasangan `NbConnection` TLS atas soket TCP loopback nyata
//!   (`NbIo::Tcp`), opsional lewat relay yang membatasi laju klien -> server.
//! - pembantu kecil: [`wait_until`], [`clip`], [`ping`], [`wait_stalled`].
#![cfg(feature = "net")]

use super::duplex::DuplexHandle;
use super::net::{control_secret, credential_pair};
use crate::control_session::Frame;
use crate::identity::SERVER_NAME;
use crate::link::{ControlBinding, NbConnection, NbIo};
use crate::proto::{
    decode_msg_frame, encode_msg_frame, DeviceId, FrameTag, Message, PartReader, ALPN_CONTROL,
    MAX_FRAME_BYTES,
};
use rustls::pki_types::ServerName;
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn other<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

/// Tunggu sampai `f()` benar (diperiksa tiap 1 ms), paling lama `limit`.
/// Menunggu KEADAAN, bukan tidur untuk sinkronisasi buta.
pub fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Teks deterministik `len` karakter (tidak termampatkan trivial).
pub fn big_text(len: usize, salt: usize) -> String {
    let salt = salt % 26;
    (0..len)
        .map(|i| char::from(b'a' + ((i * 7 + salt) % 26) as u8))
        .collect()
}

/// `ClipData` (normal; ber-`Part` bila > 16 KiB).
pub fn clip(version: u64, len: usize) -> Message {
    Message::ClipData {
        version,
        text: big_text(len, version as usize),
    }
}

pub fn ping(n: u32) -> Message {
    Message::Ping { n }
}

/// Tunggu sampai total byte yang diterima penulisan duplex berhenti bertambah
/// selama `quiet` (tautan macet karena lawan tidak membaca).
pub fn wait_stalled(handle: &DuplexHandle, quiet: Duration, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    let mut last = handle.bytes_written();
    let mut since = Instant::now();
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(2));
        let now = handle.bytes_written();
        if now != last || !handle.writer_blocked() {
            last = now;
            since = Instant::now();
        } else if since.elapsed() >= quiet {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------- RawPeer

/// Yang terlihat di kawat oleh [`RawPeer`], dalam urutan tiba.
#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    Frame(Frame),
    Msg(Message),
    /// Satu potongan `Part` (bukan yang terakhir).
    Part {
        stream: u32,
        index: u32,
    },
    /// Potongan terakhir sebuah aliran: pesan sudah terakit.
    Assembled(Message),
}

/// Ujung lawan tanpa mux. Hanya `NbIo::Generic`.
pub struct RawPeer {
    pub conn: NbConnection,
    inbuf: Vec<u8>,
    parts: PartReader,
    pub seen: Vec<Seen>,
    /// `close_notify` bersih diterima.
    pub clean_close: bool,
    /// Galat pompa (EOF/TLS) yang terakhir terlihat.
    pub error: Option<io::ErrorKind>,
}

impl RawPeer {
    pub fn new(conn: NbConnection) -> Self {
        Self {
            conn,
            inbuf: Vec::new(),
            parts: PartReader::new(),
            seen: Vec::new(),
            clean_close: false,
            error: None,
        }
    }

    /// Satu putaran: pompa TLS lalu baca dan pecah frame. `true` bila ada kemajuan.
    pub fn pump(&mut self) -> bool {
        let mut progress = match self.conn.pump_for_test() {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e.kind());
                false
            }
        };
        let mut buf = [0u8; 8192];
        loop {
            match self.conn.tls.reader().read(&mut buf) {
                Ok(0) => {
                    self.clean_close = true;
                    break;
                }
                Ok(n) => {
                    self.inbuf.extend_from_slice(&buf[..n]);
                    progress = true;
                }
                Err(_) => break,
            }
        }
        progress |= self.parse();
        progress
    }

    /// Pompa terus sampai tidak ada kemajuan untuk `idle` berturut-turut atau `limit`.
    pub fn pump_until_quiet(&mut self, idle: Duration, limit: Duration) {
        let end = Instant::now() + limit;
        let mut quiet = Instant::now();
        while Instant::now() < end {
            if self.pump() {
                quiet = Instant::now();
            } else if quiet.elapsed() >= idle {
                return;
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Pompa sampai `f(&self)` benar (atau `limit`).
    pub fn pump_while(&mut self, limit: Duration, f: impl Fn(&RawPeer) -> bool) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            self.pump();
            if f(self) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }

    fn parse(&mut self) -> bool {
        let mut progress = false;
        while let Some((len, _)) = self.inbuf.split_first_chunk::<4>() {
            let len = u32::from_be_bytes(*len) as usize;
            assert!(len > 0 && len <= MAX_FRAME_BYTES, "panjang frame {len}");
            if self.inbuf.len() < 4 + len {
                break;
            }
            let payload: Vec<u8> = self.inbuf.drain(..4 + len).skip(4).collect();
            let (tag, body) = payload.split_first().unwrap();
            let item = match FrameTag::try_from(*tag).expect("tag dikenal") {
                FrameTag::Msg => Seen::Msg(decode_msg_frame(body).expect("Msg sah")),
                FrameTag::Part => {
                    let part = crate::proto::decode_part(body).expect("Part sah");
                    let (stream, index) = (part.stream, part.index);
                    match self.parts.push(body).expect("Part berurutan") {
                        Some(m) => Seen::Assembled(m),
                        None => Seen::Part { stream, index },
                    }
                }
                _ => Seen::Frame(Frame::decode(&payload).expect("frame lease sah")),
            };
            self.seen.push(item);
            progress = true;
        }
        progress
    }

    /// Tulis byte plaintext mentah ke TLS lalu pompa.
    pub fn send_raw(&mut self, bytes: &[u8]) {
        self.conn.tls.writer().write_all(bytes).unwrap();
        self.pump();
    }

    pub fn send_frame(&mut self, f: Frame) {
        self.send_raw(&wire(&f.encode()));
    }

    pub fn send_msg(&mut self, m: &Message) {
        let body = encode_msg_frame(m).unwrap();
        let mut payload = vec![FrameTag::Msg.as_u8()];
        payload.extend_from_slice(&body);
        self.send_raw(&wire(&payload));
    }

    /// Frame mentah `[len][payload]` (payload bebas, mis. tag tak dikenal).
    pub fn send_payload(&mut self, payload: &[u8]) {
        self.send_raw(&wire(payload));
    }

    /// Tutup bersih: `close_notify` lalu `shutdown` I/O.
    pub fn close_clean(&mut self) {
        self.conn.tls.send_close_notify();
        self.pump();
        if let NbIo::Generic(io) = &mut self.conn.io {
            io.shutdown();
        }
    }

    pub fn binding(&self) -> ControlBinding {
        self.conn.binding.clone()
    }

    /// Hitung `Seen` yang cocok.
    pub fn count(&self, f: impl Fn(&Seen) -> bool) -> usize {
        self.seen.iter().filter(|s| f(s)).count()
    }
}

fn wire(payload: &[u8]) -> Vec<u8> {
    let mut v = (payload.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(payload);
    v
}

// ---------------------------------------------------------------- TCP nyata

fn client_config(creds: &crate::transport::Credentials) -> io::Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    roots.add(creds.peer.clone()).map_err(other)?;
    let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_root_certificates(roots)
        .with_client_auth_cert(vec![creds.certificate.clone()], creds.key.clone_key())
        .map_err(other)?;
    cfg.alpn_protocols = vec![ALPN_CONTROL.to_vec()];
    Ok(Arc::new(cfg))
}

fn server_config(creds: &crate::transport::Credentials) -> io::Result<Arc<ServerConfig>> {
    let mut roots = RootCertStore::empty();
    roots.add(creds.peer.clone()).map_err(other)?;
    let verifier = WebPkiClientVerifier::builder(Arc::new(roots))
        .build()
        .map_err(other)?;
    let mut cfg = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![creds.certificate.clone()], creds.key.clone_key())
        .map_err(other)?;
    cfg.alpn_protocols = vec![ALPN_CONTROL.to_vec()];
    Ok(Arc::new(cfg))
}

fn handshake(tls: &mut rustls::Connection, stream: &mut TcpStream) -> io::Result<()> {
    while tls.is_handshaking() {
        tls.complete_io(stream)?;
    }
    Ok(())
}

fn to_nb(tls: rustls::Connection, stream: TcpStream, peer: DeviceId) -> io::Result<NbConnection> {
    stream.set_nonblocking(true)?;
    let secret = control_secret(&tls)?;
    let lifetime = Arc::new(());
    let binding = ControlBinding::new(secret, Arc::downgrade(&lifetime), peer, 1);
    Ok(NbConnection {
        tls,
        io: NbIo::Tcp(mio::net::TcpStream::from_std(stream)),
        peer,
        lifetime,
        binding,
    })
}

/// Teruskan `from` ke `to`; laju (byte/detik) dibaca dari `rate` tiap potongan
/// (0 = tanpa batas). `relayed` (bila ada) bertambah SETELAH tiap potongan selesai
/// ditulis ke `to`. Berhenti saat EOF/galat dan meneruskan penutupan.
fn forward(
    mut from: TcpStream,
    mut to: TcpStream,
    rate: Arc<AtomicU64>,
    relayed: Option<Arc<AtomicU64>>,
) {
    let mut buf = [0u8; 2048];
    let mut sent_since = Instant::now();
    let mut sent_bytes = 0u64;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if to.write_all(&buf[..n]).is_err() {
            break;
        }
        if let Some(c) = &relayed {
            c.fetch_add(n as u64, Ordering::SeqCst);
        }
        let r = rate.load(Ordering::Relaxed);
        if r == 0 {
            sent_since = Instant::now();
            sent_bytes = 0;
            continue;
        }
        if sent_bytes == 0 {
            sent_since = Instant::now();
        }
        sent_bytes += n as u64;
        let due = sent_since + Duration::from_secs_f64(sent_bytes as f64 / r as f64);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    let _ = to.shutdown(Shutdown::Write);
    let _ = from.shutdown(Shutdown::Read);
}

pub struct TcpLink {
    pub client: NbConnection,
    pub server: NbConnection,
    /// Byte klien -> server yang sudah diteruskan relay (0 selamanya tanpa relay).
    /// Hanya byte SETELAH jabat tangan (penghitung dinolkan sebelum dikembalikan).
    pub relayed: Arc<AtomicU64>,
    /// Klon soket klien (satu soket yang sama): membaca `SO_SNDBUF` aktual setelah
    /// `Mux::spawn` memasangnya.
    pub client_sock: TcpStream,
    /// Pembaca antrean terima kernel relay (kaki klien -> relay).
    pub relay_queue: RelayQueue,
}

/// Klon soket relay yang menerima dari klien (kosong tanpa relay).
pub struct RelayQueue(Arc<Mutex<Option<TcpStream>>>);

impl RelayQueue {
    /// Byte yang SAAT INI menunggu di penyangga terima kernel relay (kaki klien ->
    /// relay), lewat `FIONREAD`. Bersama `SO_SNDBUF` klien (batas atas byte yang
    /// tertahan di penyangga kirim kernel klien) inilah antrean kernel di depan frame
    /// yang baru ditulis mux; macOS menumbuhkan penyangga terima loopback sendiri
    /// (390-650 KiB terukur), jadi nilainya harus dibaca saat itu juga, bukan ditebak.
    /// `None` tanpa relay atau bila antrean tidak dapat dibaca.
    pub fn queued(&self) -> Option<u64> {
        let guard = self.0.lock().ok()?;
        let sock = guard.as_ref()?;
        #[cfg(unix)]
        {
            rustix::io::ioctl_fionread(sock).ok()
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;

            const FIONREAD: i32 = 0x4004_667f;
            #[link(name = "ws2_32")]
            unsafe extern "system" {
                fn ioctlsocket(socket: usize, command: i32, bytes: *mut u32) -> i32;
            }

            let mut bytes = 0;
            // SAFETY: `sock` dijaga tetap hidup, dan FIONREAD menulis satu u_long.
            let result =
                unsafe { ioctlsocket(sock.as_raw_socket() as usize, FIONREAD, &mut bytes) };
            (result == 0).then_some(u64::from(bytes))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = sock;
            None
        }
    }
}

/// `SO_SNDBUF` aktual sebuah soket (kernel boleh membulatkan/melipatgandakan);
/// dipakai pada `TcpLink::client_sock` setelah `Mux::spawn` memasangnya.
pub fn sndbuf_of(sock: &TcpStream) -> usize {
    socket2::SockRef::from(sock).send_buffer_size().unwrap_or(0)
}

/// Pasangan `NbConnection` TLS (`NbIo::Tcp`) lewat TCP loopback, jabat tangan
/// selesai. Dengan `throttle = Some(r)`, lalu lintas klien -> server melewati
/// relay yang membatasi laju ke `r` byte/detik SETELAH jabat tangan (penyangga
/// terima relay dibuat kecil agar tidak menyembunyikan antrean besar).
pub fn tcp_nb_pair(throttle: Option<u64>) -> io::Result<TcpLink> {
    let creds = credential_pair()?;
    let server_l = TcpListener::bind("127.0.0.1:0")?;
    let server_addr = server_l.local_addr()?;
    let rate = Arc::new(AtomicU64::new(0));
    let relayed = Arc::new(AtomicU64::new(0));
    let relay_in: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
    // Dengan relay, RELAY yang men-dial klien (bukan sebaliknya): macOS mengabaikan atau
    // MEMBESARKAN SO_RCVBUF yang dipasang pada soket yang sudah diterima (terukur:
    // antrean ~650 KiB), sedangkan pada soket yang dipasang SEBELUM connect antrean
    // terkecil yang dapat dicapai (~390 KiB). Kernel tetap menahan banyak byte di
    // loopback; besarnya yang sebenarnya dibaca dari penghitung `relayed`.
    let client_l = if throttle.is_some() {
        Some(TcpListener::bind("127.0.0.1:0")?)
    } else {
        None
    };
    if let Some(client_l) = &client_l {
        let client_addr = client_l.local_addr()?;
        let rate = rate.clone();
        let relayed = relayed.clone();
        let relay_in = relay_in.clone();
        std::thread::spawn(move || {
            let tcp = || {
                socket2::Socket::new(
                    socket2::Domain::IPV4,
                    socket2::Type::STREAM,
                    Some(socket2::Protocol::TCP),
                )
            };
            let (Ok(c_sock), Ok(s_sock)) = (tcp(), tcp()) else {
                return;
            };
            // penyangga dipasang SEBELUM connect (satu-satunya yang berpengaruh di macOS)
            let _ = c_sock.set_recv_buffer_size(64 * 1024);
            let _ = s_sock.set_send_buffer_size(64 * 1024);
            if c_sock.connect(&client_addr.into()).is_err()
                || s_sock.connect(&server_addr.into()).is_err()
            {
                return;
            }
            let (c_side, s_side): (TcpStream, TcpStream) = (c_sock.into(), s_sock.into());
            let _ = c_side.set_nodelay(true);
            let _ = s_side.set_nodelay(true);
            if let (Ok(c3), Ok(mut slot)) = (c_side.try_clone(), relay_in.lock()) {
                *slot = Some(c3);
            }
            let (Ok(c2), Ok(s2)) = (c_side.try_clone(), s_side.try_clone()) else {
                return;
            };
            let unlimited = Arc::new(AtomicU64::new(0));
            std::thread::spawn(move || forward(s2, c2, unlimited, None));
            forward(c_side, s_side, rate, Some(relayed));
        });
    }

    let server_creds = creds.server;
    let acceptor = std::thread::spawn(move || -> io::Result<(rustls::Connection, TcpStream)> {
        let (mut stream, _) = server_l.accept()?;
        stream.set_nodelay(true)?;
        let mut tls: rustls::Connection = ServerConnection::new(server_config(&server_creds)?)
            .map_err(other)?
            .into();
        handshake(&mut tls, &mut stream)?;
        Ok((tls, stream))
    });
    let mut stream = match &client_l {
        Some(l) => l.accept()?.0,
        None => TcpStream::connect(server_addr)?,
    };
    stream.set_nodelay(true)?;
    let mut tls_c: rustls::Connection = ClientConnection::new(
        client_config(&creds.client)?,
        ServerName::try_from(SERVER_NAME).map_err(other)?,
    )
    .map_err(other)?
    .into();
    handshake(&mut tls_c, &mut stream)?;
    let (tls_s, stream_s) = acceptor
        .join()
        .map_err(|_| other("thread accept panik"))??;
    if let Some(r) = throttle {
        rate.store(r, Ordering::Relaxed);
    }
    relayed.store(0, Ordering::SeqCst);
    let client_sock = stream.try_clone()?;
    Ok(TcpLink {
        relayed,
        client_sock,
        relay_queue: RelayQueue(relay_in),
        client: to_nb(tls_c, stream, creds.server_device)?,
        server: to_nb(tls_s, stream_s, creds.client_device)?,
    })
}

/// Ukur berapa byte yang dapat ditulis pengirim sebelum `WouldBlock` pada sepasang
/// soket loopback BERKONFIGURASI SAMA dengan kaki klien -> relay di [`tcp_nb_pair`]
/// (penerima: soket yang MENG-CONNECT dengan `SO_RCVBUF` 64 KiB dipasang sebelum
/// connect; pengirim: soket yang DITERIMA, `SO_SNDBUF` = `send_buffer` dipasang
/// sesudahnya seperti `Mux::spawn`) sementara tak seorang pun membaca. Itu antrean
/// kernel tak terhindarkan di depan sebuah frame pada pipa tersebut (macOS menjaga
/// penyangga terima jauh di atas nilai yang diminta, jadi angkanya HARUS diukur).
pub fn pipe_capacity(send_buffer: usize) -> io::Result<usize> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    let rx = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    rx.set_recv_buffer_size(64 * 1024)?;
    rx.connect(&l.local_addr()?.into())?; // dibiarkan tidak dibaca
    let (mut tx, _) = l.accept()?;
    socket2::SockRef::from(&tx).set_send_buffer_size(send_buffer)?;
    tx.set_nodelay(true)?;
    tx.set_nonblocking(true)?;
    let chunk = [0u8; 2048];
    let (mut total, mut idle) = (0usize, 0);
    while idle < 20 {
        match tx.write(&chunk) {
            Ok(n) => {
                total += n;
                idle = 0;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                idle += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
    drop(rx);
    Ok(total)
}
