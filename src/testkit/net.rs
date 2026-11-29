//! Testkit bagian `net` (K-3, fitur `net`): jam uji engine, pasangan
//! `Connection` lewat TCP loopback, pasangan `NbConnection` TLS dalam memori,
//! `MemoryStore` (impl `engine::api::Store`).
//! Diisi WS-00/S4.
//!
//! Catatan konfigurasi TLS: `transport::Channel::protocol` bersifat privat,
//! sehingga `tcp_connection_pair` tetap memakai ALPN `transport` lama sampai WS-10,
//! sedangkan pasangan dalam memori (`nb_connection_pair`) memakai
//! `proto::ALPN_CONTROL` (`tetituts/control/2`). Konfigurasi klien/server lainnya (TLS 1.3,
//! otentikasi klien, verifier akar tunggal peer) disalin dari
//! `Credentials::{connect, accept}` memakai bidang publik `Credentials`.
#![allow(dead_code)]

use super::clock::ManualClock;
use super::duplex::{duplex_pair_with_handle, DuplexHandle, DuplexOpts, MemDuplex};
use super::lock;
use crate::engine::api::{PeerRecord, Persisted, Settings, Store};
use crate::identity::{Identity, SERVER_NAME};
use crate::layout_doc::LayoutDoc;
use crate::link::{ControlBinding, NbConnection, NbIo, EXPORTER_CONTROL_BIND};
use crate::ports::DuplexIo;
use crate::proto::{DeviceId, ALPN_CONTROL};
use crate::transport::{Channel, Connection, Credentials};
use rustls::pki_types::ServerName;
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TCP_TIMEOUT: Duration = Duration::from_secs(10);
/// Batas iterasi macet saat jabat tangan (bukan waktu dinding).
const MAX_STALLS: usize = 20_000;

/// Jam uji engine: dimajukan manual, menghasilkan `Instant` nyata.
pub type TestClock = ManualClock;

fn other<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

/// Dua identitas dan kredensial yang saling mempercayai (seolah sudah dipasangkan).
pub struct CredentialPair {
    pub client: Credentials,
    pub server: Credentials,
    pub client_device: DeviceId,
    pub server_device: DeviceId,
}

pub fn credential_pair() -> io::Result<CredentialPair> {
    let a = Identity::generate().map_err(other)?;
    let b = Identity::generate().map_err(other)?;
    let client = a.credentials_for(b.certificate().clone(), &b.fingerprint())?;
    let server = b.credentials_for(a.certificate().clone(), &a.fingerprint())?;
    Ok(CredentialPair {
        client,
        server,
        client_device: a.fingerprint(),
        server_device: b.fingerprint(),
    })
}

/// Pasangan `Connection` kendali lewat TCP loopback: `(klien, server)`.
/// Jabat tangan selesai saat fungsi kembali; thread penerima di-join.
pub fn tcp_connection_pair() -> io::Result<(Connection, Connection)> {
    let creds = credential_pair()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let server_creds = creds.server;
    let acceptor = std::thread::spawn(move || -> io::Result<Connection> {
        let (socket, _) = listener.accept()?;
        server_creds.accept(socket, TCP_TIMEOUT).map_err(other)
    });
    let stream = TcpStream::connect_timeout(&addr, TCP_TIMEOUT)?;
    let client = creds
        .client
        .connect(
            stream,
            ServerName::try_from(SERVER_NAME).map_err(other)?,
            Channel::Control,
            TCP_TIMEOUT,
        )
        .map_err(other)?;
    let server = acceptor
        .join()
        .map_err(|_| other("accept thread panicked"))??;
    Ok((client, server))
}

struct W<'a>(&'a mut dyn DuplexIo);
impl Write for W<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.try_write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct R<'a>(&'a mut dyn DuplexIo);
impl Read for R<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.try_read(buf)
    }
}

/// Satu putaran non-blocking: tulis semua TLS keluar yang bisa, baca semua TLS
/// masuk yang tersedia dan proses. `Ok(true)` bila ada kemajuan. Galat TLS
/// menjadi `InvalidData`; EOF dari peer menjadi `UnexpectedEof`.
pub fn pump_tls(tls: &mut rustls::Connection, io: &mut dyn DuplexIo) -> io::Result<bool> {
    let mut progress = false;
    loop {
        let mut moved = false;
        while tls.wants_write() {
            match tls.write_tls(&mut W(io)) {
                Ok(0) => break,
                Ok(_) => moved = true,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        while tls.wants_read() {
            match tls.read_tls(&mut R(io)) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => {
                    tls.process_new_packets()
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    moved = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        if !moved {
            return Ok(progress);
        }
        progress = true;
    }
}

/// Pasangan `NbConnection` TLS dalam memori (`NbIo::Generic`), jabat tangan selesai.
pub struct NbPair {
    pub client: NbConnection,
    pub server: NbConnection,
    pub handle: DuplexHandle,
    /// `DeviceId` (sidik jari sertifikat) kedua ujung.
    pub client_device: DeviceId,
    pub server_device: DeviceId,
}

/// Turunkan `ControlBinding` dari exporter kendali (32 byte), seperti `Connection::into_nonblocking`.
pub fn control_secret(tls: &rustls::Connection) -> io::Result<[u8; 32]> {
    tls.export_keying_material([0u8; 32], EXPORTER_CONTROL_BIND, None)
        .map_err(other)
}

/// Bangun `NbPair` di atas `duplex_pair(opts)`. Dengan `opts.clock` jabat
/// tangan memajukan jam 1 ms tiap macet; tanpa itu tidur 1 ms.
pub fn nb_connection_pair(opts: DuplexOpts) -> io::Result<NbPair> {
    let creds = credential_pair()?;
    let clock = opts.clock.clone();
    let (mut io_c, mut io_s, handle) = duplex_pair_with_handle(opts);

    let mut roots = RootCertStore::empty();
    roots.add(creds.client.peer.clone()).map_err(other)?;
    let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_root_certificates(roots)
        .with_client_auth_cert(
            vec![creds.client.certificate.clone()],
            creds.client.key.clone_key(),
        )
        .map_err(other)?;
    cfg.alpn_protocols = vec![ALPN_CONTROL.to_vec()];
    let mut tls_c: rustls::Connection = ClientConnection::new(
        Arc::new(cfg),
        ServerName::try_from(SERVER_NAME).map_err(other)?,
    )
    .map_err(other)?
    .into();

    let mut roots = RootCertStore::empty();
    roots.add(creds.server.peer.clone()).map_err(other)?;
    let verifier = WebPkiClientVerifier::builder(Arc::new(roots))
        .build()
        .map_err(other)?;
    let mut cfg = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![creds.server.certificate.clone()],
            creds.server.key.clone_key(),
        )
        .map_err(other)?;
    cfg.alpn_protocols = vec![ALPN_CONTROL.to_vec()];
    let mut tls_s: rustls::Connection = ServerConnection::new(Arc::new(cfg)).map_err(other)?.into();

    let mut stalls = 0;
    loop {
        let p1 = pump_tls(&mut tls_c, &mut io_c)?;
        let p2 = pump_tls(&mut tls_s, &mut io_s)?;
        if !tls_c.is_handshaking() && !tls_s.is_handshaking() {
            break;
        }
        if !p1 && !p2 {
            stalls += 1;
            if stalls > MAX_STALLS {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TLS handshake stalled",
                ));
            }
            match &clock {
                Some(c) => c.advance(Duration::from_millis(1)),
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }
    // Tampung sisa pesan pasca-jabat-tangan (tiket sesi) agar pipa bersih.
    let _ = pump_tls(&mut tls_c, &mut io_c)?;
    let _ = pump_tls(&mut tls_s, &mut io_s)?;

    let client = make_nb(tls_c, io_c, creds.server_device)?;
    let server = make_nb(tls_s, io_s, creds.client_device)?;
    Ok(NbPair {
        client,
        server,
        handle,
        client_device: creds.client_device,
        server_device: creds.server_device,
    })
}

fn make_nb(tls: rustls::Connection, io: MemDuplex, peer: DeviceId) -> io::Result<NbConnection> {
    let secret = control_secret(&tls)?;
    let lifetime = Arc::new(());
    let binding = ControlBinding::new(secret, Arc::downgrade(&lifetime), peer, 1);
    Ok(NbConnection {
        tls,
        io: NbIo::Generic(Box::new(io)),
        peer,
        lifetime,
        binding,
    })
}

impl NbConnection {
    /// Pembantu tes: `pump_tls` pada `NbIo::Generic`; galat untuk `Tcp`.
    pub fn pump_for_test(&mut self) -> io::Result<bool> {
        match &mut self.io {
            NbIo::Generic(io) => pump_tls(&mut self.tls, io.as_mut()),
            NbIo::Tcp(_) => Err(io::Error::new(io::ErrorKind::Unsupported, "tcp io")),
        }
    }
}

// ---------------------------------------------------------------- MemoryStore

#[derive(Clone, Copy, PartialEq, Eq)]
enum StoreFailure {
    None,
    Once,
    Always,
}

struct StoreState {
    data: Persisted,
    failure: StoreFailure,
    save_peers_calls: u64,
    save_layout_calls: u64,
    save_settings_calls: u64,
    failed_saves: u64,
}

/// `Store` dalam memori. Penghitung `save_*` menghitung SEMUA panggilan
/// (termasuk yang digagalkan injeksi); panggilan yang gagal tidak mengubah isi.
pub struct MemoryStore {
    shared: Arc<Mutex<StoreState>>,
}

/// Pegangan bersama; tetap berlaku setelah store dipindah ke `Box<dyn Store>`.
#[derive(Clone)]
pub struct StoreHandle {
    shared: Arc<Mutex<StoreState>>,
}

impl MemoryStore {
    pub fn new(initial: Persisted) -> Self {
        Self {
            shared: Arc::new(Mutex::new(StoreState {
                data: initial,
                failure: StoreFailure::None,
                save_peers_calls: 0,
                save_layout_calls: 0,
                save_settings_calls: 0,
                failed_saves: 0,
            })),
        }
    }

    pub fn pair(initial: Persisted) -> (Self, StoreHandle) {
        let s = Self::new(initial);
        let h = s.handle();
        (s, h)
    }

    pub fn handle(&self) -> StoreHandle {
        StoreHandle {
            shared: self.shared.clone(),
        }
    }
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new(Persisted::default())
    }
}

fn store_failed(st: &mut StoreState) -> io::Result<()> {
    match st.failure {
        StoreFailure::None => Ok(()),
        f => {
            if f == StoreFailure::Once {
                st.failure = StoreFailure::None;
            }
            st.failed_saves += 1;
            Err(io::Error::other("injected store failure"))
        }
    }
}

impl Store for MemoryStore {
    fn load(&self) -> io::Result<Persisted> {
        Ok(lock(&self.shared).data.clone())
    }

    fn save_peers(&self, peers: &[PeerRecord]) -> io::Result<()> {
        let mut st = lock(&self.shared);
        st.save_peers_calls += 1;
        store_failed(&mut st)?;
        st.data.peers = peers.to_vec();
        Ok(())
    }

    fn save_layout(&self, layout: &LayoutDoc) -> io::Result<()> {
        let mut st = lock(&self.shared);
        st.save_layout_calls += 1;
        store_failed(&mut st)?;
        st.data.layout = Some(layout.clone());
        Ok(())
    }

    fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        let mut st = lock(&self.shared);
        st.save_settings_calls += 1;
        store_failed(&mut st)?;
        st.data.settings = Some(settings.clone());
        Ok(())
    }
}

impl StoreHandle {
    /// Salinan isi yang tersimpan sekarang.
    pub fn persisted(&self) -> Persisted {
        lock(&self.shared).data.clone()
    }

    pub fn peers(&self) -> Vec<PeerRecord> {
        lock(&self.shared).data.peers.clone()
    }

    pub fn layout(&self) -> Option<LayoutDoc> {
        lock(&self.shared).data.layout.clone()
    }

    pub fn settings(&self) -> Option<Settings> {
        lock(&self.shared).data.settings.clone()
    }

    pub fn save_peers_calls(&self) -> u64 {
        lock(&self.shared).save_peers_calls
    }

    pub fn save_layout_calls(&self) -> u64 {
        lock(&self.shared).save_layout_calls
    }

    pub fn save_settings_calls(&self) -> u64 {
        lock(&self.shared).save_settings_calls
    }

    /// Total panggilan `save_*`.
    pub fn save_calls(&self) -> u64 {
        let s = lock(&self.shared);
        s.save_peers_calls + s.save_layout_calls + s.save_settings_calls
    }

    /// Banyaknya `save_*` yang digagalkan injeksi.
    pub fn failed_saves(&self) -> u64 {
        lock(&self.shared).failed_saves
    }

    /// `save_*` berikutnya gagal sekali, lalu normal.
    pub fn fail_next_save(&self) {
        lock(&self.shared).failure = StoreFailure::Once;
    }

    /// Semua `save_*` gagal sampai `clear_failure`.
    pub fn fail_all_saves(&self) {
        lock(&self.shared).failure = StoreFailure::Always;
    }

    pub fn clear_failure(&self) {
        lock(&self.shared).failure = StoreFailure::None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clock_advances_manually() {
        let c = TestClock::new();
        let t0 = c.now();
        c.advance(Duration::from_secs(5));
        assert_eq!(c.now() - t0, Duration::from_secs(5));
    }

    #[test]
    fn tcp_pair_roundtrips_frames() {
        let (mut client, mut server) = tcp_connection_pair().unwrap();
        assert_eq!(client.channel(), Channel::Control);
        assert_eq!(server.channel(), Channel::Control);
        client.write_frame(b"halo").unwrap();
        assert_eq!(server.read_frame().unwrap(), b"halo");
        server.write_frame(b"balas").unwrap();
        assert_eq!(client.read_frame().unwrap(), b"balas");
    }

    #[test]
    fn nb_pair_binding_is_equal_at_both_ends_and_labelled() {
        let pair = nb_connection_pair(DuplexOpts::default()).unwrap();
        let (c, s) = (&pair.client, &pair.server);
        assert_eq!(c.tls.alpn_protocol(), Some(ALPN_CONTROL));
        assert_eq!(s.tls.alpn_protocol(), Some(ALPN_CONTROL));
        assert_eq!(c.binding.secret(), s.binding.secret());
        assert_ne!(c.binding.secret(), &[0u8; 32]);
        // bukti: rahasia = exporter berlabel EXPORTER_CONTROL_BIND, bukan label lain
        let direct = c
            .tls
            .export_keying_material([0u8; 32], EXPORTER_CONTROL_BIND, None)
            .unwrap();
        assert_eq!(&direct, c.binding.secret());
        let other_label = c
            .tls
            .export_keying_material([0u8; 32], b"EXPORTER-lain", None)
            .unwrap();
        assert_ne!(other_label, direct);
        assert_eq!(c.peer, pair.server_device);
        assert_eq!(s.peer, pair.client_device);
        assert_eq!(c.binding.peer(), pair.server_device);
        // sesi lain menghasilkan rahasia lain
        let second = nb_connection_pair(DuplexOpts::default()).unwrap();
        assert_ne!(second.client.binding.secret(), c.binding.secret());
    }

    #[test]
    fn nb_pair_lifetime_token_is_weak_in_binding() {
        let pair = nb_connection_pair(DuplexOpts::default()).unwrap();
        let NbConnection {
            lifetime, binding, ..
        } = pair.client;
        let clone = binding.clone();
        assert!(binding.is_alive() && clone.is_alive());
        assert_eq!(Arc::strong_count(&lifetime), 1);
        drop(lifetime);
        assert!(!binding.is_alive());
        assert!(!clone.is_alive());
    }

    #[test]
    fn nb_pair_carries_application_data_with_tiny_mtu() {
        let mut pair = nb_connection_pair(DuplexOpts {
            mtu: Some(5),
            ..Default::default()
        })
        .unwrap();
        let payload: Vec<u8> = (0..2000u32).map(|i| (i % 251) as u8).collect();
        pair.client.tls.writer().write_all(&payload).unwrap();
        let mut got = Vec::new();
        for _ in 0..100_000 {
            pair.client.pump_for_test().unwrap();
            pair.server.pump_for_test().unwrap();
            let mut buf = [0u8; 512];
            match pair.server.tls.reader().read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                _ => {}
            }
            if got.len() >= payload.len() {
                break;
            }
        }
        assert_eq!(got, payload);
    }

    #[test]
    fn nb_pair_handshake_under_rate_and_jitter_with_manual_clock() {
        let clock = TestClock::new();
        let pair = nb_connection_pair(DuplexOpts {
            mtu: Some(64),
            rate_bytes_per_sec: Some(200_000),
            jitter: Some((Duration::from_millis(20), 42)),
            clock: Some(clock.clone()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(pair.client.binding.secret(), pair.server.binding.secret());
        assert!(clock.elapsed() > Duration::ZERO);
    }

    #[test]
    fn nb_pair_cut_surfaces_as_error() {
        let mut pair = nb_connection_pair(DuplexOpts::default()).unwrap();
        pair.handle.cut(crate::testkit::CutKind::Reset);
        pair.client.tls.writer().write_all(b"x").unwrap();
        assert!(pair.client.pump_for_test().is_err());
    }

    #[test]
    fn handshake_fails_when_cut_early() {
        let r = nb_connection_pair(DuplexOpts {
            cut_after_bytes: Some((100, crate::testkit::CutKind::Reset)),
            ..Default::default()
        });
        assert!(r.is_err());
    }

    fn peer(n: u8) -> PeerRecord {
        PeerRecord {
            id: [n; 32],
            name: format!("peer{n}"),
            cert_b64: "AA==".into(),
            perms: Default::default(),
            addresses: vec!["10.0.0.1:1".into()],
            auto_connect: true,
            swap_ctrl_cmd: false,
            pending: false,
            added_at: n as u64,
        }
    }

    #[test]
    fn store_load_returns_initial_and_default_is_empty() {
        let init = Persisted {
            peers: vec![peer(1)],
            layout: None,
            settings: Some(Settings::default()),
        };
        let store = MemoryStore::new(init.clone());
        assert_eq!(store.load().unwrap(), init);
        assert_eq!(MemoryStore::default().load().unwrap(), Persisted::default());
    }

    #[test]
    fn store_save_then_load_through_box_with_handle() {
        let (store, h) = MemoryStore::pair(Persisted::default());
        let boxed: Box<dyn Store> = Box::new(store);
        boxed.save_peers(&[peer(1), peer(2)]).unwrap();
        boxed.save_layout(&LayoutDoc::default()).unwrap();
        let settings = Settings::default();
        boxed.save_settings(&settings).unwrap();
        let loaded = boxed.load().unwrap();
        assert_eq!(loaded.peers, [peer(1), peer(2)]);
        assert_eq!(loaded.layout, Some(LayoutDoc::default()));
        assert_eq!(loaded.settings, Some(settings));
        assert_eq!(h.persisted(), loaded);
        assert_eq!(h.peers().len(), 2);
        assert!(h.layout().is_some() && h.settings().is_some());
        boxed.save_peers(&[]).unwrap();
        assert!(h.peers().is_empty());
        assert_eq!(
            (
                h.save_peers_calls(),
                h.save_layout_calls(),
                h.save_settings_calls()
            ),
            (2, 1, 1)
        );
        assert_eq!(h.save_calls(), 4);
    }

    #[test]
    fn store_failure_injection_once_and_always_keeps_content() {
        let (store, h) = MemoryStore::pair(Persisted {
            peers: vec![peer(1)],
            ..Default::default()
        });
        h.fail_next_save();
        assert!(store.save_peers(&[peer(2)]).is_err());
        assert_eq!(h.peers(), [peer(1)]);
        store.save_peers(&[peer(2)]).unwrap();
        assert_eq!(h.peers(), [peer(2)]);
        h.fail_all_saves();
        assert!(store.save_layout(&LayoutDoc::default()).is_err());
        assert!(store.save_settings(&Settings::default()).is_err());
        assert!(h.layout().is_none() && h.settings().is_none());
        h.clear_failure();
        store.save_layout(&LayoutDoc::default()).unwrap();
        assert_eq!(h.failed_saves(), 3);
        assert_eq!(h.save_calls(), 5);
    }
}
