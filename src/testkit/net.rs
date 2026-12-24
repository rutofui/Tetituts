//! Testkit bagian `net` (fitur `net`): jam uji engine, pasangan
//! `Connection` lewat TCP loopback, pasangan `NbConnection` TLS dalam memori,
//! `MemoryStore` (impl `engine::api::Store`).
//! Diisi WS-00/S4.
//!
//! # Rig engine
//!
//! Harness tes integrasi engine nyata di loopback. Dipakai `tests/engine_pairing.rs`
//! dan (berikutnya) `tests/engine_control.rs`, `tests/engine_broadcast.rs`.
//!
//! * [`TestPeer`] = satu engine nyata (`engine::start_with`) dengan adaptor palsu
//!   testkit, identitas sementara, `MemoryStore`, direktori tmp, port acak di
//!   127.0.0.1. Pegangan adaptor publik: `sink` (input yang DITERIMA tujuan),
//!   `source` (suntik input di pengendali), `clipboard`, `monitors`, `session`,
//!   `permissions`, `store`, `clock` (`Some` bila `PeerOpts::manual_clock`).
//! * Event: `wait_event(pred, timeout)` mengonsumsi event pertama (urutan masuk)
//!   yang cocok dan membiarkan sisanya; `wait_state(pred, timeout)` menunggu
//!   `AppState` terbaru yang cocok (State tidak masuk antrean event).
//!   `expect_event`/`expect_state` = versi panik dengan tenggat `WAIT` (10 s).
//!   Jam manual: tiap 100 ms diam di loop tunggu, jam maju 100 ms (melepas
//!   penahan snapshot 10 Hz dan backoff dial); waktu lain maju hanya lewat
//!   `TestPeer::advance`.
//! * Pairing: `start_pairing` (sampai prompt kedua sisi), `confirm`,
//!   `pair`/`pair_with` (alur penuh), `wait_session` (kedua sisi saling online).
//!   Konvensi: `host` = pemilik jendela (tujuan), `guest` = pemrakarsa
//!   (`PairWith`); `make_controller` berlaku untuk guest.
//! * [`Fleet`]: 1 pengendali + N tujuan, tiap tujuan dipasangkan lewat
//!   [`TcpRelay`] sehingga tautan satu tujuan dapat dibekukan/diputus.
//! * [`TcpRelay`]: penerus TCP byte-buta (TLS tetap ujung ke ujung) di depan satu
//!   peer. `freeze(Dir)` menahan byte satu arah TANPA menutup koneksi ("berhenti
//!   membalas": `Dir::ToClient` beku = tujuan tak membalas; `Dir::ToTarget` beku
//!   = pengendali tak mengirim). `cut()` memutus semua koneksi. Penghitung
//!   `bytes`/`accepted`/`open_connections` untuk sinkronisasi tanpa sleep.
//! * [`MitmProxy`]: penengah aktif pairing (ALPN pair/1): SAS jujur di tiap sisi
//!   dengan identitas sendiri, sehingga kode SAS kedua sisi BERBEDA.
//! * [`RawInitiator`]: pemrakarsa pairing mentah (kirim `Commit` sah lalu diam;
//!   jatuhkan = percobaan gagal tanpa dialog), untuk menghabiskan kuota jendela.
//! * Engine tidak punya kait pembeku tautan; penerus TCP adalah alternatifnya.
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
use crate::ports::{BleTransport, DuplexIo};
use crate::proto::{DeviceId, LeasePurpose, Message, OfferId, ALPN_CONTROL};
use crate::transport::{Channel, Connection, Credentials};
use rustls::pki_types::ServerName;
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, Weak};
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
    // Identitas fresh yang saling dipin: tes menyuntik kepercayaan langsung.
    let creds = |own: &Identity, peer: &Identity| Credentials {
        certificate: own.certificate().clone(),
        key: own.private_key(),
        peer: peer.certificate().clone(),
    };
    let client = creds(&a, &b);
    let server = creds(&b, &a);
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
    /// Hanya `save_settings` berikutnya yang gagal (sekali).
    SettingsOnce,
    /// The volume stops accepting any writes when the next settings write begins.
    FromSettings,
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
        StoreFailure::None | StoreFailure::SettingsOnce | StoreFailure::FromSettings => Ok(()),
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
    fn save_pairing(&self, peers: &[PeerRecord], settings: &Settings) -> io::Result<()> {
        let mut st = lock(&self.shared);
        st.save_peers_calls += 1;
        store_failed(&mut st)?;
        settings_write_allowed(&mut st)?;
        st.data.peers = peers.to_vec();
        st.data.settings = Some(settings.clone());
        Ok(())
    }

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
        self.save_layout_state(layout, &[])
    }

    fn save_layout_state(&self, layout: &LayoutDoc, profiles: &[LayoutDoc]) -> io::Result<()> {
        let mut st = lock(&self.shared);
        st.save_layout_calls += 1;
        store_failed(&mut st)?;
        st.data.layout = Some(layout.clone());
        st.data.layout_profiles = profiles.to_vec();
        Ok(())
    }

    fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        let mut st = lock(&self.shared);
        settings_write_allowed(&mut st)?;
        st.data.settings = Some(settings.clone());
        Ok(())
    }
}

fn settings_write_allowed(st: &mut StoreState) -> io::Result<()> {
    st.save_settings_calls += 1;
    if matches!(
        st.failure,
        StoreFailure::SettingsOnce | StoreFailure::FromSettings
    ) {
        st.failure = if st.failure == StoreFailure::FromSettings {
            StoreFailure::Always
        } else {
            StoreFailure::None
        };
        st.failed_saves += 1;
        return Err(io::Error::other("injected settings failure"));
    }
    store_failed(st)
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

    /// Hanya `save_settings` berikutnya gagal sekali; `save_peers`/`save_layout` normal.
    pub fn fail_next_settings_save(&self) {
        lock(&self.shared).failure = StoreFailure::SettingsOnce;
    }

    pub fn fail_all_from_next_settings_save(&self) {
        lock(&self.shared).failure = StoreFailure::FromSettings;
    }

    /// Semua `save_*` gagal sampai `clear_failure`.
    pub fn fail_all_saves(&self) {
        lock(&self.shared).failure = StoreFailure::Always;
    }

    pub fn clear_failure(&self) {
        lock(&self.shared).failure = StoreFailure::None;
    }
}

// ===================================================================== rig engine: dokumentasi di awal berkas.

use crate::engine::api::{
    AppState, ClipboardView, Endpoint, EngineCommand, EngineConfig, EngineError, EngineEvent,
    EngineHandle, FocusView, HookCtx, PeerView, Reply, SharingHooks, TransferView,
};
use crate::engine::sharing::Sharing;
use crate::engine::{start_with, BackoffCfg, BindMode, EngineEnv, NetTuning};
use crate::pair_sas::{
    decode_pair, encode_pair, Abort, OsNonces, PairMsg, SasInitiator, SasResponder, SasSession,
    EXPORTER_PAIR,
};
use crate::pairing::fingerprint;
use crate::ports::{Adapters, PowerHint};
use crate::proto::{Limits, Perms};
use crate::testkit::{
    ClipHandle, FixedMonitors, GrantedPermissions, ManualSession, MemoryClipboard, MonitorsHandle,
    NoPower, PermissionsHandle, RecordingSink, ScriptedSource, SessionHandle, SinkHandle,
    SourceHandle,
};
use crate::transport::{accept_any, connect_pairing, Accepted, PairAcceptGate};
use crate::trust::TrustStore;
use std::collections::VecDeque;
use std::net::{Shutdown, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

/// Tenggat bawaan `expect_*` (longgar; tes tidak boleh bergantung pada kecepatan).
pub const WAIT: Duration = Duration::from_secs(10);
/// Diam selama ini di loop tunggu = jam manual dimajukan sebesar ini.
const IDLE_NUDGE: Duration = Duration::from_millis(100);

static RIG_SEQ: AtomicU64 = AtomicU64::new(0);

/// Direktori tmp unik per peer; dihapus saat dijatuhkan.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let tag: String = tag
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = std::env::temp_dir().join(format!(
            "tetituts-rig-{}-{}-{tag}",
            std::process::id(),
            RIG_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("direktori tmp rig");
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------------ penerus TCP

/// Arah di penerus: `ToTarget` = klien (pendial) -> peer di belakang penerus;
/// `ToClient` = sebaliknya.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    ToTarget = 0,
    ToClient = 1,
}

struct RelayShared {
    stop: AtomicBool,
    frozen: [AtomicBool; 2],
    moved: [AtomicU64; 2],
    accepted: AtomicU64,
    // A relay can be half-closed. Keep a weak reference until the last
    // direction finishes, without extending the lifetime of either socket.
    connections: Mutex<Vec<Weak<[TcpStream; 2]>>>,
    epoch: AtomicU64,
    /// Koneksi dengan nomor < nilai ini ditahan pada arahnya (WS-31 S-C): menahan
    /// koneksi yang SUDAH ada saja, koneksi baru tetap lancar.
    frozen_below: [AtomicU64; 2],
    /// Batas laju per arah per koneksi (byte/detik); 0 = tanpa batas.
    rate: AtomicU64,
    read_limit: AtomicUsize,
    /// Koneksi baru ditahan dua arah sampai dilepas (jabat tangan lambat).
    hold_new: AtomicBool,
    held: Mutex<Vec<Arc<AtomicBool>>>,
    /// Koneksi baru langsung ditutup (tautan mati; sesi tak bisa tersambung ulang).
    refuse: AtomicBool,
    refuse_next: AtomicBool,
}

/// Penerus TCP loopback di depan satu alamat; lihat komentar modul rig.
pub struct TcpRelay {
    addr: SocketAddr,
    shared: Arc<RelayShared>,
    accept_thread: Option<JoinHandle<()>>,
}

impl TcpRelay {
    pub fn start(target: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(RelayShared {
            stop: AtomicBool::new(false),
            frozen: [AtomicBool::new(false), AtomicBool::new(false)],
            moved: [AtomicU64::new(0), AtomicU64::new(0)],
            accepted: AtomicU64::new(0),
            connections: Mutex::new(Vec::new()),
            epoch: AtomicU64::new(0),
            frozen_below: [AtomicU64::new(0), AtomicU64::new(0)],
            rate: AtomicU64::new(0),
            read_limit: AtomicUsize::new(usize::MAX),
            hold_new: AtomicBool::new(false),
            held: Mutex::new(Vec::new()),
            refuse: AtomicBool::new(false),
            refuse_next: AtomicBool::new(false),
        });
        let s = shared.clone();
        let accept_thread = thread::spawn(move || {
            while !s.stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((client, _)) => {
                        if s.refuse.load(Ordering::SeqCst)
                            || s.refuse_next.swap(false, Ordering::SeqCst)
                        {
                            let _ = client.shutdown(Shutdown::Both);
                            continue;
                        }
                        let Ok(up) = TcpStream::connect(target) else {
                            continue;
                        };
                        if client.set_nonblocking(false).is_err() {
                            continue;
                        }
                        let sockets = Arc::new([client, up]);
                        let (id, epoch) = {
                            let mut connections = lock(&s.connections);
                            if s.stop.load(Ordering::SeqCst) {
                                break;
                            }
                            connections.retain(|c| c.strong_count() > 0);
                            connections.push(Arc::downgrade(&sockets));
                            (
                                s.accepted.fetch_add(1, Ordering::SeqCst) + 1,
                                s.epoch.load(Ordering::SeqCst),
                            )
                        };
                        let hold = Arc::new(AtomicBool::new(s.hold_new.load(Ordering::SeqCst)));
                        if hold.load(Ordering::SeqCst) {
                            lock(&s.held).push(hold.clone());
                        }
                        for dir in [Dir::ToTarget, Dir::ToClient] {
                            let sockets = sockets.clone();
                            let s2 = s.clone();
                            let hold = hold.clone();
                            thread::spawn(move || {
                                pump(&s2, &sockets, dir, epoch, id, &hold);
                            });
                        }
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Ok(TcpRelay {
            addr,
            shared,
            accept_thread: Some(accept_thread),
        })
    }

    /// Penerus di depan engine `peer`.
    pub fn in_front_of(peer: &TestPeer) -> Self {
        Self::start(peer.socket_addr()).expect("penerus TCP")
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `"127.0.0.1:<port>"` untuk `Endpoint::Ip`.
    pub fn endpoint(&self) -> String {
        self.addr.to_string()
    }

    /// Tahan byte arah `dir` (koneksi tetap terbuka).
    pub fn freeze(&self, dir: Dir) {
        self.shared.frozen[dir as usize].store(true, Ordering::SeqCst);
    }

    pub fn thaw(&self, dir: Dir) {
        self.shared.frozen[dir as usize].store(false, Ordering::SeqCst);
    }

    pub fn freeze_all(&self) {
        self.freeze(Dir::ToTarget);
        self.freeze(Dir::ToClient);
    }

    pub fn thaw_all(&self) {
        self.thaw(Dir::ToTarget);
        self.thaw(Dir::ToClient);
    }

    /// Putuskan semua koneksi yang sedang berjalan (koneksi baru tetap diterima).
    pub fn cut(&self) {
        // Close the current generation before registering another connection.
        let connections = lock(&self.shared.connections);
        self.shared.epoch.fetch_add(1, Ordering::SeqCst);
        for sockets in connections.iter().filter_map(Weak::upgrade) {
            for socket in sockets.iter() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }

    /// Tahan arah `dir` hanya pada koneksi yang SUDAH terbuka; koneksi baru lancar
    /// (mis. tahan kanal kendali selagi koneksi data baru lewat).
    pub fn freeze_existing(&self, dir: Dir) {
        let n = self.shared.accepted.load(Ordering::SeqCst) + 1;
        self.shared.frozen_below[dir as usize].store(n, Ordering::SeqCst);
    }

    pub fn thaw_existing(&self, dir: Dir) {
        self.shared.frozen_below[dir as usize].store(0, Ordering::SeqCst);
    }

    /// Batasi laju tiap arah tiap koneksi (`None` = lepas). Memberi jendela putus
    /// di tengah transfer tanpa sleep tetap di tes.
    pub fn throttle(&self, bytes_per_sec: Option<u64>) {
        self.shared
            .rate
            .store(bytes_per_sec.unwrap_or(0), Ordering::SeqCst);
    }

    /// Split the byte stream into small reads, including during handshakes.
    pub fn limit_read(&self, bytes: usize) {
        self.shared.read_limit.store(bytes.max(1), Ordering::SeqCst);
    }

    /// Koneksi baru langsung ditutup selama `on` (tautan mati total setelah `cut`).
    pub fn refuse(&self, on: bool) {
        self.shared.refuse.store(on, Ordering::SeqCst);
    }

    /// Drop only the next connection. Already-open control links stay live.
    pub fn refuse_next(&self) {
        self.shared.refuse_next.store(true, Ordering::SeqCst);
    }

    /// Koneksi BARU ditahan dua arah (jabat tangan lambat) sampai `release_*`.
    pub fn hold_new(&self, on: bool) {
        self.shared.hold_new.store(on, Ordering::SeqCst);
    }

    /// Jumlah koneksi yang masih ditahan.
    pub fn held(&self) -> usize {
        lock(&self.shared.held)
            .iter()
            .filter(|h| h.load(Ordering::SeqCst))
            .count()
    }

    /// Lepas koneksi tertahan urutan ke-`i` (urutan tiba sejak `hold_new`).
    pub fn release_nth(&self, i: usize) {
        if let Some(h) = lock(&self.shared.held).get(i) {
            h.store(false, Ordering::SeqCst);
        }
    }

    /// Matikan `hold_new` dan lepas semua koneksi tertahan.
    pub fn release_held(&self) {
        self.shared.hold_new.store(false, Ordering::SeqCst);
        for h in lock(&self.shared.held).drain(..) {
            h.store(false, Ordering::SeqCst);
        }
    }

    /// Jumlah byte yang sudah diteruskan ke arah `dir`.
    pub fn bytes(&self, dir: Dir) -> u64 {
        self.shared.moved[dir as usize].load(Ordering::SeqCst)
    }

    /// Tunggu sampai `bytes(dir) > n` (sinkronisasi tanpa sleep tetap).
    pub fn wait_bytes_above(&self, dir: Dir, n: u64, timeout: Duration) -> bool {
        poll_until(timeout, || self.bytes(dir) > n)
    }

    /// Koneksi masuk yang pernah diterima.
    pub fn accepted(&self) -> u64 {
        self.shared.accepted.load(Ordering::SeqCst)
    }

    /// Koneksi yang masih terbuka (paling tidak satu arah masih hidup).
    pub fn open_connections(&self) -> usize {
        lock(&self.shared.connections)
            .iter()
            .filter(|c| c.strong_count() > 0)
            .count()
    }
}

impl Drop for TcpRelay {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.cut();
        if let Some(t) = self.accept_thread.take() {
            let _ = t.join();
        }
    }
}

fn pump(
    shared: &RelayShared,
    sockets: &[TcpStream; 2],
    dir: Dir,
    epoch: u64,
    id: u64,
    hold: &AtomicBool,
) {
    let i = dir as usize;
    let (mut src, mut dst) = (&sockets[i], &sockets[1 - i]);
    let mut buf = [0u8; 16 * 1024];
    let alive =
        || !shared.stop.load(Ordering::SeqCst) && shared.epoch.load(Ordering::SeqCst) == epoch;
    let mut hard = false;
    while alive() {
        #[cfg(windows)]
        // A pending recv on a half-closed Windows socket may ignore shutdown.
        match crate::transport::tcp_readable(src, 20) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => {
                hard = true;
                break;
            }
        }
        let limit = shared.read_limit.load(Ordering::SeqCst).min(buf.len());
        match src.read(&mut buf[..limit]) {
            Ok(0) => break,
            Ok(n) => {
                while (shared.frozen[i].load(Ordering::SeqCst)
                    || id < shared.frozen_below[i].load(Ordering::SeqCst)
                    || hold.load(Ordering::SeqCst))
                    && alive()
                {
                    thread::sleep(Duration::from_millis(5));
                }
                if !alive() || dst.write_all(&buf[..n]).is_err() {
                    hard = true;
                    break;
                }
                shared.moved[i].fetch_add(n as u64, Ordering::SeqCst);
                if let Some(us) =
                    (n as u64 * 1_000_000).checked_div(shared.rate.load(Ordering::SeqCst))
                {
                    thread::sleep(Duration::from_micros(us));
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => {
                hard = true;
                break;
            }
        }
    }
    if hard || !alive() {
        let _ = src.shutdown(Shutdown::Both);
        let _ = dst.shutdown(Shutdown::Both);
    } else {
        let _ = dst.shutdown(Shutdown::Write);
    }
}

/// Ulangi `f` sampai benar atau tenggat lewat. Pemantauan kondisi, BUKAN sleep tetap.
pub fn poll_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

// ------------------------------------------------------------------ penengah MITM

/// Penengah aktif untuk jalur pairing (`pair/1`): menjawab pemrakarsa sebagai
/// penjawab SAS dengan identitasnya sendiri dan mendial tujuan sebagai pemrakarsa
/// SAS (protokol jujur di tiap sisi; komitmen mengikat eksporter TLS dan sidik
/// jari, jadi frame tidak bisa sekadar diteruskan). Hasilnya kedua sisi menampilkan
/// kode SAS yang BERBEDA, dan sidik jari lawan di dialog adalah milik penengah.
/// Setelah itu koneksi dibiarkan terbuka sampai penengah dijatuhkan.
pub struct MitmProxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl MitmProxy {
    pub fn start(target: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let identity = Arc::new(Identity::generate().map_err(other)?);
        let s = stop.clone();
        let accept_thread = thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((client, _)) => {
                        let _ = client.set_nonblocking(false);
                        let (s, id) = (s.clone(), identity.clone());
                        thread::spawn(move || {
                            let _ = mitm_session(client, target, &id, &s);
                        });
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Ok(MitmProxy {
            addr,
            stop,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn endpoint(&self) -> String {
        self.addr.to_string()
    }
}

impl Drop for MitmProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.accept_thread.take() {
            let _ = t.join();
        }
    }
}

fn read_msg(conn: &mut Connection) -> io::Result<PairMsg> {
    decode_pair(&conn.read_frame()?)
}

fn send_msgs(conn: &mut Connection, msgs: &[PairMsg]) -> io::Result<()> {
    for m in msgs {
        conn.write_frame(&encode_pair(m)?)?;
    }
    Ok(())
}

fn mitm_session(
    client: TcpStream,
    target: SocketAddr,
    id: &Identity,
    stop: &AtomicBool,
) -> io::Result<()> {
    let gate = PairAcceptGate::default();
    gate.open();
    let Accepted::Pairing {
        conn: mut from_client,
        peer_cert,
    } = accept_any(client, id, &TrustStore::new(), &gate, TCP_TIMEOUT).map_err(other)?
    else {
        return Err(other("MITM: bukan koneksi pairing"));
    };
    let (mut to_target, target_cert) =
        connect_pairing(TcpStream::connect(target)?, id, TCP_TIMEOUT).map_err(other)?;
    from_client.set_io_timeout(TCP_TIMEOUT)?;
    to_target.set_io_timeout(TCP_TIMEOUT)?;
    let (fp_m, fp_c, fp_t) = (
        id.fingerprint(),
        fingerprint(&peer_cert),
        fingerprint(&target_cert),
    );
    let now = Instant::now();
    let mut toward_client = SasResponder::new(
        from_client.exporter(EXPORTER_PAIR, b"")?,
        fp_m,
        fp_c,
        "penengah".into(),
        &mut OsNonces,
    )?;
    let (mut toward_target, commit) = SasInitiator::new(
        to_target.exporter(EXPORTER_PAIR, b"")?,
        fp_m,
        fp_t,
        "penengah".into(),
        &mut OsNonces,
    )?;
    // C -> M: Commit; M -> C: Nonce; M -> T: Commit; T -> M: Nonce; M -> T: Reveal; C -> M: Reveal.
    let reply = toward_client
        .step(read_msg(&mut from_client)?, now)
        .map_err(abort)?;
    send_msgs(&mut from_client, &reply)?;
    send_msgs(&mut to_target, &[commit])?;
    let reply = toward_target
        .step(read_msg(&mut to_target)?, now)
        .map_err(abort)?;
    send_msgs(&mut to_target, &reply)?;
    toward_client
        .step(read_msg(&mut from_client)?, now)
        .map_err(abort)?;
    while !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn abort(a: Abort) -> io::Error {
    other(format!("MITM: sesi SAS berhenti: {a:?}"))
}

/// Pemrakarsa pairing mentah: identitas baru, `Commit` sah, lalu diam sampai
/// dijatuhkan (menggagalkan satu percobaan tanpa dialog atau penolakan pengguna).
pub struct RawInitiator {
    _conn: Connection,
}

impl RawInitiator {
    pub fn commit(target: SocketAddr) -> io::Result<Self> {
        let id = Identity::generate().map_err(other)?;
        let (mut conn, cert) =
            connect_pairing(TcpStream::connect(target)?, &id, TCP_TIMEOUT).map_err(other)?;
        let (_sas, commit) = SasInitiator::new(
            conn.exporter(EXPORTER_PAIR, b"")?,
            id.fingerprint(),
            fingerprint(&cert),
            "mentah".into(),
            &mut OsNonces,
        )?;
        send_msgs(&mut conn, &[commit])?;
        Ok(RawInitiator { _conn: conn })
    }
}

// ------------------------------------------------------------------ kait dan power uji

/// Catatan `DialerProbe`: peer yang terlihat kait (`HookCtx::peers`) dan yang
/// `data_dialer(peer).is_some()`, sekarang (`*_now`) dan pernah (`*_ever`).
#[derive(Clone, Debug, Default)]
pub struct DialerLog {
    pub exposed_now: Vec<DeviceId>,
    pub dialer_now: Vec<DeviceId>,
    pub exposed_ever: Vec<DeviceId>,
    pub dialer_ever: Vec<DeviceId>,
}

/// Kait yang mencatat `HookCtx::data_dialer` tiap `tick` (<= 250 ms selagi ada sesi).
pub struct DialerProbe {
    log: Arc<Mutex<DialerLog>>,
}

impl DialerProbe {
    pub fn new() -> (Self, Arc<Mutex<DialerLog>>) {
        let log = Arc::new(Mutex::new(DialerLog::default()));
        (Self { log: log.clone() }, log)
    }
}

impl SharingHooks for DialerProbe {
    fn on_message(&mut self, _: &mut HookCtx<'_>, _: DeviceId, _: &Message) {}
    fn on_command(&mut self, _: &mut HookCtx<'_>, _: &EngineCommand) {}
    fn on_focus_changed(&mut self, _: &mut HookCtx<'_>, _: FocusView, _: FocusView) {}
    fn on_target_lease_changed(
        &mut self,
        _: &mut HookCtx<'_>,
        _: Option<(DeviceId, LeasePurpose)>,
    ) {
    }
    fn on_peer_gone(&mut self, _: &mut HookCtx<'_>, _: DeviceId) {}
    fn on_data_connection(&mut self, _: &mut HookCtx<'_>, _: DeviceId, _: OfferId, _: Connection) {}
    fn on_job(&mut self, _: &mut HookCtx<'_>, _: Box<dyn std::any::Any + Send>) {}
    fn tick(&mut self, cx: &mut HookCtx<'_>, _: Instant) {
        let exposed = cx.peers();
        let dialer: Vec<DeviceId> = exposed
            .iter()
            .copied()
            .filter(|p| cx.data_dialer(*p).is_some())
            .collect();
        let mut log = lock(&self.log);
        for p in &exposed {
            if !log.exposed_ever.contains(p) {
                log.exposed_ever.push(*p);
            }
        }
        for p in &dialer {
            if !log.dialer_ever.contains(p) {
                log.dialer_ever.push(*p);
            }
        }
        log.exposed_now = exposed;
        log.dialer_now = dialer;
    }
}

/// `PowerHint` yang menghitung penjaga aktif (`active`, turun saat guard di-drop)
/// dan total `hold_active` (`holds`).
#[derive(Clone, Default)]
pub struct CountingPower {
    pub active: Arc<AtomicUsize>,
    pub holds: Arc<AtomicUsize>,
}

struct CountingGuard(Arc<AtomicUsize>);

impl Drop for CountingGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PowerHint for CountingPower {
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        self.holds.fetch_add(1, Ordering::SeqCst);
        self.active.fetch_add(1, Ordering::SeqCst);
        Box::new(CountingGuard(self.active.clone()))
    }
}

// ------------------------------------------------------------------ peer uji

/// Opsi `TestPeer::start`. Bawaan: bind loopback, tanpa iklan mDNS, jabat tangan
/// 5 s, backoff 100-800 ms, batas laju longgar, jam nyata, bukan pengendali.
pub struct PeerOpts {
    pub name: String,
    pub controller: bool,
    pub manual_clock: bool,
    pub port: u16,
    pub identity: Option<Identity>,
    pub persisted: Persisted,
    pub tuning: NetTuning,
    pub takeover_pause: Option<Duration>,
    /// OS yang diumumkan di `Hello`; `None` = OS build ini.
    pub os: Option<crate::proto::Os>,
    pub hooks: Option<Box<dyn SharingHooks>>,
    pub power: Option<Box<dyn PowerHint>>,
    /// Pasang kait berbagi produksi (`engine::sharing::Sharing`) bila `hooks` kosong.
    pub sharing: bool,
    pub limits: Option<Limits>,
    /// Transport BLE (`Adapters.ble`); `None` = tanpa BLE (perilaku lama).
    pub ble: Option<Box<dyn BleTransport>>,
    /// Optional desktop profile for testing live adapter changes.
    pub desktop: Option<crate::engine::api::DesktopBackend>,
    pub ble_factory: Option<crate::engine::api::BleFactory>,
    pub folder_drag: Option<std::sync::mpsc::SyncSender<crate::engine::api::DragNotice>>,
}

impl PeerOpts {
    pub fn new(name: &str) -> Self {
        PeerOpts {
            name: name.to_string(),
            controller: false,
            manual_clock: false,
            port: 0,
            identity: None,
            persisted: Persisted::default(),
            tuning: NetTuning {
                bind: BindMode::Loopback,
                advertise: false,
                handshake_timeout: Duration::from_secs(5),
                rate_burst: 100_000,
                backoff: BackoffCfg {
                    min: Duration::from_millis(100),
                    max: Duration::from_millis(800),
                },
                tailscale_auto: None,
                ..NetTuning::default()
            },
            takeover_pause: None,
            os: None,
            hooks: None,
            power: None,
            sharing: false,
            limits: None,
            ble: None,
            desktop: None,
            ble_factory: None,
            folder_drag: None,
        }
    }

    /// Pasang transport BLE (`FakeBle::transport`) sebagai `Adapters.ble`.
    pub fn ble(mut self, transport: Box<dyn BleTransport>) -> Self {
        self.ble = Some(transport);
        self
    }

    /// Pasang kait berbagi produksi `Sharing::new(id, &cfg, &settings)`.
    /// Sampai engine memasangnya sendiri (TIKET T1), tes berbagi memakai ini; sesudah
    /// itu bendera ini tak berpengaruh buruk (kait eksplisit tetap menang).
    pub fn sharing(mut self) -> Self {
        self.sharing = true;
        self
    }

    /// Ganti `EngineConfig::limits` (mis. batas berkas rute cepat kecil untuk uji
    /// penolakan ukuran; loopback selalu rute cepat).
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    /// Ganti kait berbagi (mis. [`DialerProbe`]).
    pub fn hooks(mut self, hooks: impl SharingHooks + 'static) -> Self {
        self.hooks = Some(Box::new(hooks));
        self
    }

    /// Ganti `PowerHint` (mis. [`CountingPower`]).
    pub fn power(mut self, power: impl PowerHint + 'static) -> Self {
        self.power = Some(Box::new(power));
        self
    }

    pub fn controller(mut self) -> Self {
        self.controller = true;
        self
    }

    /// Engine memakai `ManualClock` (akses lewat `TestPeer::clock`/`advance`).
    pub fn manual_clock(mut self) -> Self {
        self.manual_clock = true;
        self
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn identity(mut self, identity: Identity) -> Self {
        self.identity = Some(identity);
        self
    }

    pub fn persisted(mut self, persisted: Persisted) -> Self {
        self.persisted = persisted;
        self
    }

    pub fn tuning(mut self, f: impl FnOnce(&mut NetTuning)) -> Self {
        f(&mut self.tuning);
        self
    }

    pub fn takeover_pause(mut self, d: Duration) -> Self {
        self.takeover_pause = Some(d);
        self
    }
}

struct Inbox {
    rx: Receiver<EngineEvent>,
    backlog: VecDeque<EngineEvent>,
    state: Option<AppState>,
    closed: bool,
    /// Tampilan berbagi terakhir (dua bentuk, lihat [`SharingView`]).
    sharing: SharingView,
    /// Sudah pernah melihat `State` parsial dari kait (T2 belum masuk di engine).
    seen_partial: bool,
    /// Riwayat tampilan transfer (satu entri per perubahan), untuk menegaskan keadaan
    /// sementara (`Suspended`, `Conflict`) yang sudah lewat saat tes memeriksa.
    history: Vec<TransferView>,
}

/// Tampilan berbagi: hanya `transfers` dan `clipboard` yang bermakna.
///
/// Dua bentuk sumbernya, keduanya dibaca sama: (1) `State` PARSIAL dari kait berbagi
/// (`me.id` nol; keadaan sekarang, sebelum TIKET T2), (2) `State` engine penuh yang
/// sudah memuat tampilan kait (setelah T2). Tes memakai [`TestPeer::sharing_view`]
/// dan tidak perlu diubah saat T2 digabung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharingView {
    pub transfers: Vec<TransferView>,
    pub clipboard: ClipboardView,
}

impl SharingView {
    fn of(s: &AppState) -> Self {
        SharingView {
            transfers: s.transfers.clone(),
            clipboard: s.clipboard.clone(),
        }
    }

    pub fn transfer(&self, offer: crate::proto::OfferId) -> Option<&TransferView> {
        self.transfers.iter().find(|t| t.offer == offer)
    }
}

/// `State` yang diterbitkan kait memuat `me.id` nol.
fn is_partial(s: &AppState) -> bool {
    s.me.id == [0u8; 32]
}

impl Inbox {
    /// Masukkan satu event: `State` dipisah antara tampilan engine dan berbagi.
    fn absorb(&mut self, ev: EngineEvent) {
        match ev {
            EngineEvent::State(s) if is_partial(&s) => {
                self.seen_partial = true;
                self.set_sharing(SharingView::of(&s));
            }
            EngineEvent::State(s) => {
                if !self.seen_partial {
                    self.set_sharing(SharingView::of(&s));
                }
                self.state = Some(s);
            }
            other => self.backlog.push_back(other),
        }
    }

    fn set_sharing(&mut self, v: SharingView) {
        for t in &v.transfers {
            let last = self.history.iter().rev().find(|h| h.offer == t.offer);
            if last != Some(t) {
                self.history.push(t.clone());
            }
        }
        self.sharing = v;
    }
}

/// Satu engine nyata + pegangan adaptor palsu; lihat komentar modul rig.
pub struct TestPeer {
    pub name: String,
    pub id: DeviceId,
    pub port: u16,
    pub handle: EngineHandle,
    pub sink: SinkHandle,
    pub source: SourceHandle,
    pub clipboard: ClipHandle,
    pub monitors: MonitorsHandle,
    pub session: SessionHandle,
    pub permissions: PermissionsHandle,
    pub store: StoreHandle,
    pub clock: Option<Arc<ManualClock>>,
    pub dir: TempDir,
    buffered_pair_confirms: Arc<AtomicU64>,
    inbox: Mutex<Inbox>,
}

impl TestPeer {
    pub fn new(name: &str) -> Self {
        Self::start(PeerOpts::new(name))
    }

    pub fn start(opts: PeerOpts) -> Self {
        let identity = opts
            .identity
            .unwrap_or_else(|| Identity::generate().expect("identitas sementara"));
        let id = identity.fingerprint();
        let dir = TempDir::new(&opts.name);
        let (receive, cache) = (dir.path().join("terima"), dir.path().join("cache"));
        std::fs::create_dir_all(&receive).expect("folder terima");
        std::fs::create_dir_all(&cache).expect("folder cache");
        let profile = format!("rig-{}", RIG_SEQ.fetch_add(1, Ordering::Relaxed));
        let mut cfg = EngineConfig::new(opts.name.clone(), opts.port, profile, receive, cache);
        cfg.controller = opts.controller;
        cfg.desktop = opts.desktop;
        cfg.ble_factory = opts.ble_factory;
        cfg.folder_drag = opts.folder_drag;
        if let Some(l) = opts.limits.clone() {
            cfg.limits = l;
        }
        let hooks = match opts.hooks {
            Some(h) => Some(h),
            None if opts.sharing => {
                let settings =
                    crate::engine::effective_settings(opts.persisted.settings.clone(), &cfg);
                Some(Box::new(Sharing::new(id, &cfg, &settings)) as Box<dyn SharingHooks>)
            }
            None => None,
        };

        let sink = RecordingSink::new();
        let source = ScriptedSource::observing();
        let monitors = FixedMonitors::single();
        let clipboard = MemoryClipboard::new();
        let session = ManualSession::new();
        let permissions = GrantedPermissions::new();
        let (sink_h, source_h, mon_h, clip_h, sess_h, perm_h) = (
            sink.handle(),
            source.handle(),
            monitors.handle(),
            clipboard.handle(),
            session.handle(),
            permissions.handle(),
        );
        sink_h.guard(source_h.clone());
        let adapters = Adapters {
            sink: Box::new(sink),
            source: Box::new(source),
            monitors: Box::new(monitors),
            clipboard: Box::new(clipboard),
            session: Box::new(session),
            permissions: Box::new(permissions),
            power: opts.power.unwrap_or_else(|| Box::new(NoPower)),
            ble: opts.ble,
        };
        let (mem, store) = MemoryStore::pair(opts.persisted);
        let clock = opts.manual_clock.then(|| Arc::new(ManualClock::new()));
        let mut env = EngineEnv {
            net: opts.tuning,
            os: opts.os,
            ..EngineEnv::default()
        };
        if let Some(c) = &clock {
            env.clock = c.clone();
        }
        if let Some(d) = opts.takeover_pause {
            env.takeover_pause = d;
        }
        env.hooks = hooks;
        let buffered_pair_confirms = env.buffered_pair_confirms.clone();
        let (handle, rx) =
            start_with(cfg, identity, adapters, Box::new(mem), env).expect("engine start");
        let mut inbox = Inbox {
            rx,
            backlog: VecDeque::new(),
            state: None,
            closed: false,
            sharing: SharingView {
                transfers: Vec::new(),
                clipboard: ClipboardView {
                    paused: false,
                    status: crate::engine::api::ClipboardStatus::Idle,
                    origin: None,
                    recipient: None,
                },
            },
            seen_partial: false,
            history: Vec::new(),
        };
        let deadline = Instant::now() + WAIT;
        while inbox.state.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            match inbox.rx.recv_timeout(left) {
                Ok(ev) => inbox.absorb(ev),
                Err(e) => panic!("{}: State pertama tidak datang: {e:?}", opts.name),
            }
        }
        let port = inbox.state.as_ref().map_or(0, |s| s.me.port);
        TestPeer {
            name: opts.name,
            id,
            port,
            handle,
            sink: sink_h,
            source: source_h,
            clipboard: clip_h,
            monitors: mon_h,
            session: sess_h,
            permissions: perm_h,
            store,
            clock,
            dir,
            buffered_pair_confirms,
            inbox: Mutex::new(inbox),
        }
    }

    /// Complete peer confirmations seen while the local pairing dialog was open.
    pub fn buffered_pair_confirms(&self) -> u64 {
        self.buffered_pair_confirms.load(Ordering::SeqCst)
    }

    /// `"127.0.0.1:<port>"`.
    pub fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], self.port))
    }

    pub fn call(&self, cmd: EngineCommand) -> Result<Reply, EngineError> {
        self.handle.call(cmd)
    }

    /// `call` yang harus berhasil.
    pub fn call_ok(&self, cmd: EngineCommand) -> Reply {
        let desc = format!("{cmd:?}");
        self.handle
            .call(cmd)
            .unwrap_or_else(|e| panic!("{}: {desc} gagal: {e}", self.name))
    }

    /// Majukan jam manual (panik bila peer memakai jam nyata).
    pub fn advance(&self, by: Duration) {
        self.clock
            .as_ref()
            .unwrap_or_else(|| panic!("{}: bukan peer jam manual", self.name))
            .advance(by);
    }

    /// Menerima satu event (atau diam sebentar); `false` bila tidak ada.
    fn pump_once(inbox: &mut Inbox, wait: Duration) -> bool {
        match inbox.rx.recv_timeout(wait) {
            Ok(ev) => {
                inbox.absorb(ev);
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => {
                inbox.closed = true;
                false
            }
        }
    }

    /// Diam di loop tunggu: lepas penahan snapshot/backoff pada jam manual.
    fn idle(&self) {
        if let Some(c) = &self.clock {
            c.advance(IDLE_NUDGE);
        }
    }

    /// Event pertama (urutan masuk) yang dipetakan `pred` ke `Some`; event itu
    /// dikonsumsi, yang lain tetap antre. `None` bila tenggat lewat atau engine berhenti.
    /// `State` tidak ada di antrean: pakai `wait_state`.
    pub fn wait_event<T>(
        &self,
        mut pred: impl FnMut(&EngineEvent) -> Option<T>,
        timeout: Duration,
    ) -> Option<T> {
        let deadline = Instant::now() + timeout;
        let mut inbox = lock(&self.inbox);
        loop {
            let hit = inbox
                .backlog
                .iter()
                .enumerate()
                .find_map(|(i, e)| pred(e).map(|t| (i, t)));
            if let Some((i, t)) = hit {
                inbox.backlog.remove(i);
                return Some(t);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if inbox.closed || left.is_zero() {
                return None;
            }
            if !Self::pump_once(&mut inbox, left.min(IDLE_NUDGE)) && !inbox.closed {
                self.idle();
            }
        }
    }

    pub fn expect_event<T>(&self, what: &str, pred: impl FnMut(&EngineEvent) -> Option<T>) -> T {
        self.wait_event(pred, WAIT)
            .unwrap_or_else(|| panic!("{}: event tidak datang dalam {WAIT:?}: {what}", self.name))
    }

    /// `AppState` terbaru yang memenuhi `pred` (yang sudah diterima dicek lebih dulu).
    pub fn wait_state(
        &self,
        mut pred: impl FnMut(&AppState) -> bool,
        timeout: Duration,
    ) -> Option<AppState> {
        let deadline = Instant::now() + timeout;
        let mut inbox = lock(&self.inbox);
        loop {
            if let Some(s) = inbox.state.as_ref().filter(|s| pred(s)) {
                return Some(s.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if inbox.closed || left.is_zero() {
                return None;
            }
            if !Self::pump_once(&mut inbox, left.min(IDLE_NUDGE)) && !inbox.closed {
                self.idle();
            }
        }
    }

    pub fn expect_state(&self, what: &str, pred: impl FnMut(&AppState) -> bool) -> AppState {
        self.wait_state(pred, WAIT).unwrap_or_else(|| {
            panic!(
                "{}: state tidak memenuhi syarat dalam {WAIT:?}: {what}; terakhir: {:#?}",
                self.name,
                self.state()
            )
        })
    }

    /// `AppState` terbaru yang sudah diterima (tanpa menunggu).
    pub fn state(&self) -> AppState {
        let mut inbox = lock(&self.inbox);
        while Self::pump_once(&mut inbox, Duration::ZERO) {}
        inbox.state.clone().expect("State pertama selalu ada")
    }

    /// Tampilan berbagi terakhir (`transfers`, `clipboard`) dari `State` parsial kait
    /// atau `State` engine penuh; lihat [`SharingView`].
    pub fn sharing_view(&self) -> SharingView {
        let mut inbox = lock(&self.inbox);
        while Self::pump_once(&mut inbox, Duration::ZERO) {}
        inbox.sharing.clone()
    }

    /// Tampilan berbagi terbaru yang memenuhi `pred`.
    pub fn wait_sharing(
        &self,
        mut pred: impl FnMut(&SharingView) -> bool,
        timeout: Duration,
    ) -> Option<SharingView> {
        let deadline = Instant::now() + timeout;
        let mut inbox = lock(&self.inbox);
        loop {
            if pred(&inbox.sharing) {
                return Some(inbox.sharing.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if inbox.closed || left.is_zero() {
                return None;
            }
            if !Self::pump_once(&mut inbox, left.min(IDLE_NUDGE)) && !inbox.closed {
                self.idle();
            }
        }
    }

    pub fn expect_sharing(
        &self,
        what: &str,
        pred: impl FnMut(&SharingView) -> bool,
    ) -> SharingView {
        self.wait_sharing(pred, WAIT).unwrap_or_else(|| {
            panic!(
                "{}: tampilan berbagi tidak memenuhi syarat dalam {WAIT:?}: {what}; terakhir: {:#?}",
                self.name,
                self.sharing_view()
            )
        })
    }

    /// Riwayat tampilan transfer `offer` (satu entri per perubahan), terlama dulu.
    pub fn transfer_history(&self, offer: crate::proto::OfferId) -> Vec<TransferView> {
        let mut inbox = lock(&self.inbox);
        while Self::pump_once(&mut inbox, Duration::ZERO) {}
        inbox
            .history
            .iter()
            .filter(|t| t.offer == offer)
            .cloned()
            .collect()
    }

    /// Semua tampilan transfer yang pernah terlihat (semua tawaran), terlama dulu.
    pub fn all_transfer_history(&self) -> Vec<TransferView> {
        let mut inbox = lock(&self.inbox);
        while Self::pump_once(&mut inbox, Duration::ZERO) {}
        inbox.history.clone()
    }

    /// Event non-State yang sudah menunggu (tanpa menunggu); dikonsumsi.
    pub fn take_events(&self) -> Vec<EngineEvent> {
        let mut inbox = lock(&self.inbox);
        while Self::pump_once(&mut inbox, Duration::ZERO) {}
        inbox.backlog.drain(..).collect()
    }

    pub fn peer_view(&self, id: DeviceId) -> Option<PeerView> {
        self.state().peers.into_iter().find(|p| p.id == id)
    }

    /// Tunggu `other` tampil di `peers` dengan `online == true`.
    pub fn wait_online(&self, other: &TestPeer) -> AppState {
        self.expect_state(&format!("{} online", other.name), |s| {
            s.peers.iter().any(|p| p.id == other.id && p.online)
        })
    }

    /// Hentikan engine dan tunggu kanal event tertutup (port dilepas).
    pub fn shutdown(&self) {
        let _ = self.handle.call_timeout(EngineCommand::Shutdown, WAIT);
        let deadline = Instant::now() + WAIT;
        let mut inbox = lock(&self.inbox);
        while !inbox.closed && Instant::now() < deadline {
            Self::pump_once(&mut inbox, Duration::from_millis(50));
        }
    }
}

impl Drop for TestPeer {
    fn drop(&mut self) {
        let _ = self
            .handle
            .call_timeout(EngineCommand::Shutdown, Duration::from_secs(2));
    }
}

/// Alur pairing penuh lewat BLE (`Endpoint::Ble(ble_id)`): kode SAS sama, kedua sisi
/// menerima, kedua hasil `ok`. `host_controller`/`guest_controller` = `make_controller`
/// di dialog masing-masing sisi.
pub fn pair_ble(
    host: &TestPeer,
    guest: &TestPeer,
    ble_id: &str,
    host_perms: Perms,
    guest_perms: Perms,
    host_controller: bool,
    guest_controller: bool,
) -> PairingAttempt {
    let at = start_pairing_endpoint(host, guest, Endpoint::Ble(ble_id.to_string()));
    assert_eq!(
        at.host_code, at.guest_code,
        "kode SAS kedua sisi harus sama"
    );
    confirm(host, at.host_attempt, true, host_perms, host_controller);
    confirm(guest, at.guest_attempt, true, guest_perms, guest_controller);
    for (p, a) in [(host, at.host_attempt), (guest, at.guest_attempt)] {
        let (ok, why) = pairing_result(p, a);
        assert!(ok, "{}: pairing BLE harus sukses (why={why:?})", p.name);
    }
    at
}

/// `BrowseBle(true)` di `peer`, lalu tunggu kandidat BLE bernama `name` dan kembalikan
/// `ble_id`-nya (untuk `Endpoint::Ble` / `PairOpts::via_ble`).
pub fn ble_candidate_id(peer: &TestPeer, name: &str) -> String {
    peer.call_ok(EngineCommand::BrowseBle(true));
    let st = peer.expect_state(&format!("kandidat BLE {name}"), |s| {
        s.candidates
            .iter()
            .any(|c| c.source == crate::engine::api::CandidateSource::Ble && c.name == name)
    });
    st.candidates
        .iter()
        .find(|c| c.source == crate::engine::api::CandidateSource::Ble && c.name == name)
        .and_then(|c| c.ble_id.clone())
        .expect("kandidat BLE membawa ble_id")
}

/// Kedua sisi saling online (sesi kendali terbuka).
pub fn wait_session(a: &TestPeer, b: &TestPeer) {
    a.wait_online(b);
    b.wait_online(a);
}

/// Disconnect two paired controllers and hold both reconnects at ClientHello.
/// Each relay sits in front of the peer with the same suffix. Return the
/// accepted counts before dialing so the caller can also detect redials.
pub fn hold_crossed_dials(
    a: &TestPeer,
    b: &TestPeer,
    relay_a: &TcpRelay,
    relay_b: &TcpRelay,
) -> (u64, u64) {
    wait_session(a, b);
    // Disable retries on both sides before either one can observe a disconnect.
    for (local, remote) in [(a, b), (b, a)] {
        local.call_ok(EngineCommand::SetPeerOptions {
            peer: remote.id,
            auto_connect: false,
            swap_ctrl_cmd: false,
        });
    }
    for (local, remote) in [(a, b), (b, a)] {
        local.call_ok(EngineCommand::Disconnect { peer: remote.id });
        local.expect_state("previous session closed before crossed dials", |s| {
            s.peers
                .iter()
                .any(|p| p.id == remote.id && !p.online && !p.options.auto_connect)
        });
    }
    assert!(poll_until(WAIT, || {
        relay_a.open_connections() + relay_b.open_connections() == 0
    }));

    // Count a connection only after the forwarding threads are alive.
    relay_a.freeze(Dir::ToTarget);
    relay_b.freeze(Dir::ToTarget);
    let (accepted_a, accepted_b) = (relay_a.accepted(), relay_b.accepted());
    a.call_ok(EngineCommand::SetController(true));
    b.call_ok(EngineCommand::SetController(true));
    a.call_ok(EngineCommand::Connect { peer: b.id });
    b.call_ok(EngineCommand::Connect { peer: a.id });
    assert!(poll_until(WAIT, || {
        relay_a.accepted() > accepted_a
            && relay_b.accepted() > accepted_b
            && relay_a.open_connections() == 1
            && relay_b.open_connections() == 1
    }));
    (accepted_a, accepted_b)
}

// ------------------------------------------------------------------ pairing

/// Hasil `start_pairing`: kedua sisi sudah menampilkan prompt.
#[derive(Clone, Debug)]
pub struct PairingAttempt {
    pub host_attempt: u64,
    pub guest_attempt: u64,
    pub host_code: String,
    pub guest_code: String,
    /// Sidik jari lawan seperti yang ditampilkan dialog masing-masing sisi.
    pub host_sees_fingerprint: String,
    pub guest_sees_fingerprint: String,
}

/// `host.OpenPairing`, `guest.PairWith(endpoint)` (bawaan alamat host), lalu tunggu
/// `PairingPrompt` di kedua sisi.
pub fn start_pairing(
    host: &TestPeer,
    guest: &TestPeer,
    endpoint: Option<String>,
) -> PairingAttempt {
    start_pairing_endpoint(
        host,
        guest,
        Endpoint::Ip(endpoint.unwrap_or_else(|| host.addr())),
    )
}

/// Seperti [`start_pairing`] dengan `Endpoint` apa pun (mis. `Endpoint::Ble(id)`).
pub fn start_pairing_endpoint(
    host: &TestPeer,
    guest: &TestPeer,
    endpoint: Endpoint,
) -> PairingAttempt {
    host.call_ok(EngineCommand::OpenPairing);
    let guest_attempt = match guest.call_ok(EngineCommand::PairWith { endpoint }) {
        Reply::Attempt { attempt } => attempt,
        other => panic!("PairWith membalas {other:?}"),
    };
    let (host_attempt, host_code, host_fp) = host.expect_event("PairingPrompt host", |e| match e {
        EngineEvent::PairingPrompt {
            attempt,
            code,
            fingerprint,
            ..
        } => Some((*attempt, code.clone(), fingerprint.clone())),
        _ => None,
    });
    let (guest_code, guest_fp) = guest.expect_event("PairingPrompt guest", |e| match e {
        EngineEvent::PairingPrompt {
            attempt,
            code,
            fingerprint,
            ..
        } if *attempt == guest_attempt => Some((code.clone(), fingerprint.clone())),
        _ => None,
    });
    PairingAttempt {
        host_attempt,
        guest_attempt,
        host_code,
        guest_code,
        host_sees_fingerprint: host_fp,
        guest_sees_fingerprint: guest_fp,
    }
}

pub fn confirm(peer: &TestPeer, attempt: u64, accept: bool, perms: Perms, make_controller: bool) {
    peer.call_ok(EngineCommand::ConfirmPairing {
        attempt,
        accept,
        perms,
        make_controller,
        request: None,
    });
}

/// `(ok, why)` dari `PairingResult` percobaan `attempt` di `peer`.
pub fn pairing_result(peer: &TestPeer, attempt: u64) -> (bool, Option<String>) {
    peer.expect_event("PairingResult", |e| match e {
        EngineEvent::PairingResult {
            attempt: a,
            ok,
            why,
            ..
        } if *a == attempt => Some((*ok, why.clone())),
        _ => None,
    })
}

/// Opsi `pair_with`.
#[derive(Clone, Debug, Default)]
pub struct PairOpts {
    /// Alamat yang dipakai guest (bawaan: alamat host); mis. `TcpRelay::endpoint`.
    pub via: Option<String>,
    /// Izin yang host berikan kepada guest.
    pub host_perms: Perms,
    /// Izin yang guest berikan kepada host.
    pub guest_perms: Perms,
    pub make_controller: bool,
}

/// Alur penuh: prompt, kode sama, kedua sisi menerima, kedua hasil `ok`.
pub fn pair_with(host: &TestPeer, guest: &TestPeer, opts: PairOpts) -> PairingAttempt {
    let at = start_pairing(host, guest, opts.via);
    assert_eq!(
        at.host_code, at.guest_code,
        "kode SAS kedua sisi harus sama"
    );
    confirm(host, at.host_attempt, true, opts.host_perms, false);
    confirm(
        guest,
        at.guest_attempt,
        true,
        opts.guest_perms,
        opts.make_controller,
    );
    for (p, a) in [(host, at.host_attempt), (guest, at.guest_attempt)] {
        let (ok, why) = pairing_result(p, a);
        assert!(ok, "{}: pairing harus sukses (why={why:?})", p.name);
    }
    at
}

/// `pair_with` ringkas: `host_perms` = izin host untuk guest; guest memberi izin kosong.
pub fn pair(
    host: &TestPeer,
    guest: &TestPeer,
    host_perms: Perms,
    make_controller: bool,
) -> PairingAttempt {
    pair_with(
        host,
        guest,
        PairOpts {
            host_perms,
            make_controller,
            ..PairOpts::default()
        },
    )
}

// ------------------------------------------------------------------ satu pengendali, N tujuan

/// 1 pengendali + N tujuan; tiap tujuan dipasangkan lewat `TcpRelay` (pengendali
/// mendial penerus) dan sesinya sudah terbuka saat `new` kembali.
pub struct Fleet {
    pub controller: TestPeer,
    pub targets: Vec<TestPeer>,
    pub relays: Vec<TcpRelay>,
}

impl Fleet {
    /// `grants` = izin tiap tujuan untuk pengendali.
    pub fn new(n: usize, grants: Perms) -> Fleet {
        Self::with_target_opts(n, grants, |o| o)
    }

    /// Seperti `new`, dengan `tweak` atas `PeerOpts` tiap tujuan (mis. `takeover_pause`).
    pub fn with_target_opts(
        n: usize,
        grants: Perms,
        tweak: impl Fn(PeerOpts) -> PeerOpts,
    ) -> Fleet {
        let controller = TestPeer::start(PeerOpts::new("pengendali"));
        let mut targets = Vec::new();
        let mut relays = Vec::new();
        for i in 0..n {
            let t = TestPeer::start(tweak(PeerOpts::new(&format!("tujuan-{i}"))));
            let r = TcpRelay::in_front_of(&t);
            pair_with(
                &t,
                &controller,
                PairOpts {
                    via: Some(r.endpoint()),
                    host_perms: grants,
                    make_controller: true,
                    ..PairOpts::default()
                },
            );
            wait_session(&controller, &t);
            targets.push(t);
            relays.push(r);
        }
        Fleet {
            controller,
            targets,
            relays,
        }
    }

    pub fn id(&self, i: usize) -> DeviceId {
        self.targets[i].id
    }

    /// Tahan satu arah tautan tujuan `i` (koneksi tetap terbuka).
    pub fn freeze(&self, i: usize, dir: Dir) {
        self.relays[i].freeze(dir);
    }

    pub fn thaw(&self, i: usize, dir: Dir) {
        self.relays[i].thaw(dir);
    }

    /// Putus tautan tujuan `i`.
    pub fn cut(&self, i: usize) {
        self.relays[i].cut();
    }
}

/// Salinan identitas (via catatan kredensial) untuk memulai ulang peer yang sama
/// (`PeerOpts::identity`), mis. hub restart dengan kepercayaan dan id yang sama.
pub fn clone_identity(identity: &Identity) -> Identity {
    Identity::from_credential_record(&identity.credential_record()).expect("salinan identitas")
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
    fn tcp_relay_wakes_idle_readers_and_preserves_half_closed_connections() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = TcpRelay::start(target.local_addr().unwrap()).unwrap();
        let connect = || {
            let src = TcpStream::connect(relay.addr()).unwrap();
            let (dst, _) = target.accept().unwrap();
            for socket in [&src, &dst] {
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
            }
            (src, dst)
        };
        let closed = |mut socket: TcpStream| match socket.read(&mut [0]) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
                ) => {}
            result => panic!("relay did not disconnect: {result:?}"),
        };
        // Half-closing one direction still allows the other to deliver its reply.
        let (mut a, mut b) = connect();
        let (mut c, mut d) = connect();
        for (client, server) in [(&mut a, &mut b), (&mut c, &mut d)] {
            client.shutdown(Shutdown::Write).unwrap();
            assert_eq!(server.read(&mut [0]).unwrap(), 0);
            server.write_all(b"ok").unwrap();
            let mut reply = [0; 2];
            client.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"ok");
        }
        assert_eq!(relay.open_connections(), 2);
        relay.cut();
        closed(a);
        closed(c);
        assert!(poll_until(Duration::from_secs(3), || relay
            .open_connections()
            == 0));
        // A new generation works after cut. Dropping the relay must wake
        // readers even if neither endpoint sends another byte.
        let (mut client, mut server) = connect();
        client.write_all(b"x").unwrap();
        let mut data = [0];
        server.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"x");
        drop(relay);
        closed(client);
        closed(server);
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
            files: Default::default(),
            release_at_edge: false,
            awaiting_peer_os: false,
            pending: false,
            added_at: n as u64,
        }
    }

    #[test]
    fn store_load_returns_initial_and_default_is_empty() {
        let init = Persisted {
            peers: vec![peer(1)],
            layout: None,
            layout_profiles: Vec::new(),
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
