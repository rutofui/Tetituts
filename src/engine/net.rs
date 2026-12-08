//! Semua yang bergantung pada rute (WS-30 sub-tugas 2, 3, 4): pendengar dan
//! pekerja jabat tangan, dial, `RouteBook`, penemuan, Tailscale, diagnosis, dan
//! alur pairing ujung ke ujung. `mod.rs` memanggil berkas ini SECARA GENERIK
//! (tanpa mengetahui TCP/IP/BLE) sehingga rute BLE hidup di sini; mod.rs hanya
//! meneruskan `Adapters.ble` (`Net::attach_ble`) dan dua event `BleFound`/`BleStopped`.
//!
//! # Model
//! [`Net`] dan [`PairingFlow`] hidup di thread aktor (dimiliki `Core`) dan
//! hanya dipanggil dari sana; semua metodenya TIDAK memblokir pada jaringan.
//! Pekerjaan jaringan dikerjakan thread yang dimiliki berkas ini:
//!
//! * dua pendengar (IPv4 + IPv6 `IPV6_V6ONLY`, atau IPv4 saja) -> kumpulan
//!   pekerja jabat tangan (maks 8 serentak, tenggat 2 detik absolut, batas laju
//!   per alamat; D-06) -> `accept_any` -> [`NetEvent`];
//! * pekerja dial kendali (satu per percobaan per peer), pekerja dial pairing,
//!   pekerja pairing (I/O diatur aktor, lihat [`PairLink`]), poller LAN,
//!   pekerja Tailscale/diagnosis.
//!
//! Semua thread hanya MENGIRIM [`NetEvent`] ke aktor lewat `EvTx::net`; tidak ada
//! thread yang menyentuh state aktor.
//!
//! # Dial kendali dan pembacaan awal (`unknown_ca`)
//! Di TLS 1.3 penolakan sertifikat kita oleh server baru terlihat pada bacaan
//! pertama setelah jabat tangan. Pekerja dial karena itu, SETELAH
//! `connect_trusted(.., Channel::Control, ..)`, membaca SATU frame (`Hello` lawan,
//! yang dikirim pump penerima segera setelah sesinya mulai) dengan tenggat 2
//! detik. Galat `transport::is_unknown_ca(..)` -> `DialFailed { unknown_ca: true }`
//! (mod.rs menghapus entri `pending`, D-08). Frame yang terbaca didekode
//! (`proto::decode_msg_frame` setelah memeriksa tag `FrameTag::Msg`) dan dikirim
//! sebagai `NetEvent::Dialed.first`; aktor menyuntikkannya ke pump
//! (`PumpParams::preread`). Tidak ada byte yang hilang: `Connection` tidak
//! menyangga di luar `rustls`, dan `into_nonblocking` memindahkan state TLS utuh.
//!
//! # Kelas rute
//! Dial: dari `RouteBook::mark_ok(peer, target)` -> `RouteBook::active/route_class`.
//! Masuk (tanpa `RouteTarget` dial): [`classify_inbound`] menurunkan jenis dari
//! alamat soket lawan (loopback -> `Loopback`; `routes::is_tailscale_addr` ->
//! `Tailscale`; selain itu `Lan`) lalu `routes::route_class`. `MuxConfig::for_route
//! (class)` memilih batas mux sesuai kelas rute.
#![allow(dead_code)] // bidang payload yang hanya dibaca lewat Debug

use super::api::{
    codes, CandidateSource, CandidateView, DataDialer, DiagStep, Endpoint, EngineError,
    PairingClosedReason, PairingView, PeerRoute, TailscaleState, TailscaleView, DEFAULT_PORT,
};
use super::EvTx;
use crate::ble_link::{BleLink, LinkOpts, LinkRole};
use crate::discovery::{DiscoveryChange, LanAdvertisement, LanBrowser, LanCandidates};
use crate::identity::Identity;
use crate::link::ControlBinding;
#[cfg(test)]
use crate::link::MuxConfig;
use crate::netdiag::{self, DiagOptions};
use crate::pair_sas::{
    decode_pair, encode_pair, Abort, OsNonces, PairAbortReason, PairMsg, EXPORTER_PAIR,
};
use crate::pairing::{
    self, CloseReason, InboundId, OutboundPairing, Paired, PairingWindow, WindowState,
};
use crate::ports::{BleCandidate, BleTransport, DuplexIo, MessagePipe};
#[cfg(test)]
use crate::proto::RouteKind;
use crate::proto::{
    self, ByeReason, DeviceId, FrameTag, Limits, Message, OfferId, Perms, RouteClass,
    MAX_PAIR_MSG_BYTES,
};
use crate::routes::{self, RouteBook, RouteSource, RouteTarget};
use crate::tailscale::{self, TailscaleStatus};
use crate::transport::{
    self, accept_any, connect_pairing, connect_trusted, Accepted, Channel, Connection,
    PairAcceptGate, ShutdownHandle,
};
use crate::trust::TrustStore;
use rustls::pki_types::CertificateDer;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ penyetelan

/// Alamat ikat pendengar. Produksi: `Wildcard`. Tes: `Loopback` (127.0.0.1 saja,
/// tanpa dialog firewall dan tanpa IPv6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindMode {
    Wildcard,
    Loopback,
}

/// Backoff dial kendali (5 detik sampai 60 detik). Tes memakai nilai kecil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackoffCfg {
    pub min: Duration,
    pub max: Duration,
}

impl Default for BackoffCfg {
    fn default() -> Self {
        BackoffCfg {
            min: Duration::from_secs(5),
            max: Duration::from_secs(60),
        }
    }
}

/// Penyetelan jaringan engine; `Default` = produksi. Satu-satunya jalan tes
/// menyetel waktu dan alamat (dipasang lewat `EngineEnv::net`).
#[derive(Clone, Debug)]
pub struct NetTuning {
    pub bind: BindMode,
    /// Iklan mDNS (`LanAdvertisement::start_wildcard`). Tes: `false`.
    pub advertise: bool,
    /// Pertahankan pencarian LAN selama runtime desktop aktif.
    pub background_lan: bool,
    /// Tenggat jabat tangan masuk/keluar termasuk pembuka data: 2 detik.
    pub handshake_timeout: Duration,
    /// Jabat tangan masuk serentak: 8.
    pub max_handshakes: usize,
    /// Batas laju per alamat sumber: paling banyak `rate_burst` koneksi per `rate_window`.
    pub rate_burst: u32,
    pub rate_window: Duration,
    pub backoff: BackoffCfg,
    /// Selang `LanBrowser::poll`.
    pub lan_poll: Duration,
    /// Tenggat dialog pairing (SAS) sampai keputusan pengguna (pemanggil
    /// wajib menegakkan; PairingWindow/OutboundPairing tidak bertenggat di fase itu).
    pub pair_dialog_timeout: Duration,
    /// Tenggat `Confirm`/`ConfirmAck` setelah keputusan lokal.
    pub pair_confirm_timeout: Duration,
    /// Tenggat jabat tangan TLS (dan pembuka data) di atas pipa BLE: rute
    /// lambat, jadi jauh lebih longgar daripada `handshake_timeout` (D-06 berlaku untuk IP).
    pub ble_handshake_timeout: Duration,
    /// Probe Tailscale otomatis: saat start lalu tiap selang ini (backoff bila
    /// Tailscale tidak berjalan). `None` = hanya atas permintaan (`ProbeTailscale`). Tes: `None`.
    pub tailscale_auto: Option<Duration>,
    /// Jalur CLI `tailscale` pengganti (tes: skrip tiruan); `None` = cari di PATH/lokasi baku.
    pub tailscale_cli: Option<std::path::PathBuf>,
}

impl Default for NetTuning {
    fn default() -> Self {
        NetTuning {
            bind: BindMode::Wildcard,
            advertise: true,
            background_lan: false,
            handshake_timeout: Duration::from_secs(2),
            max_handshakes: 8,
            rate_burst: 16,
            rate_window: Duration::from_secs(10),
            backoff: BackoffCfg::default(),
            lan_poll: Duration::from_millis(250),
            pair_dialog_timeout: Duration::from_secs(120),
            pair_confirm_timeout: Duration::from_secs(30),
            ble_handshake_timeout: Duration::from_secs(20),
            tailscale_auto: Some(Duration::from_secs(60)),
            tailscale_cli: None,
        }
    }
}

/// Bahan `Net::new`.
pub(crate) struct NetInit {
    pub identity: Arc<Identity>,
    /// Store hidup bersama transport (pencabutan berlaku seketika).
    pub trust: TrustStore,
    pub gate: PairAcceptGate,
    /// Nama iklan mDNS (nama perangkat + akhiran profil).
    pub advert_name: String,
    /// 8 hex pertama fingerprint sendiri (`discovery::id8_of`).
    pub own_id8: String,
    pub tuning: NetTuning,
    pub ev: EvTx,
}

// ------------------------------------------------------------------ galat dial

/// Galat satu percobaan dial yang sudah dinormalkan untuk aktor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DialError {
    pub kind: io::ErrorKind,
    /// Lawan menolak sertifikat kita dengan alert `unknown_ca` (`transport::is_unknown_ca`).
    pub unknown_ca: bool,
    /// Lawan menjawab `Bye { Duplicate }` sebagai pesan pertama (bukan galat: koneksi lain menang).
    pub duplicate: bool,
    /// Teks pendek untuk `PeerView.last_error` (tanpa data pribadi).
    pub detail: String,
}

// ------------------------------------------------------------------ event ke aktor

/// Id link pairing (monoton per `Net`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PairLinkId(pub u64);

/// Perintah aktor -> pekerja pairing. Pekerja DUNGU: tidak tahu protokol, hanya
/// mengerjakan I/O blocking yang diperintahkan (lihat [`PairLink`]).
#[derive(Debug)]
pub(crate) enum PairCmd {
    /// Tulis satu frame `pair/1` per pesan, berurutan (`pair_sas::encode_pair` ->
    /// `Connection::write_frame`). Galat tulis -> `PairIo::Failed`.
    Send(Vec<PairMsg>),
    /// Baca SATU frame dengan tenggat ini (`Connection::set_io_timeout` lalu
    /// `read_frame`), tolak frame > `MAX_PAIR_MSG_BYTES` SEBELUM menyangga,
    /// `decode_pair`. Hasil: `PairIo::Msg` atau `PairIo::Failed`.
    Read(Duration),
    /// Amati koneksi selama dialog SAS terbuka (K30-P10) lewat
    /// `Connection::poll_frame` tanpa membuang byte. `Abort` lawan atau galat/EOF
    /// dilaporkan segera (`Msg`/`Failed`); frame lain DITAHAN di pekerja dan
    /// diserahkan berurutan oleh `Read` berikutnya (keputusan lokal); amatan
    /// berlanjut (EOF/galat tetap dilaporkan) sampai `Read` atau `Abort`.
    /// `Send`/`Close` tetap dilayani selama mengamati.
    Watch,
    /// Tutup (`Connection` di-drop) lalu thread berhenti. Tanpa balasan.
    Close,
}

/// Hasil I/O pekerja pairing.
#[derive(Debug)]
pub(crate) enum PairIo {
    Msg(PairMsg),
    /// Baca/tulis/dekode gagal atau tenggat habis (koneksi sudah ditutup pekerja).
    Failed(io::ErrorKind),
    /// Lawan menolak sertifikat kita dengan alert `unknown_ca`: di `pair/1` artinya
    /// jendela pemasangan lawan tertutup. Hanya memengaruhi pesan ke pengguna.
    TargetClosed,
}

/// Pegangan aktor ke satu pekerja pairing.
pub(crate) struct PairLink {
    pub id: PairLinkId,
    tx: Sender<PairCmd>,
    /// Diset `close()` sebelum pemutusan keras; pekerja tidak melapor setelahnya.
    closed: Arc<AtomicBool>,
    /// Memutus soket dari thread aktor (membangunkan bacaan yang sedang menunggu).
    shutdown: Option<ShutdownHandle>,
}

impl std::fmt::Debug for PairLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairLink")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl PairLink {
    pub fn send(&self, msgs: Vec<PairMsg>) -> bool {
        self.tx.send(PairCmd::Send(msgs)).is_ok()
    }
    pub fn read(&self, timeout: Duration) -> bool {
        self.tx.send(PairCmd::Read(timeout)).is_ok()
    }
    /// Mulai mengamati koneksi sampai `read` berikutnya (dialog SAS terbuka).
    pub fn watch(&self) -> bool {
        self.tx.send(PairCmd::Watch).is_ok()
    }
    /// Tutup SEKARANG: bacaan yang menunggu dibangunkan, kiriman yang belum
    /// terkirim dibuang (K30-20: engine menutup koneksi pairing sendiri).
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.tx.send(PairCmd::Close);
        if let Some(handle) = &self.shutdown {
            let _ = handle.shutdown();
        }
    }
    /// Tutup anggun: pekerja menuntaskan `Send` yang sudah antre lalu menutup.
    fn finish(&self) {
        let _ = self.tx.send(PairCmd::Close);
    }
}

/// Event pairing dari pekerja (dibungkus `NetEvent::Pair`).
pub(crate) enum PairNetEvent {
    /// Koneksi `pair/1` MASUK selesai jabat tangan (`Accepted::Pairing`), `E` sudah
    /// dihitung (`Connection::exporter(EXPORTER_PAIR, b"")`), pekerja menunggu perintah.
    Inbound {
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        remote: SocketAddr,
    },
    /// Koneksi `pair/1` KELUAR (`PairWith`) siap.
    Outbound {
        attempt: u64,
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        /// Alamat yang berhasil di-dial (bentuk kanonis `RouteTarget`), untuk `PeerRecord.addresses`.
        target: Option<RouteTarget>,
    },
    OutboundFailed {
        attempt: u64,
        error: DialError,
    },
    Io {
        link: PairLinkId,
        io: PairIo,
    },
}

/// Semua event jaringan ke aktor (`Ev::Net`). Tanpa `Debug` (memuat `Connection`).
pub(crate) enum NetEvent {
    /// Hasil `Net::set_listening`/pengikatan ulang di thread pendengar (bila terjadi).
    ListenFailed {
        error: io::ErrorKind,
        detail: String,
    },
    /// Koneksi kendali MASUK dari peer tepercaya (`Accepted::Trusted`, kanal Control).
    /// Belum non-blocking; aktor memutuskan duplikat lalu `into_nonblocking` + `Mux::spawn`.
    Incoming {
        conn: Connection,
        peer: DeviceId,
        remote: SocketAddr,
    },
    /// Dial kendali berhasil (jabat tangan + pembacaan awal sukses).
    Dialed {
        peer: DeviceId,
        target: RouteTarget,
        conn: Connection,
        /// Pesan pertama lawan (`Hello`, atau `Bye` bila ditolak) yang sudah terbaca.
        first: Message,
        remote: Option<SocketAddr>,
    },
    /// Semua alamat gagal. `errors` urut sesuai urutan coba.
    DialFailed {
        peer: DeviceId,
        errors: Vec<(RouteTarget, DialError)>,
    },
    /// Koneksi data MASUK: jabat tangan selesai dan pembuka `offer` sudah dibaca
    /// (masih dalam anggaran 2 detik); BELUM terikat.
    DataConn {
        peer: DeviceId,
        offer: OfferId,
        conn: Connection,
    },
    Pair(PairNetEvent),
    /// Perubahan iklan LAN (`LanBrowser::poll`).
    Lan(DiscoveryChange),
    LanStopped(io::ErrorKind),
    Tailscale(TailscaleStatus),
    Diagnosis {
        endpoint: String,
        steps: Vec<DiagStep>,
    },
    /// Alamat lokal (hasil pekerja `local_addresses`).
    LocalAddresses(Vec<String>),
    /// Kandidat BLE terlihat (`BrowseBle`, WS-74); mod.rs -> `Net::apply_ble_found`.
    BleFound(BleCandidate),
    /// Browse/iklan BLE berhenti atau gagal; mod.rs -> `Net::apply_ble_stopped`.
    BleStopped(io::ErrorKind),
}

// ------------------------------------------------------------------ backoff (murni)

/// Backoff dial per peer: berlipat ganda dari `min` sampai `max`; `reset` saat
/// sambung berhasil. Tidak memakai jam sendiri.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Backoff {
    cfg: BackoffCfg,
    failures: u32,
    next_at: Option<Instant>,
}

impl Backoff {
    pub fn new(cfg: BackoffCfg) -> Self {
        Backoff {
            cfg,
            failures: 0,
            next_at: None,
        }
    }

    /// Catat kegagalan; kembalikan waktu coba berikutnya
    /// (`now + min(max, min * 2^(failures-1))`).
    pub fn on_failure(&mut self, now: Instant) -> Instant {
        self.failures = self.failures.saturating_add(1);
        let shift = (self.failures - 1).min(16);
        let wait = self
            .cfg
            .min
            .checked_mul(1u32 << shift)
            .unwrap_or(self.cfg.max)
            .min(self.cfg.max);
        let at = now + wait;
        self.next_at = Some(at);
        at
    }

    /// Sambung berhasil atau perintah `Connect` eksplisit: coba segera lagi bila putus.
    pub fn reset(&mut self) {
        self.failures = 0;
        self.next_at = None;
    }

    #[cfg(test)]
    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn next_at(&self) -> Option<Instant> {
        self.next_at
    }

    /// `true` bila boleh dial sekarang.
    pub fn due(&self, now: Instant) -> bool {
        self.next_at.is_none_or(|t| now >= t)
    }
}

// ------------------------------------------------------------------ rute masuk (murni)

/// Jenis dan kelas rute untuk koneksi MASUK menurut alamat soket lawan.
#[cfg(test)]
pub(crate) fn classify_inbound(remote: SocketAddr) -> PeerRoute {
    let kind = if remote.ip().is_loopback() {
        RouteKind::Loopback
    } else if routes::is_tailscale_addr(remote.ip()) {
        RouteKind::Tailscale
    } else {
        RouteKind::Lan
    };
    PeerRoute {
        kind,
        class: routes::route_class(kind, None),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TailscaleBind {
    Ip(IpAddr),
    Dns(String),
}

impl TailscaleBind {
    fn matches_node(&self, node: &tailscale::TsNode) -> bool {
        match self {
            TailscaleBind::Ip(ip) => node.ips.contains(ip),
            TailscaleBind::Dns(dns) => !node.dns_name.is_empty() && node.dns_name == *dns,
        }
    }

    fn as_candidate_addr(&self) -> String {
        match self {
            TailscaleBind::Ip(ip) => ip.to_string(),
            TailscaleBind::Dns(dns) => dns.clone(),
        }
    }
}

// ------------------------------------------------------------------ pembantu jaringan

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// Kode galat tambahan (tidak ada di `api::codes`): pairing keluar kedua.
pub(crate) const ERR_BUSY: &str = "sibuk";
/// Kode galat WS-53: alamat Manual ke-9 untuk peer yang sudah punya 8. `mod.rs`
/// memetakannya ke `EngineError { code: "alamat_manual_penuh" }`.
pub(crate) const ERR_MANUAL_FULL: &str = super::api::codes::MANUAL_FULL;

/// Pemeriksa jabat tangan masuk: poll soket pendengar tiap ini.
/// ponytail: poll 20 ms (bukan mio/Waker); naikkan ke mio bila bangun-bangun idle terukur boros.
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// Galat accept beruntun sebelum pendengar menyerah dan melapor `ListenFailed`.
const ACCEPT_MAX_ERRORS: u32 = 50;
/// Jumlah alamat hasil resolusi yang dicoba per target.
const MAX_ADDRS_PER_TARGET: usize = 4;
/// Batas tabel batas-laju (alamat sumber berbeda); penuh = tolak koneksi baru.
const LIMITER_CAP: usize = 4096;
/// Anggaran total satu dial pairing (resolusi + sambung + jabat tangan) di sisi aktor.
const PAIR_DIAL_BUDGET: Duration = Duration::from_secs(20);
/// Waktu menguras bacaan setelah `Bye` penolakan sebelum soket ditutup.
const REJECT_DRAIN: Duration = Duration::from_millis(300);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn io_of(e: BoxErr) -> io::Error {
    match e.downcast::<io::Error>() {
        Ok(e) => *e,
        Err(e) => io::Error::other(e),
    }
}

fn dial_error_io(e: &io::Error) -> DialError {
    DialError {
        kind: e.kind(),
        unknown_ca: transport::is_unknown_ca(e),
        duplicate: false,
        detail: e.kind().to_string(),
    }
}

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

fn resolve(target: &RouteTarget) -> io::Result<Vec<SocketAddr>> {
    match target {
        RouteTarget::Ip(addr) => Ok(vec![*addr]),
        RouteTarget::Host { host, port } => {
            let addrs: Vec<SocketAddr> = (host.as_str(), *port)
                .to_socket_addrs()?
                .take(MAX_ADDRS_PER_TARGET)
                .collect();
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
    let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
    for addr in resolve(target)? {
        // Tes saja: alamat tailnet 100.x tidak dapat diikat di loopback; dialihkan ke
        // pendengar lokal (verifikasi sertifikat tetap berjalan seperti biasa).
        #[cfg(test)]
        let addr = test_remap::get(addr);
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok((stream, addr));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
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

fn msg_frame(msg: &Message) -> io::Result<Vec<u8>> {
    let body = proto::encode_msg_frame(msg)?;
    let mut payload = Vec::with_capacity(1 + body.len());
    payload.push(FrameTag::Msg.as_u8());
    payload.extend_from_slice(&body);
    Ok(payload)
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

fn spawn_named(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
    thread::Builder::new().name(name.to_owned()).spawn(f)
}

fn fp_hex(fp: &[u8; 32]) -> String {
    fp.iter().map(|b| format!("{b:02x}")).collect()
}

/// `last:<kanonis>` (bentuk ingatan `RouteBook::persisted_addresses`).
fn is_remembered(address: &str) -> bool {
    address
        .strip_prefix(routes::REMEMBERED_PREFIX)
        .is_some_and(|rest| rest.parse::<RouteTarget>().is_ok())
}

// ---- batas laju dan kuota jabat tangan (murni)

/// Batas laju per alamat sumber: paling banyak `burst` koneksi per `window`
/// (jendela tetap). Tabel dibatasi [`LIMITER_CAP`].
/// ponytail: kunci per alamat penuh (IPv6 /64 tak digabung); gabungkan per /64 bila terbukti perlu.
struct RateLimiter {
    burst: u32,
    window: Duration,
    seen: HashMap<IpAddr, (Instant, u32)>,
}

impl RateLimiter {
    fn new(burst: u32, window: Duration) -> Self {
        RateLimiter {
            burst,
            window,
            seen: HashMap::new(),
        }
    }

    fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let ip = ip.to_canonical();
        if self.seen.len() >= LIMITER_CAP && !self.seen.contains_key(&ip) {
            let window = self.window;
            self.seen
                .retain(|_, (start, _)| now.saturating_duration_since(*start) < window);
            if self.seen.len() >= LIMITER_CAP {
                return false;
            }
        }
        let entry = self.seen.entry(ip).or_insert((now, 0));
        if now.saturating_duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        if entry.1 >= self.burst {
            return false;
        }
        entry.1 += 1;
        true
    }
}

/// Kuota jabat tangan serentak (8).
#[derive(Clone)]
struct Slots {
    used: Arc<AtomicUsize>,
    max: usize,
}

struct SlotGuard(Arc<AtomicUsize>);

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Slots {
    fn new(max: usize) -> Self {
        Slots {
            used: Arc::new(AtomicUsize::new(0)),
            max,
        }
    }

    fn try_acquire(&self) -> Option<SlotGuard> {
        self.used
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < self.max).then_some(n + 1)
            })
            .ok()
            .map(|_| SlotGuard(self.used.clone()))
    }
}

// ---- pendengar

fn bind_one(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        // Satu soket per keluarga; tanpa ini soket v6 menelan lalu lintas v4.
        socket.set_only_v6(true)?;
    }
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// IPv4 wajib; IPv6 (`IPV6_V6ONLY`, port yang sama) dicoba dan dilewati bila tak ada.
fn bind_on(v4: Ipv4Addr, v6: Option<Ipv6Addr>, port: u16) -> io::Result<(Vec<TcpListener>, u16)> {
    let first = bind_one(SocketAddr::new(v4.into(), port))?;
    let bound = first.local_addr()?.port();
    let mut listeners = vec![first];
    if let Some(v6) = v6 {
        if let Ok(second) = bind_one(SocketAddr::new(v6.into(), bound)) {
            listeners.push(second);
        }
    }
    Ok((listeners, bound))
}

fn bind_listeners(mode: BindMode, port: u16) -> io::Result<(Vec<TcpListener>, u16)> {
    match mode {
        BindMode::Wildcard => bind_on(Ipv4Addr::UNSPECIFIED, Some(Ipv6Addr::UNSPECIFIED), port),
        BindMode::Loopback => bind_on(Ipv4Addr::LOCALHOST, None, port),
    }
}

/// Bahan pekerja jabat tangan (satu per sesi `set_listening(true)`).
struct ListenCx {
    identity: Arc<Identity>,
    trust: TrustStore,
    gate: PairAcceptGate,
    ev: EvTx,
    timeout: Duration,
    limiter: Arc<Mutex<RateLimiter>>,
    slots: Slots,
    stop: AtomicBool,
    link_ids: Arc<AtomicU64>,
    /// Tenggat jabat tangan BLE (`NetTuning::ble_handshake_timeout`).
    ble_timeout: Duration,
}

fn accept_loop(listener: TcpListener, cx: Arc<ListenCx>) {
    let mut errors = 0u32;
    while !cx.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((socket, remote)) => {
                errors = 0;
                admit(socket, remote, &cx);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                errors += 1;
                if errors >= ACCEPT_MAX_ERRORS {
                    cx.ev.net(NetEvent::ListenFailed {
                        error: e.kind(),
                        detail: e.kind().to_string(),
                    });
                    return;
                }
                thread::sleep(ACCEPT_POLL * 5);
            }
        }
    }
}

/// Batas laju per alamat, lalu kuota 8 serentak; selebihnya dijatuhkan sebelum
/// jabat tangan (tanpa membuat thread).
fn admit(socket: TcpStream, remote: SocketAddr, cx: &Arc<ListenCx>) {
    if !lock(&cx.limiter).allow(remote.ip(), Instant::now()) {
        return;
    }
    let Some(slot) = cx.slots.try_acquire() else {
        return;
    };
    // Soket hasil accept dapat mewarisi mode non-blocking (BSD/macOS).
    if socket.set_nonblocking(false).is_err() {
        return;
    }
    let _ = socket.set_nodelay(true);
    let cx = cx.clone();
    let _ = spawn_named("tetituts-handshake", move || {
        let _slot = slot;
        serve(socket, remote, &cx);
    });
}

fn serve(socket: TcpStream, remote: SocketAddr, cx: &ListenCx) {
    // Tenggat absolut 2 detik dimulai di sini dan, untuk kanal data, mencakup pembuka.
    let accepted = accept_any(socket, &cx.identity, &cx.trust, &cx.gate, cx.timeout);
    if cx.stop.load(Ordering::Relaxed) {
        return;
    }
    match accepted {
        Ok(Accepted::Trusted { conn, peer }) => serve_trusted(conn, peer, remote, cx),
        Ok(Accepted::Pairing { conn, peer_cert }) => {
            let Ok(exporter) = conn.exporter(EXPORTER_PAIR, b"") else {
                return;
            };
            if let Ok(link) = spawn_pair_worker(conn, &cx.link_ids, cx.ev.clone()) {
                cx.ev.net(NetEvent::Pair(PairNetEvent::Inbound {
                    link,
                    peer_cert,
                    exporter,
                    remote,
                }));
            }
        }
        Err(_) => {}
    }
}

fn serve_trusted(conn: Connection, peer: DeviceId, remote: SocketAddr, cx: &ListenCx) {
    match conn.channel() {
        Channel::Control => {
            cx.ev.net(NetEvent::Incoming { conn, peer, remote });
        }
        Channel::Data => serve_data(conn, cx),
        Channel::Pair => {}
    }
}

/// Koneksi data masuk (TCP atau kanal data BLE).
fn serve_data(mut conn: Connection, cx: &ListenCx) {
    // K30-01: peer dari koneksi itu sendiri. Pembuka dibaca dalam tenggat 2 detik
    // yang sama; tanpa pembuka sah koneksi ditutup. Pemeriksaan offer/arah/izin
    // (K30-04) dilakukan engine (mod.rs) sebelum `bind_data_with`.
    let Ok(offer) = conn.read_data_offer() else {
        return;
    };
    let Ok(peer) = conn.peer_device() else {
        return;
    };
    cx.ev.net(NetEvent::DataConn { peer, offer, conn });
}

// ---- pekerja pairing

fn spawn_pair_worker(conn: Connection, ids: &AtomicU64, ev: EvTx) -> io::Result<PairLink> {
    let id = PairLinkId(ids.fetch_add(1, Ordering::Relaxed) + 1);
    let shutdown = conn.shutdown_handle().ok();
    let (tx, rx) = mpsc::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    spawn_named("tetituts-pair-io", move || {
        pair_worker(id, conn, rx, ev, flag)
    })?;
    Ok(PairLink {
        id,
        tx,
        closed,
        shutdown,
    })
}

/// Satu frame `pair/1`; lebih dari `MAX_PAIR_MSG_BYTES` ditolak sebelum decode.
/// ponytail: lapisan frame (`transport`, beku) menyangga sampai 64 KiB lebih dulu;
/// penolakan di sini mencegah decode/penyimpanan lebih lanjut, bukan penyanggaan awal (K30-18).
fn read_pair(conn: &mut Connection, timeout: Duration) -> io::Result<PairMsg> {
    conn.set_io_timeout(timeout)?;
    let frame = conn.read_frame()?;
    decode_pair_frame(&frame)
}

fn decode_pair_frame(frame: &[u8]) -> io::Result<PairMsg> {
    if frame.len() > MAX_PAIR_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The pair/1 frame is too large",
        ));
    }
    decode_pair(frame)
}

/// Irama pengamat dialog: jeda antarpoll sekaligus kelambatan melayani `Send`/`Close`.
const PAIR_WATCH_SLICE: Duration = Duration::from_millis(50);
/// Batas frame non-Abort yang ditahan selama dialog (protokol sah hanya butuh beberapa).
const PAIR_HELD_MAX: usize = 8;

fn pair_worker(
    id: PairLinkId,
    mut conn: Connection,
    rx: Receiver<PairCmd>,
    ev: EvTx,
    closed: Arc<AtomicBool>,
) {
    let report = |io: PairIo| ev.net(NetEvent::Pair(PairNetEvent::Io { link: id, io }));
    let fail = |e: io::Error| {
        if !closed.load(Ordering::SeqCst) {
            report(if transport::is_unknown_ca(&e) {
                PairIo::TargetClosed
            } else {
                PairIo::Failed(e.kind())
            });
        }
    };
    let mut watching = false;
    // Frame non-Abort yang ditahan sampai `Read` (keputusan lokal). Pengamatan
    // berlanjut agar EOF/galat tetap tertangkap; antrean dibatasi.
    let mut held: VecDeque<PairMsg> = VecDeque::new();
    loop {
        let cmd = if watching {
            match rx.try_recv() {
                Ok(cmd) => Some(cmd),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => return,
            }
        };
        if closed.load(Ordering::SeqCst) {
            return;
        }
        match cmd {
            None => match conn.poll_frame(PAIR_WATCH_SLICE) {
                Ok(None) => {}
                Ok(Some(frame)) => match decode_pair_frame(&frame) {
                    Ok(msg @ PairMsg::Abort { .. }) => {
                        watching = false;
                        if !report(PairIo::Msg(msg)) {
                            return;
                        }
                    }
                    Ok(msg) => {
                        if held.len() >= PAIR_HELD_MAX {
                            return fail(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Too many pair/1 frames during the pairing dialog",
                            ));
                        }
                        held.push_back(msg);
                    }
                    Err(e) => return fail(e),
                },
                Err(e) => return fail(e),
            },
            Some(PairCmd::Close) => return,
            Some(PairCmd::Watch) => watching = true,
            Some(PairCmd::Send(msgs)) => {
                for msg in msgs {
                    if let Err(e) = encode_pair(&msg).and_then(|b| conn.write_frame(&b)) {
                        return fail(e);
                    }
                }
            }
            Some(PairCmd::Read(timeout)) => {
                watching = false;
                let result = match held.pop_front() {
                    Some(msg) => Ok(msg),
                    None => read_pair(&mut conn, timeout),
                };
                match result {
                    Ok(msg) => {
                        if !report(PairIo::Msg(msg)) {
                            return;
                        }
                    }
                    Err(e) => return fail(e),
                }
            }
        }
    }
}

// ---- dial

#[derive(Clone)]
struct DialCx {
    identity: Arc<Identity>,
    trust: TrustStore,
    timeout: Duration,
    ev: EvTx,
}

fn dial_control_once(
    cx: &DialCx,
    peer: DeviceId,
    target: &RouteTarget,
) -> Result<(Connection, Message, SocketAddr), DialError> {
    let (stream, addr) = tcp_connect(target, cx.timeout).map_err(|e| dial_error_io(&e))?;
    let mut conn = connect_trusted(
        stream,
        &cx.identity,
        &cx.trust,
        peer,
        Channel::Control,
        cx.timeout,
    )
    .map_err(dial_error_unverified)?;
    // TLS 1.3: penolakan sertifikat kita (`unknown_ca`) baru tampak di bacaan pertama.
    let first = read_first_msg(&mut conn).map_err(|e| dial_error_io(&e))?;
    Ok((conn, first, addr))
}

// ---- BLE
//
// Pipa GATT dari `Adapters.ble` -> `BleLink` (kanal logis, D-18) -> `DuplexIo` ->
// TLS/pairing yang SAMA dengan jalur TCP (`accept_any`/`connect_trusted`/
// `connect_pairing` menerima `Box<dyn DuplexIo>`). Pihak yang memanggil
// `BleTransport::connect` = `ControlClient`; pipa dari `advertise` = `ControlServer`.
//
// Koneksi masuk BLE tidak punya alamat IP. `NetEvent::Incoming`/`PairNetEvent::Inbound`
// (mod.rs beku) membawa `remote: SocketAddr`, jadi diisi penanda `0.0.0.0:<id>` (alamat
// tak-ditentukan TIDAK PERNAH alamat lawan sungguhan; port = id link, bukan port jaringan).
// `Net::note_connected` mengenalinya, mengklaim link-nya, dan mencatat rute `ble` aktif TANPA
// menyimpan alamat apa pun ke `RouteBook`.

/// Pekerjaan untuk thread transport BLE (satu thread: `BleTransport` hanya `Send`).
type BleJob = Box<dyn FnOnce(&dyn BleTransport) + Send>;

/// Pegangan ke thread yang memiliki `Box<dyn BleTransport>`. Pemanggilan platform
/// (browse/advertise/connect) berurutan dan tidak pernah memblokir thread aktor.
#[derive(Clone)]
struct BleHost {
    jobs: Sender<BleJob>,
}

impl BleHost {
    fn spawn(transport: Box<dyn BleTransport>) -> io::Result<BleHost> {
        let (jobs, rx) = mpsc::channel::<BleJob>();
        spawn_named("tetituts-ble", move || {
            while let Ok(job) = rx.recv() {
                job(&*transport);
            }
        })?;
        Ok(BleHost { jobs })
    }

    fn post(&self, job: impl FnOnce(&dyn BleTransport) + Send + 'static) -> bool {
        self.jobs.send(Box::new(job)).is_ok()
    }

    /// `BleTransport::connect` di thread transport; menunggu paling lama `timeout`.
    fn connect(&self, id: &str, timeout: Duration) -> io::Result<Box<dyn MessagePipe>> {
        let (tx, rx) = mpsc::channel();
        let id = id.to_owned();
        if !self.post(move |t| {
            let _ = tx.send(t.connect(&id));
        }) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        rx.recv_timeout(timeout)
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
    }
}

/// Keadaan BLE bersama aktor dan pekerja (`Net::attach_ble`).
struct BleShared {
    host: BleHost,
    opts: LinkOpts,
    timeout: Duration,
    next_id: AtomicU64,
    /// Link masuk yang sesinya belum dibentuk aktor (kunci = id penanda `remote`).
    incoming: Mutex<HashMap<u16, BleLink>>,
    /// Link hasil dial kendali yang belum dibentuk aktor.
    dialed: Mutex<HashMap<DeviceId, BleLink>>,
    /// Link sesi kendali hidup (untuk `open_data` milik `DataDialer`).
    live: Mutex<HashMap<DeviceId, BleLink>>,
    /// Slot jabat tangan BLE sendiri: lawan BLE yang diam tidak pernah mengambil slot IP.
    slots: Slots,
}

/// Slot jabat tangan BLE serentak (tenggat BLE 20 s, jadi kecil; terpisah dari slot IP).
const BLE_HANDSHAKE_SLOTS: usize = 2;

impl BleShared {
    fn next_id(&self) -> u16 {
        // 0 dicadangkan (bukan id link).
        (self.next_id.fetch_add(1, Ordering::Relaxed) % u64::from(u16::MAX) + 1) as u16
    }

    fn close_all(&self) {
        let mut all: Vec<BleLink> = Vec::new();
        all.extend(lock(&self.incoming).drain().map(|(_, l)| l));
        all.extend(lock(&self.dialed).drain().map(|(_, l)| l));
        all.extend(lock(&self.live).drain().map(|(_, l)| l));
        for link in all {
            link.close();
        }
    }
}

/// Penanda `remote` untuk koneksi masuk BLE (lihat komentar bagian).
fn ble_remote(id: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), id)
}

/// `Some(id)` bila `remote` adalah penanda BLE (alamat tak-ditentukan; lawan IP sungguhan tidak pernah begitu).
fn ble_remote_id(remote: SocketAddr) -> Option<u16> {
    remote.ip().is_unspecified().then_some(remote.port())
}

/// Lama menunggu lawan menutup sebelum link ditutup paksa setelah kanal 0 dilepas.
const BLE_REAP: Duration = Duration::from_secs(3);

/// Kanal 0 sebuah `BleLink` yang memiliki siklus hidup link: saat dijatuhkan (sesi,
/// pairing, atau penolakan selesai) kanal ditutup anggun, antrean keluar dikuras oleh
/// thread pendek (link tak punya thread sendiri), lalu link ditutup.
struct LinkChan {
    io: Option<Box<dyn DuplexIo>>,
    link: BleLink,
}

impl LinkChan {
    fn boxed(io: Box<dyn DuplexIo>, link: BleLink) -> Box<dyn DuplexIo> {
        Box::new(LinkChan { io: Some(io), link })
    }

    fn io(&mut self) -> io::Result<&mut Box<dyn DuplexIo>> {
        self.io
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))
    }
}

impl DuplexIo for LinkChan {
    fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.io()?.try_read(buf)
    }
    fn try_write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.io()?.try_write(buf)
    }
    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(io) = self.io() {
            io.set_waker(wake);
        }
    }
    fn shutdown(&mut self) {
        if let Ok(io) = self.io() {
            io.shutdown();
        }
    }
}

impl Drop for LinkChan {
    fn drop(&mut self) {
        let Some(mut io) = self.io.take() else { return };
        if self.link.is_closed() {
            return;
        }
        io.shutdown();
        let link = self.link.clone();
        let reaper = link.clone();
        // ponytail: satu thread pendek per link yang berakhir; ganti dengan pengurasan
        // berbasis waker bila `BleLink` kelak menyediakan sinyal "antrean keluar kosong".
        if spawn_named("tetituts-ble-reap", move || {
            let end = Instant::now() + BLE_REAP;
            let mut probe = [0u8; 1];
            while !reaper.is_closed() && Instant::now() < end {
                let _ = io.try_read(&mut probe); // memompa pipa (mengirim sisa antrean)
                thread::sleep(Duration::from_millis(10));
            }
            reaper.close();
        })
        .is_err()
        {
            link.close();
        }
    }
}

/// Pipa -> link -> kanal 0 sebagai `Box<dyn DuplexIo>` yang memiliki link.
fn ble_control_io(
    ble: &BleShared,
    pipe: Box<dyn MessagePipe>,
    role: LinkRole,
) -> io::Result<(BleLink, Box<dyn DuplexIo>)> {
    let link = BleLink::new(pipe, role, ble.opts.clone())?;
    let ctl = link.control()?;
    Ok((link.clone(), LinkChan::boxed(ctl, link)))
}

/// Pendengar BLE: pipa masuk dari `advertise` -> batas laju dan kuota yang sama dengan TCP.
fn ble_listen_loop(rx: Receiver<Box<dyn MessagePipe>>, ble: Arc<BleShared>, cx: Arc<ListenCx>) {
    while !cx.stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(ACCEPT_POLL) {
            Ok(pipe) => admit_ble(pipe, &ble, &cx),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn admit_ble(pipe: Box<dyn MessagePipe>, ble: &Arc<BleShared>, cx: &Arc<ListenCx>) {
    // Semua lawan BLE berbagi satu kunci laju: tidak ada alamat per lawan.
    if !lock(&cx.limiter).allow(IpAddr::V4(Ipv4Addr::UNSPECIFIED), Instant::now()) {
        return;
    }
    let Some(slot) = ble.slots.try_acquire() else {
        return;
    };
    let (ble, cx) = (ble.clone(), cx.clone());
    let _ = spawn_named("tetituts-ble-handshake", move || {
        let _slot = slot;
        serve_ble(pipe, &ble, &cx);
    });
}

/// Rute BLE (lambat; connect + TLS bisa puluhan detik) dicoba paling akhir bila ada target IP;
/// urutan relatif lainnya tetap (sort stabil). Peer yang hanya punya BLE tak berubah.
fn ble_last(order: &mut [(RouteTarget, RouteSource)]) {
    order.sort_by_key(|(t, _)| matches!(t, RouteTarget::Ble(_)));
}

fn serve_ble(pipe: Box<dyn MessagePipe>, ble: &Arc<BleShared>, cx: &Arc<ListenCx>) {
    let Ok((link, io)) = ble_control_io(ble, pipe, LinkRole::ControlServer) else {
        return;
    };
    let accepted = accept_any(io, &cx.identity, &cx.trust, &cx.gate, ble.timeout);
    if cx.stop.load(Ordering::Relaxed) {
        return;
    }
    match accepted {
        // Kanal 0 hanya membawa kendali atau pairing; kanal `Data` di sini ditolak.
        Ok(Accepted::Trusted { conn, peer }) if conn.channel() == Channel::Control => {
            let id = ble.next_id();
            {
                let mut map = lock(&ble.incoming);
                map.retain(|_, l| !l.is_closed());
                map.insert(id, link.clone());
            }
            let (link, cx2) = (link.clone(), cx.clone());
            let _ = spawn_named("tetituts-ble-accept", move || ble_accept_loop(link, cx2));
            cx.ev.net(NetEvent::Incoming {
                conn,
                peer,
                remote: ble_remote(id),
            });
        }
        Ok(Accepted::Pairing { conn, peer_cert }) => {
            let Ok(exporter) = conn.exporter(EXPORTER_PAIR, b"") else {
                return;
            };
            if let Ok(plink) = spawn_pair_worker(conn, &cx.link_ids, cx.ev.clone()) {
                cx.ev.net(NetEvent::Pair(PairNetEvent::Inbound {
                    link: plink,
                    peer_cert,
                    exporter,
                    remote: ble_remote(0),
                }));
            }
        }
        _ => {}
    }
}

/// Kanal data masuk (dibuka klien TLS kendali) -> jabat tangan TLS data -> `DataConn`,
/// dalam tenggat BLE yang sama. TANPA slot `BleShared.slots`: link ini
/// sudah tepercaya dan jumlah kanalnya dibatasi protokol (`DATA_CHANNELS` per link), jadi lawan
/// tak terautentikasi yang memegang slot jabat tangan tidak bisa menggagalkannya.
fn ble_accept_loop(link: BleLink, cx: Arc<ListenCx>) {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let waker = signal.clone();
    link.set_accept_waker(Arc::new(move || {
        *lock(&waker.0) = true;
        waker.1.notify_all();
    }));
    let timeout = cx.ble_timeout;
    while !cx.stop.load(Ordering::Relaxed) && !link.is_closed() {
        match link.accept_data() {
            Ok(Some(io)) => {
                let cx = cx.clone();
                let _ = spawn_named("tetituts-ble-data", move || {
                    let accepted = accept_any(io, &cx.identity, &cx.trust, &cx.gate, timeout);
                    if cx.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(Accepted::Trusted { conn, .. }) = accepted {
                        if conn.channel() == Channel::Data {
                            serve_data(conn, &cx);
                        }
                    }
                });
            }
            Ok(None) => {
                let guard = lock(&signal.0);
                let mut guard = signal
                    .1
                    .wait_timeout_while(guard, ACCEPT_POLL * 10, |woken| !*woken)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                *guard = false;
            }
            Err(_) => return,
        }
    }
}

/// Dial kendali lewat BLE: connect -> link `ControlClient` -> TLS pinned di kanal 0 ->
/// bacaan awal. Link dititipkan ke `BleShared.dialed` sampai aktor membentuk sesinya.
fn dial_ble(
    cx: &DialCx,
    ble: &BleShared,
    peer: DeviceId,
    id: &str,
) -> Result<(Connection, Message), DialError> {
    let pipe = ble
        .host
        .connect(id, ble.timeout)
        .map_err(|e| dial_error_io(&e))?;
    let (link, io) =
        ble_control_io(ble, pipe, LinkRole::ControlClient).map_err(|e| dial_error_io(&e))?;
    let mut conn = connect_trusted(
        io,
        &cx.identity,
        &cx.trust,
        peer,
        Channel::Control,
        ble.timeout,
    )
    .map_err(dial_error_unverified)?;
    let first = read_first_msg(&mut conn).map_err(|e| dial_error_io(&e))?;
    lock(&ble.dialed).insert(peer, link);
    Ok((conn, first))
}

/// Koneksi data keluar di atas link kendali yang SAMA (`open_data`); habis kanal
/// (maks 2) = tunggu sampai ada yang bebas dalam tenggat BLE.
fn ble_open_data(
    cx: &DialCx,
    ble: &BleShared,
    peer: DeviceId,
    offer: OfferId,
    binding: &ControlBinding,
    io_timeout: Duration,
) -> io::Result<Connection> {
    let link = lock(&ble.live).get(&peer).cloned().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotConnected,
            "The BLE connection is unavailable",
        )
    })?;
    let deadline = Instant::now() + ble.timeout;
    let io = loop {
        match link.open_data() {
            Ok(io) => break io,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    };
    let mut conn = connect_trusted(
        io,
        &cx.identity,
        &cx.trust,
        peer,
        Channel::Data,
        ble.timeout,
    )
    .map_err(io_of)?;
    conn.send_data_offer(offer)?;
    conn.bind_data_with(binding, offer).map_err(io_of)?;
    conn.set_io_timeout(io_timeout)?;
    Ok(conn)
}

/// Alamat lokal terbaik-upaya (tanpa dependensi baru): soket UDP "tersambung" ke
/// alamat dokumentasi tidak mengirim paket, hanya memilih antarmuka keluar.
fn local_ips() -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for (bind, probe) in [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")] {
        let Ok(socket) = UdpSocket::bind(bind) else {
            continue;
        };
        if socket.connect(probe).is_err() {
            continue;
        }
        if let Ok(addr) = socket.local_addr() {
            let ip = addr.ip().to_canonical();
            if !ip.is_unspecified() && !ip.is_loopback() && !routes::is_tailscale_addr(ip) {
                ips.push(ip);
            }
        }
    }
    ips
}

// ------------------------------------------------------------------ Net (fasad sisi aktor)

/// Pendengar aktif: bendera henti bersama dan thread pendengarnya.
struct Listening {
    cx: Arc<ListenCx>,
}

/// Fasad jaringan di thread aktor. Semua metode TIDAK memblokir pada jaringan
/// (kerja berat -> thread milik berkas ini). Lihat dokumentasi modul.
pub(crate) struct Net {
    init_tuning: NetTuning,
    routes: RouteBook,
    lan: LanCandidates,
    tailscale: Option<TailscaleStatus>,
    /// Putaran sinkron rute Tailscale (rotasi kandidat node yang belum terikat).
    ts_round: usize,
    port: Option<u16>,
    advert: Option<LanAdvertisement>,
    /// Bendera henti thread poll LAN; `Some` = sedang `BrowseLan`.
    browse: Option<Arc<AtomicBool>>,
    threads: Vec<JoinHandle<()>>,
    listening: Option<Listening>,
    identity: Arc<Identity>,
    trust: TrustStore,
    gate: PairAcceptGate,
    advert_name: String,
    own_id8: String,
    ev: EvTx,
    limiter: Arc<Mutex<RateLimiter>>,
    slots: Slots,
    link_ids: Arc<AtomicU64>,
    /// Alamat dial koneksi kendali yang hidup per peer (hanya bila kita klien TLS-nya);
    /// dibaca `DataDialer` SAAT `open` (K30-12), bukan saat konstruksi.
    dial_targets: Arc<Mutex<BTreeMap<DeviceId, RouteTarget>>>,
    down: bool,
    /// Transport BLE (`attach_ble`); `None` = semua perilaku BLE `belum_tersedia`.
    ble: Option<Arc<BleShared>>,
    /// Bendera henti pekerja browse BLE; `Some` = sedang `BrowseBle`.
    ble_browse: Option<Arc<AtomicBool>>,
    ble_cands: Vec<BleCandidate>,
}

/// Batas kandidat BLE yang diingat.
const MAX_BLE_CANDIDATES: usize = 32;
/// Nama target BLE untuk rute aktif sesi MASUK (bukan alamat; tidak pernah dipakai dial).
const BLE_INBOUND: &str = "masuk";

impl Net {
    pub fn new(init: NetInit) -> Net {
        let tuning = init.tuning;
        Net {
            limiter: Arc::new(Mutex::new(RateLimiter::new(
                tuning.rate_burst,
                tuning.rate_window,
            ))),
            slots: Slots::new(tuning.max_handshakes),
            init_tuning: tuning,
            routes: RouteBook::new(),
            lan: LanCandidates::new(),
            tailscale: None,
            ts_round: 0,
            port: None,
            advert: None,
            browse: None,
            threads: Vec::new(),
            listening: None,
            identity: init.identity,
            trust: init.trust,
            gate: init.gate,
            advert_name: init.advert_name,
            own_id8: init.own_id8,
            ev: init.ev,
            link_ids: Arc::new(AtomicU64::new(0)),
            dial_targets: Arc::new(Mutex::new(BTreeMap::new())),
            down: false,
            ble: None,
            ble_browse: None,
            ble_cands: Vec::new(),
        }
    }

    /// Pasang transport BLE (`Adapters.ble`). WAJIB sebelum `set_listening` (iklan BLE
    /// mengikuti pendengar). Tanpa ini semua perilaku BLE tetap `belum_tersedia`.
    /// Gagal membuat thread transport = tetap tanpa BLE.
    pub fn attach_ble(&mut self, transport: Box<dyn BleTransport>) {
        let Ok(host) = BleHost::spawn(transport) else {
            return;
        };
        self.ble = Some(Arc::new(BleShared {
            host,
            opts: LinkOpts::default(),
            timeout: self.init_tuning.ble_handshake_timeout,
            next_id: AtomicU64::new(0),
            incoming: Mutex::new(HashMap::new()),
            dialed: Mutex::new(HashMap::new()),
            live: Mutex::new(HashMap::new()),
            slots: Slots::new(BLE_HANDSHAKE_SLOTS),
        }));
    }

    fn dial_cx(&self) -> DialCx {
        DialCx {
            identity: self.identity.clone(),
            trust: self.trust.clone(),
            timeout: self.init_tuning.handshake_timeout,
            ev: self.ev.clone(),
        }
    }

    // ---- pendengar ----

    /// Mulai/hentikan pendengar. `on = true`: ikat soket (port 0 = bebas; `socket2`,
    /// `IPV6_V6ONLY` untuk soket v6; jatuh ke IPv4 saja bila IPv6 tak ada), jalankan
    /// thread pendengar dan kumpulan pekerja jabat tangan, mulai iklan bila
    /// `tuning.advertise`. Mengembalikan port yang BENAR-BENAR terikat (`AppState.me.port`).
    /// Pengikatan cepat dan boleh dikerjakan di thread aktor. Idempoten (port sama).
    /// `on = false`: tutup pendengar (koneksi yang sudah berjalan tidak disentuh),
    /// hentikan iklan. Pairing dan koneksi masuk baru ditolak sampai dinyalakan lagi.
    pub fn set_listening(&mut self, on: bool, port: u16) -> io::Result<u16> {
        if !on {
            self.stop_listeners();
            self.drop_advert();
            self.port = None;
            return Ok(port);
        }
        if self.down {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Networking is disabled",
            ));
        }
        if let Some(current) = self.port {
            if port == 0 || port == current {
                return Ok(current);
            }
        }
        let (listeners, bound) = bind_listeners(self.init_tuning.bind, port)?;
        self.stop_listeners();
        self.drop_advert();
        let cx = Arc::new(ListenCx {
            identity: self.identity.clone(),
            trust: self.trust.clone(),
            gate: self.gate.clone(),
            ev: self.ev.clone(),
            timeout: self.init_tuning.handshake_timeout,
            limiter: self.limiter.clone(),
            slots: self.slots.clone(),
            stop: AtomicBool::new(false),
            link_ids: self.link_ids.clone(),
            ble_timeout: self.init_tuning.ble_handshake_timeout,
        });
        if let Some(ble) = &self.ble {
            // Iklan BLE berpasangan dengan pendengar TCP; gagal (adaptor tanpa peran periferal)
            // tidak menyentuh pencarian BLE yang sedang berjalan, TCP tetap jalan.
            let (tx, rx) = mpsc::channel::<Box<dyn MessagePipe>>();
            ble.host.post(move |t| {
                let _ = t.advertise(true, tx);
            });
            let (ble, cx) = (ble.clone(), cx.clone());
            self.threads
                .push(spawn_named("tetituts-ble-listen", move || {
                    ble_listen_loop(rx, ble, cx)
                })?);
        }
        for listener in listeners {
            let cx = cx.clone();
            self.threads.push(spawn_named("tetituts-listen", move || {
                accept_loop(listener, cx)
            })?);
        }
        self.listening = Some(Listening { cx });
        self.port = Some(bound);
        if self.init_tuning.advertise {
            // Iklan gagal tidak menggagalkan pendengar (LAN tetap bisa dial manual).
            self.advert =
                LanAdvertisement::start_wildcard(bound, &self.advert_name, &self.own_id8).ok();
        }
        Ok(bound)
    }

    fn stop_listeners(&mut self) {
        if let Some(listening) = self.listening.take() {
            listening.cx.stop.store(true, Ordering::SeqCst);
            if let Some(ble) = &self.ble {
                ble.host.post(|t| {
                    let (tx, _rx) = mpsc::channel();
                    let _ = t.advertise(false, tx);
                });
            }
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }

    /// Mengganti nama iklan LAN; iklan yang sedang aktif dipasang ulang dengan nama baru.
    pub fn set_advert_name(&mut self, name: String) {
        if name == self.advert_name {
            return;
        }
        self.advert_name = name;
        if let (Some(_), Some(port)) = (&self.advert, self.port) {
            self.drop_advert();
            self.advert =
                LanAdvertisement::start_wildcard(port, &self.advert_name, &self.own_id8).ok();
        }
    }

    /// `Drop` iklan menunggu daemon mDNS; kerjakan di thread lain agar aktor tak terblokir.
    fn drop_advert(&mut self) {
        if let Some(advert) = self.advert.take() {
            let _ = spawn_named("tetituts-advert-stop", move || drop(advert));
        }
    }

    pub fn listening_port(&self) -> Option<u16> {
        self.port
    }

    /// Alamat lokal untuk `AppState.me.addresses` (upaya terbaik, tanpa dependensi
    /// baru: lihat desain). Dikerjakan pekerja; hasil lewat `NetEvent::LocalAddresses`.
    pub fn refresh_local_addresses(&mut self) {
        let port = self.port.unwrap_or(DEFAULT_PORT);
        let ev = self.ev.clone();
        let _ = spawn_named("tetituts-local-addrs", move || {
            let addrs = local_ips()
                .into_iter()
                .map(|ip| SocketAddr::new(ip, port).to_string())
                .collect();
            ev.net(NetEvent::LocalAddresses(addrs));
        });
    }

    // ---- dial kendali ----

    pub fn has_control_route(&self, peer: DeviceId) -> bool {
        self.routes.has_targets(peer) || (self.ble.is_some() && !self.ble_cands.is_empty())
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
        }
        ble_last(&mut order);
        let cx = self.dial_cx();
        let ble = self.ble.clone();
        spawn_named("tetituts-dial", move || {
            let mut errors = Vec::new();
            for (target, _source) in order {
                let dialed = match (&target, &ble) {
                    (RouteTarget::Ble(id), Some(ble)) => {
                        dial_ble(&cx, ble, peer, id).map(|(conn, first)| (conn, first, None))
                    }
                    (RouteTarget::Ble(_), None) => {
                        Err(dial_error_io(&io::Error::from(io::ErrorKind::Unsupported)))
                    }
                    _ => dial_control_once(&cx, peer, &target)
                        .map(|(conn, first, remote)| (conn, first, Some(remote))),
                };
                match dialed {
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
        .is_ok()
    }

    /// Tolak koneksi masuk yang belum non-blocking (duplikat/dicabut/versi): pekerja
    /// pendek menulis frame `Msg(Bye { why })` lalu menutup anggun
    /// (alert/`Bye` tidak hilang karena RST).
    pub fn reject_incoming(&mut self, conn: Connection, why: ByeReason) {
        let _ = spawn_named("tetituts-reject", move || {
            let mut conn = conn;
            let Ok(payload) = msg_frame(&Message::Bye { why }) else {
                return;
            };
            if conn.write_frame(&payload).is_err() {
                return;
            }
            // Kuras satu frame lawan (Hello) agar close() tidak jadi RST yang membuang `Bye`.
            if conn.set_io_timeout(REJECT_DRAIN).is_ok() {
                let _ = conn.read_frame();
            }
        });
    }

    // ---- RouteBook (aktor menyuruh, `Net` mencatat) ----

    /// Setelah `Hello` sah pada koneksi kendali: dial -> `RouteBook::mark_ok(peer, target)`;
    /// masuk -> catat rute aktif dari [`classify_inbound`] (tidak menambah target).
    pub fn note_connected(
        &mut self,
        peer: DeviceId,
        dialed: Option<&RouteTarget>,
        inbound: Option<SocketAddr>,
    ) {
        match (dialed, inbound) {
            (Some(target), _) => {
                if let (RouteTarget::Ble(_), Some(ble)) = (target, &self.ble) {
                    // Alamat BLE yang berhasil (juga hasil percobaan kandidat) diingat.
                    self.routes.add(peer, target.clone(), RouteSource::Ble);
                    lock(&ble.live).remove(&peer);
                    if let Some(link) = lock(&ble.dialed).remove(&peer) {
                        lock(&ble.live).insert(peer, link);
                    }
                } else if let Some(ble) = &self.ble {
                    lock(&ble.live).remove(&peer);
                }
                self.routes.mark_ok(peer, target);
                lock(&self.dial_targets).insert(peer, target.clone());
            }
            (None, Some(remote)) if ble_remote_id(remote).is_some() => {
                // Sesi masuk lewat BLE: tanpa alamat IP; rute aktif `ble` (lambat) tidak
                // dimasukkan ke RouteBook (target tak tercatat hanya menjadi rute aktif).
                let id = ble_remote_id(remote).unwrap_or(0);
                if let Some(ble) = &self.ble {
                    let mut live = lock(&ble.live);
                    live.remove(&peer);
                    if let Some(link) = lock(&ble.incoming).remove(&id) {
                        live.insert(peer, link);
                    }
                }
                self.routes
                    .mark_ok(peer, &RouteTarget::Ble(BLE_INBOUND.to_owned()));
                lock(&self.dial_targets).remove(&peer);
            }
            (None, Some(remote)) => {
                // `mark_ok` pada alamat tak tercatat hanya menjadi rute aktif; jenisnya
                // sama dengan `classify_inbound`.
                let remote = SocketAddr::new(remote.ip().to_canonical(), remote.port());
                self.routes.mark_ok(peer, &RouteTarget::Ip(remote));
                lock(&self.dial_targets).remove(&peer);
                if let Some(ble) = &self.ble {
                    lock(&ble.live).remove(&peer);
                }
            }
            (None, None) => {}
        }
    }

    /// Koneksi kendali peer berakhir: `RouteBook::clear_active`; bila `failed_target`
    /// (dial gagal/putus tak wajar) `mark_failed`.
    pub fn note_disconnected(&mut self, peer: DeviceId, failed_target: Option<&RouteTarget>) {
        if let Some(target) = failed_target {
            self.routes.mark_failed(peer, target);
        }
        self.routes.clear_active(peer);
        lock(&self.dial_targets).remove(&peer);
        if let Some(ble) = &self.ble {
            // Link ditutup oleh kanal 0-nya sendiri saat sesi dilepas (`LinkChan`).
            lock(&ble.live).remove(&peer);
        }
    }

    /// Setelah `DialFailed`: `mark_failed` tiap target yang gagal.
    pub fn note_dial_failed(&mut self, peer: DeviceId, errors: &[(RouteTarget, DialError)]) {
        for (target, _) in errors {
            self.routes.mark_failed(peer, target);
        }
    }

    /// Muat `PeerRecord.addresses` (`RouteBook::restore`).
    pub fn restore_addresses(&mut self, peer: DeviceId, addresses: &[String]) {
        self.routes.restore(peer, addresses);
    }

    /// Salinan buku rute untuk dipulihkan bila penyimpanan gagal ([`Net::rollback_routes`]).
    pub fn checkpoint_routes(&self) -> RouteBook {
        self.routes.clone()
    }

    /// Pulihkan buku rute dari [`Net::checkpoint_routes`].
    pub fn rollback_routes(&mut self, saved: RouteBook) {
        self.routes = saved;
    }

    /// Untuk `PeerRecord.addresses` (`RouteBook::persisted_addresses`).
    pub fn persisted_addresses(&self, peer: DeviceId) -> Vec<String> {
        self.routes.persisted_addresses(peer)
    }

    /// Alamat manual untuk peer (mis. dari `PairWith { Ip }` yang berhasil): `RouteBook::add(.., Manual)`.
    /// Tidak mengusir diam-diam: bila peer sudah punya 8 Manual dan alamat ini baru, diabaikan.
    /// Pemanggil yang perlu galatnya memakai [`Net::try_add_manual`].
    pub fn add_manual(&mut self, peer: DeviceId, target: RouteTarget) {
        let _ = self.try_add_manual(peer, target);
    }

    /// Seperti [`Net::add_manual`], tetapi alamat Manual ke-9 ditolak dengan
    /// `EngineError { code: "alamat_manual_penuh" }` (KENDALA WS-53), bukan mengusir
    /// alamat tertua. Alamat yang sudah tercatat selalu `Ok`.
    pub fn try_add_manual(
        &mut self,
        peer: DeviceId,
        target: RouteTarget,
    ) -> Result<(), EngineError> {
        if matches!(target, RouteTarget::Ble(_)) {
            // `last_ok` agar alamat BLE tersimpan (`last:ble://<id>`) sebelum sambung pertama.
            let was_active = self.routes.active(peer).is_some();
            self.routes.add(peer, target.clone(), RouteSource::Ble);
            if !was_active {
                self.routes.mark_ok(peer, &target);
                self.routes.clear_active(peer);
            }
            return Ok(());
        }
        let manual: Vec<String> = self
            .routes
            .persisted_addresses(peer)
            .into_iter()
            .filter(|a| !is_remembered(a))
            .collect();
        if !manual.contains(&target.to_string()) && manual.len() >= routes::MAX_MANUAL_TARGETS {
            return Err(EngineError::new(
                ERR_MANUAL_FULL,
                "This device already has 8 manual addresses. Remove one before adding another.",
            ));
        }
        self.routes.add(peer, target, RouteSource::Manual);
        Ok(())
    }

    /// `Forget`: `RouteBook::forget`.
    pub fn forget(&mut self, peer: DeviceId) {
        self.routes.forget(peer);
        lock(&self.dial_targets).remove(&peer);
        if let Some(ble) = &self.ble {
            lock(&ble.live).remove(&peer);
        }
    }

    /// Rute aktif (`PeerView.route`); `None` bila offline.
    pub fn active_route(&self, peer: DeviceId) -> Option<PeerRoute> {
        self.routes
            .active(peer)
            .map(|(kind, class)| PeerRoute { kind, class })
    }

    /// Untuk `HookCtx::route_class` dan `MuxConfig::for_route`.
    pub fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
        self.routes.route_class(peer)
    }

    /// `MuxConfig` untuk koneksi kendali `peer` menurut kelas rutenya
    /// (`MuxConfig::for_route`, BUKAN `default()`; K30-28). Rute belum tercatat -> cepat.
    #[cfg(test)]
    pub fn mux_config(&self, peer: DeviceId) -> MuxConfig {
        MuxConfig::for_route(self.route_class(peer).unwrap_or(RouteClass::Fast))
    }

    /// `HookCtx::data_dialer`: HANYA bila kita klien TLS koneksi kendali hidup untuk
    /// `peer` (aktor memeriksa `LiveSession.dialer_is_local` dan memanggil ini hanya
    /// bila benar). Closure `DataDialer::from_fn`, dijalankan di pekerja milik kait:
    /// dial `RouteBook::active_target(peer)` yang sama dengan koneksi kendali ->
    /// `connect_trusted(.., Channel::Data, handshake_timeout)` ->
    /// `send_data_offer(offer)` -> `bind_data_with(&binding, offer)` ->
    /// `set_io_timeout(routes::params(class, ..).data_io_timeout)`. Rute tak
    /// tersedia (mis. link BLE sudah putus) = `open` gagal, BUKAN `None`. Rute BLE membuka
    /// kanal data logis pada link kendali yang sama (`ble_open_data`).
    pub fn data_dialer(
        &self,
        peer: DeviceId,
        binding: ControlBinding,
        class: RouteClass,
    ) -> Option<DataDialer> {
        let cx = self.dial_cx();
        let targets = self.dial_targets.clone();
        let ble = self.ble.clone();
        let io_timeout = routes::params(class, &Limits::default()).data_io_timeout;
        Some(DataDialer::from_fn(move |offer: OfferId| {
            // Rute dipilih SAAT open (K30-12): koneksi kendali yang sama.
            let target = lock(&targets).get(&peer).cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "The data route is unavailable")
            })?;
            if matches!(target, RouteTarget::Ble(_)) {
                // Sesi BLE: kanal data logis pada link kendali yang sama, bukan TCP.
                let ble = ble.as_ref().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "BLE routing is unavailable")
                })?;
                return ble_open_data(&cx, ble, peer, offer, &binding, io_timeout);
            }
            let (stream, _) = tcp_connect(&target, cx.timeout)?;
            let mut conn = connect_trusted(
                stream,
                &cx.identity,
                &cx.trust,
                peer,
                Channel::Data,
                cx.timeout,
            )
            .map_err(io_of)?;
            conn.send_data_offer(offer)?;
            conn.bind_data_with(&binding, offer).map_err(io_of)?;
            conn.set_io_timeout(io_timeout)?;
            Ok(conn)
        }))
    }

    // ---- pairing keluar ----

    /// `PairWith`: validasi `endpoint` (`RouteTarget::parse_input(.., DEFAULT_PORT)`;
    /// `Endpoint::Ble` -> `Err(belum_tersedia)` selama `Adapters.ble` kosong), lalu
    /// pekerja: resolve -> TCP -> `transport::connect_pairing` -> `Connection::exporter(
    /// EXPORTER_PAIR, b"")` -> `PairNetEvent::Outbound`/`OutboundFailed`. Tenggat
    /// jabat tangan 2 detik. Tidak membuka jendela terima-masuk.
    pub fn start_pair_outbound(
        &mut self,
        endpoint: &Endpoint,
        attempt: u64,
    ) -> Result<(), EngineError> {
        let target = match endpoint {
            Endpoint::Ip(text) => RouteTarget::parse_input(text, DEFAULT_PORT)
                .map_err(|e| EngineError::new(codes::INVALID_ARGUMENT, e.to_string()))?,
            Endpoint::Ble(id) => {
                // Tanpa `attach_ble`: `belum_tersedia`. Id kandidat harus bentuk `ble://<id>` sah.
                if self.ble.is_none() {
                    return Err(EngineError::not_available());
                }
                format!("ble://{id}")
                    .parse::<RouteTarget>()
                    .map_err(|e| EngineError::new(codes::INVALID_ARGUMENT, e.to_string()))?
            }
        };
        let cx = self.dial_cx();
        let ids = self.link_ids.clone();
        let ble = self.ble.clone();
        spawn_named("tetituts-pair-dial", move || {
            let result = (|| -> Result<_, DialError> {
                let (conn, peer_cert) = match (&target, &ble) {
                    (RouteTarget::Ble(id), Some(ble)) => {
                        let pipe = ble
                            .host
                            .connect(id, ble.timeout)
                            .map_err(|e| dial_error_io(&e))?;
                        let (_link, io) = ble_control_io(ble, pipe, LinkRole::ControlClient)
                            .map_err(|e| dial_error_io(&e))?;
                        connect_pairing(io, &cx.identity, ble.timeout).map_err(dial_error_box)?
                    }
                    (RouteTarget::Ble(_), None) => {
                        return Err(dial_error_io(&io::Error::from(io::ErrorKind::Unsupported)))
                    }
                    _ => {
                        let (stream, _) =
                            tcp_connect(&target, cx.timeout).map_err(|e| dial_error_io(&e))?;
                        connect_pairing(stream, &cx.identity, cx.timeout).map_err(dial_error_box)?
                    }
                };
                let exporter = conn
                    .exporter(EXPORTER_PAIR, b"")
                    .map_err(|e| dial_error_io(&e))?;
                let link =
                    spawn_pair_worker(conn, &ids, cx.ev.clone()).map_err(|e| dial_error_io(&e))?;
                Ok((link, peer_cert, exporter))
            })();
            cx.ev.net(NetEvent::Pair(match result {
                Ok((link, peer_cert, exporter)) => PairNetEvent::Outbound {
                    attempt,
                    link,
                    peer_cert,
                    exporter,
                    target: Some(target),
                },
                Err(error) => PairNetEvent::OutboundFailed { attempt, error },
            }));
        })
        .map(|_| ())
        .map_err(|e| EngineError::new(codes::NOT_AVAILABLE, e.to_string()))
    }

    // ---- penemuan ----

    pub fn background_lan(&self) -> bool {
        self.init_tuning.background_lan
    }

    /// `BrowseLan(on)`: mulai/hentikan `LanBrowser` + thread poll (`lan_poll`) ->
    /// `NetEvent::Lan`. Berhenti membuang kandidat LAN.
    pub fn browse_lan(&mut self, on: bool) -> Result<(), EngineError> {
        if !on {
            if let Some(stop) = self.browse.take() {
                stop.store(true, Ordering::SeqCst);
            }
            self.lan = LanCandidates::new();
            return Ok(());
        }
        if self.browse.is_some() {
            return Ok(());
        }
        if self.down {
            return Err(EngineError::stopped());
        }
        let browser = LanBrowser::start()
            .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ev, poll) = (self.ev.clone(), self.init_tuning.lan_poll);
        // Thread dilepas (bukan di `threads`): `LanBrowser::drop` bisa menunggu daemon.
        spawn_named("tetituts-lan-poll", move || {
            while !flag.load(Ordering::Relaxed) {
                match browser.poll() {
                    Ok(Some(change)) => {
                        if !ev.net(NetEvent::Lan(change)) {
                            return;
                        }
                    }
                    Ok(None) => thread::sleep(poll),
                    Err(e) => {
                        ev.net(NetEvent::LanStopped(e.kind()));
                        return;
                    }
                }
            }
        })
        .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        self.browse = Some(stop);
        Ok(())
    }

    /// `BrowseBle(on)`: selama `Adapters.ble` kosong (`attach_ble` tak dipanggil) ->
    /// `Err(belum_tersedia)`. Selain itu `BleTransport::browse` di thread transport;
    /// kandidat -> `NetEvent::BleFound`. Berhenti membuang kandidat BLE.
    /// Iklan (peripheral) dan `connect` ada di `set_listening`/dial/pairing.
    pub fn browse_ble(&mut self, on: bool) -> Result<(), EngineError> {
        let Some(ble) = self.ble.clone() else {
            return Err(EngineError::not_available());
        };
        if !on {
            if let Some(stop) = self.ble_browse.take() {
                stop.store(true, Ordering::SeqCst);
                ble.host.post(|t| {
                    let (tx, _rx) = mpsc::channel();
                    let _ = t.browse(false, tx);
                });
            }
            self.ble_cands.clear();
            return Ok(());
        }
        if self.ble_browse.is_some() {
            return Ok(());
        }
        if self.down {
            return Err(EngineError::stopped());
        }
        let (tx, rx) = mpsc::channel::<BleCandidate>();
        let ev = self.ev.clone();
        let err_ev = ev.clone();
        ble.host.post(move |t| {
            if let Err(e) = t.browse(true, tx) {
                err_ev.net(NetEvent::BleStopped(e.kind()));
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        spawn_named("tetituts-ble-browse", move || {
            while !flag.load(Ordering::Relaxed) {
                match rx.recv_timeout(ACCEPT_POLL * 5) {
                    Ok(found) => {
                        if !ev.net(NetEvent::BleFound(found)) {
                            return;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        self.ble_browse = Some(stop);
        Ok(())
    }

    /// Terapkan `NetEvent::BleFound`; `true` bila daftar kandidat berubah. Hanya selama
    /// `BrowseBle` hidup; id yang tidak membentuk `ble://<id>` sah dibuang.
    pub fn apply_ble_found(&mut self, found: BleCandidate) -> bool {
        if self.ble_browse.is_none()
            || format!("ble://{}", found.id)
                .parse::<RouteTarget>()
                .is_err()
        {
            return false;
        }
        if let Some(old) = self.ble_cands.iter_mut().find(|c| c.id == found.id) {
            let changed = *old != found;
            *old = found;
            return changed;
        }
        if self.ble_cands.len() >= MAX_BLE_CANDIDATES {
            self.ble_cands.remove(0);
        }
        self.ble_cands.push(found);
        true
    }

    /// Browse/iklan BLE berhenti sendiri (galat platform): lepas keadaan browse.
    pub fn apply_ble_stopped(&mut self) {
        if let Some(stop) = self.ble_browse.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.ble_cands.clear();
    }

    /// `ProbeTailscale`: pekerja `tailscale::status()` -> `NetEvent::Tailscale`.
    pub fn probe_tailscale(&mut self) {
        let ev = self.ev.clone();
        let cli = self.init_tuning.tailscale_cli.clone();
        let _ = spawn_named("tetituts-tailscale", move || {
            ev.net(NetEvent::Tailscale(match cli {
                Some(cli) => tailscale::status_with(&cli, tailscale::STATUS_TIMEOUT),
                None => tailscale::status(),
            }));
        });
    }

    /// Selang probe otomatis (`NetTuning::tailscale_auto`).
    pub fn tailscale_auto(&self) -> Option<Duration> {
        self.init_tuning.tailscale_auto
    }

    /// `Diagnose`: pekerja `netdiag::diagnose(endpoint, DEFAULT_PORT, .., handshake)`;
    /// langkah `tls` memakai `connect_pairing`-bebas: cukup `connect_trusted` ke
    /// peer yang cocok bila alamat dikenal, selain itu TLS tanpa autentikasi
    /// cukup sampai ClientHello (lihat desain) -> `NetEvent::Diagnosis`.
    /// Jabat tangan diagnosis memakai ALPN `pair/1` (menerima sertifikat server mana
    /// pun); ia membuktikan layanan Tetituts menjawab, bukan identitas peer.
    pub fn diagnose(&mut self, endpoint: String) {
        let cx = self.dial_cx();
        let _ = spawn_named("tetituts-diagnose", move || {
            let mut handshake = |stream: TcpStream, _addr: SocketAddr| -> io::Result<()> {
                let _ = stream.set_nodelay(true);
                connect_pairing(stream, &cx.identity, cx.timeout)
                    .map(|_| ())
                    .map_err(io_of)
            };
            let steps = netdiag::diagnose(
                &endpoint,
                DEFAULT_PORT,
                &DiagOptions::default(),
                &mut handshake,
            );
            cx.ev.net(NetEvent::Diagnosis { endpoint, steps });
        });
    }

    /// Terapkan `DiscoveryChange`; kembalikan `true` bila kandidat berubah. Iklan ber-`id8`
    /// milik sendiri dibuang (`DiscoveredPeer::is_self`). Iklan yang `id8`-nya cocok
    /// dengan peer tepercaya (`trusted_id8`: id8 -> DeviceId) menambah alamat ke
    /// `RouteBook` (`replace_source(.., Lan, ..)`); dial tetap dipaku sertifikat
    /// (`connect_trusted`), jadi `id8` yang tak terautentikasi tidak berbahaya.
    /// Hanya berlaku selama `BrowseLan` hidup (event terlambat setelah berhenti diabaikan).
    /// ponytail: `Removed` tidak mencabut alamat LAN dari `RouteBook` (alamat basi
    /// diganti `replace_source` pada penampakan berikutnya atau diusir batas 8).
    pub fn apply_lan_change(
        &mut self,
        change: DiscoveryChange,
        trusted_id8: &BTreeMap<String, DeviceId>,
    ) -> bool {
        if self.browse.is_none() {
            return false;
        }
        let seen_id8 = match &change {
            DiscoveryChange::Upsert(found) => {
                if found.is_self(&self.own_id8) {
                    return false;
                }
                found.id8.clone()
            }
            DiscoveryChange::Removed(_) => None,
        };
        let changed = self.lan.apply(change);
        if let Some(id8) = seen_id8 {
            if let Some(&peer) = trusted_id8.get(&id8) {
                self.refresh_lan_routes(peer, &id8);
            }
        }
        changed
    }

    /// Tautkan rute LAN yang sudah ditemukan ketika peer baru dipercaya.
    pub fn refresh_lan_routes(&mut self, peer: DeviceId, id8: &str) {
        let targets: Vec<_> = self
            .lan
            .iter()
            .filter(|found| found.id8.as_deref() == Some(id8))
            .flat_map(|found| found.addresses.iter().map(|a| RouteTarget::Ip(*a)))
            .collect();
        if !targets.is_empty() {
            self.routes.replace_source(peer, RouteSource::Lan, targets);
        }
    }

    /// Simpan status Tailscale lalu (hanya bila `Running`) isi rute `Tailscale` tiap peer
    /// tepercaya (urutan coba LAN -> manual -> Tailscale -> BLE dari `RouteBook`).
    ///
    /// Pencocokan node tailnet dengan peer TIDAK dipercaya dari keluaran CLI (nama node
    /// dikendalikan pihak lain). Node "terikat" ke peer hanya bila IP tailnet-nya adalah rute
    /// yang SUDAH berhasil diautentikasi untuk peer itu (`last_ok`/rute aktif: sesi TLS dengan
    /// sertifikat ter-pin, dial atau masuk). Peer terikat mendapat satu target: IP itu. Peer
    /// belum terikat mendapat paling banyak `MAX_TAILSCALE_TARGETS` node online yang belum
    /// terikat ke peer lain (nama node sama dengan nama peer lebih dulu, sisanya bergilir tiap
    /// putaran); dial tetap `connect_trusted` (pin sertifikat), jadi node yang salah hanya
    /// gagal dial dan tidak pernah lolos sebagai peer.
    /// ponytail: tebakan port = port rute IP lain peer itu, cadangan `DEFAULT_PORT`.
    pub fn apply_tailscale(&mut self, status: TailscaleStatus) {
        let running = status.state == TailscaleState::Running;
        self.tailscale = Some(status);
        if running {
            self.sync_tailscale_routes();
        }
    }

    /// Alamat tailnet (IP atau nama MagicDNS) yang sudah diautentikasi untuk `peer`
    /// (lihat [`Net::apply_tailscale`]).
    fn tailscale_bound(&self, peer: DeviceId) -> Option<TailscaleBind> {
        [self.routes.last_ok(peer), self.routes.active_target(peer)]
            .into_iter()
            .flatten()
            .find_map(|t| match t {
                RouteTarget::Ip(a) if routes::is_tailscale_addr(a.ip()) => {
                    Some(TailscaleBind::Ip(a.ip()))
                }
                RouteTarget::Host { host, .. } => {
                    let norm = host.trim_end_matches('.').to_ascii_lowercase();
                    norm.ends_with(".ts.net")
                        .then_some(TailscaleBind::Dns(norm))
                }
                _ => None,
            })
    }

    fn port_hint(&self, peer: DeviceId) -> u16 {
        self.routes
            .attempt_order(peer)
            .iter()
            .find_map(|(t, _)| match t {
                RouteTarget::Ip(a) => Some(a.port()),
                RouteTarget::Host { port, .. } => Some(*port),
                RouteTarget::Ble(_) => None,
            })
            .unwrap_or(DEFAULT_PORT)
    }

    fn sync_tailscale_routes(&mut self) {
        let Some(status) = self.tailscale.as_ref() else {
            return;
        };
        let nodes: Vec<tailscale::TsNode> = status
            .peers
            .iter()
            .filter(|n| !n.ips.is_empty())
            .cloned()
            .collect();
        let pick = |n: &tailscale::TsNode| -> IpAddr {
            n.ips
                .iter()
                .copied()
                .find(IpAddr::is_ipv4)
                .unwrap_or(n.ips[0])
        };
        let trusted: Vec<(DeviceId, String)> = self
            .trust
            .snapshot()
            .iter()
            .map(|(id, tp)| (*id, tp.name.to_lowercase()))
            .collect();
        let bound: BTreeMap<DeviceId, TailscaleBind> = trusted
            .iter()
            .filter_map(|(id, _)| self.tailscale_bound(*id).map(|b| (*id, b)))
            .collect();
        let taken = |n: &tailscale::TsNode| bound.values().any(|b| b.matches_node(n));
        let round = self.ts_round;
        self.ts_round = self.ts_round.wrapping_add(1);
        let mut plan: Vec<(DeviceId, Vec<RouteTarget>, Option<bool>)> = Vec::new();
        for (id, name) in &trusted {
            let port = self.port_hint(*id);
            let own = bound.get(id).and_then(|b| {
                nodes.iter().find(|n| b.matches_node(n)).map(|n| {
                    let ip = match b {
                        TailscaleBind::Ip(ip) => *ip,
                        TailscaleBind::Dns(_) => pick(n),
                    };
                    (ip, n)
                })
            });
            let (targets, direct) = match own {
                Some((ip, n)) => (vec![RouteTarget::Ip(SocketAddr::new(ip, port))], n.direct),
                None => {
                    let named = |n: &tailscale::TsNode| {
                        n.display_name().to_lowercase() == *name
                            || n.dns_name.split('.').next() == Some(name.as_str())
                    };
                    let free: Vec<&tailscale::TsNode> =
                        nodes.iter().filter(|n| n.online && !taken(n)).collect();
                    let mut order: Vec<&tailscale::TsNode> =
                        free.iter().copied().filter(|n| named(n)).collect();
                    let rest: Vec<&tailscale::TsNode> =
                        free.iter().copied().filter(|n| !named(n)).collect();
                    if !rest.is_empty() {
                        let k = (round * routes::MAX_TAILSCALE_TARGETS) % rest.len();
                        order.extend(rest[k..].iter().chain(&rest[..k]));
                    }
                    let targets = order
                        .into_iter()
                        .take(routes::MAX_TAILSCALE_TARGETS)
                        .map(|n| RouteTarget::Ip(SocketAddr::new(pick(n), port)))
                        .collect();
                    (targets, None)
                }
            };
            plan.push((*id, targets, direct));
        }
        for (id, targets, direct) in plan {
            self.routes
                .replace_source(id, RouteSource::Tailscale, targets);
            if direct.is_some() {
                self.routes.set_tailscale_direct(id, direct);
            }
        }
    }

    /// `AppState.me.tailscale`.
    pub fn tailscale_view(&self) -> TailscaleView {
        self.tailscale.as_ref().map_or_else(
            || TailscaleView {
                state: TailscaleState::Unknown,
                addresses: Vec::new(),
                detail: None,
            },
            TailscaleStatus::view,
        )
    }

    /// `AppState.candidates` (LAN + Tailscale + BLE), `paired_hint` dari `trusted_id8`.
    pub fn candidates(&self, trusted_id8: &BTreeMap<String, DeviceId>) -> Vec<CandidateView> {
        let lan = self.lan.iter().map(|found| CandidateView {
            name: found.name.clone(),
            addresses: found
                .addresses
                .iter()
                .map(|a| RouteTarget::Ip(*a).to_string())
                .collect(),
            source: CandidateSource::Lan,
            paired_hint: found
                .id8
                .as_ref()
                .is_some_and(|id8| trusted_id8.contains_key(id8)),
            ble_id: None,
        });
        // `paired_hint` Tailscale: node yang IP/MagicDNS-nya sudah diautentikasi untuk peer tepercaya.
        let bound: Vec<String> = self
            .trust
            .snapshot()
            .keys()
            .filter_map(|id| self.tailscale_bound(*id))
            .map(|b| b.as_candidate_addr())
            .collect();
        let ts = self
            .tailscale
            .iter()
            .flat_map(TailscaleStatus::candidates)
            .map(|mut c| {
                c.paired_hint = c.addresses.iter().any(|a| bound.contains(a));
                c
            });
        let ble = self.ble_cands.iter().map(|c| {
            let known = RouteTarget::Ble(c.id.clone());
            CandidateView {
                name: c.name.clone(),
                addresses: Vec::new(),
                source: CandidateSource::Ble,
                paired_hint: trusted_id8.values().any(|peer| {
                    self.routes
                        .attempt_order(*peer)
                        .iter()
                        .any(|(t, _)| *t == known)
                }),
                ble_id: Some(c.id.clone()),
            }
        });
        lan.chain(ts).chain(ble).collect()
    }

    /// Hentikan semua thread dan soket (join dengan batas waktu). Idempoten.
    pub fn shutdown(&mut self) {
        self.down = true;
        self.stop_listeners();
        if let Some(stop) = self.browse.take() {
            stop.store(true, Ordering::SeqCst);
        }
        if let Some(stop) = self.ble_browse.take() {
            stop.store(true, Ordering::SeqCst);
            if let Some(ble) = &self.ble {
                ble.host.post(|t| {
                    let (tx, _rx) = mpsc::channel();
                    let _ = t.browse(false, tx);
                });
            }
        }
        if let Some(ble) = &self.ble {
            ble.close_all();
        }
        self.drop_advert();
        self.port = None;
    }
}

// ------------------------------------------------------------------ alur pairing (sisi aktor)

/// Pemetaan `pairing::CloseReason` -> K-5 `PairingClosedReason` (kewajiban WS-11 m-3):
/// `Expired->Expired`, `AttemptsExhausted->AttemptsExhausted`, `Paired->Paired`,
/// `Cancelled|Rejected|Failed->Closed`. Sebab "ditolak"/"gagal" disampaikan lewat
/// `PairingResult.why` ("rejected"/"expired"/"failed"/"target_window_closed"), bukan lewat `PairingView`.
pub(crate) fn closed_reason(reason: CloseReason) -> PairingClosedReason {
    match reason {
        CloseReason::Expired => PairingClosedReason::Expired,
        CloseReason::AttemptsExhausted => PairingClosedReason::AttemptsExhausted,
        CloseReason::Paired => PairingClosedReason::Paired,
        CloseReason::Cancelled | CloseReason::Rejected | CloseReason::Failed => {
            PairingClosedReason::Closed
        }
    }
}

/// Hasil pairing yang harus disimpan aktor.
#[derive(Clone, Debug)]
pub(crate) struct PairedPeer {
    pub attempt: u64,
    pub paired: Paired,
    /// Izin awal dari dialog (`ConfirmPairing.perms`), disimpan atomik bersama entri.
    pub perms: Perms,
    pub make_controller: bool,
    /// `true` di pemrakarsa (`PairWith`).
    pub initiator: bool,
    /// Alamat yang berhasil di-dial (pemrakarsa) untuk `PeerRecord.addresses`.
    pub dialed: Option<RouteTarget>,
}

/// Keluaran `PairingFlow` yang diterapkan aktor secara berurutan.
#[derive(Clone, Debug)]
pub(crate) enum PairingOut {
    /// `EngineEvent::PairingPrompt`. SAS tidak boleh masuk log.
    Prompt {
        attempt: u64,
        name: String,
        code: String,
        fingerprint: String,
        initiator: bool,
    },
    /// Simpan atomik: `TrustStore::insert` + `Store::save_peers` (peers dulu), lalu
    /// bila `make_controller` `Store::save_settings`. `paired.pending = true` ->
    /// entri bertanda `pending`.
    Paired(PairedPeer),
    /// `EngineEvent::PairingResult`.
    Result {
        attempt: u64,
        ok: bool,
        peer: Option<DeviceId>,
        why: Option<String>,
    },
    /// Jendela tertutup: aktor menutup `PairAcceptGate` dan menyegarkan `AppState.pairing`.
    WindowClosed(CloseReason),
    /// `AppState.pairing` berubah (kuota/status).
    Dirty,
}

/// Sisi jendela `PairingWindow` (penjawab): satu entri per sesi `pair/1` masuk.
struct InLink {
    link: PairLink,
    deadline: Option<Instant>,
    /// Terisi saat kode ditampilkan (pengenal untuk UI).
    attempt: Option<u64>,
    awaiting_decision: bool,
    decision: Option<(Perms, bool)>,
    /// `PairingOut::Paired` sudah dikeluarkan.
    reported: bool,
}

/// Pemrakarsa (`PairWith`): satu sekaligus.
struct OutLink {
    attempt: u64,
    deadline: Option<Instant>,
    target: Option<RouteTarget>,
    link: Option<PairLink>,
    pairing: Option<OutboundPairing>,
    awaiting_decision: bool,
    decision: Option<(Perms, bool)>,
    reported: bool,
}

/// Cara menutup satu sesi.
enum End {
    /// Putus sekarang (galat I/O, dibatalkan).
    Hard,
    /// Putus sekarang karena tenggat. Lawan hanya mengetahui EOF jika tidak ada Abort.
    TimedOut,
    /// TLS lawan menolak dengan `unknown_ca` saat jendela pemasangan tertutup.
    TargetClosed,
    /// Tuntaskan kiriman yang antre lalu tutup (selesai wajar).
    Graceful,
    /// Penghentian protokol: kirim `Abort` (bila lokal) lalu tutup.
    Abort(Abort),
}

impl End {
    fn io_failure(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::TimedOut,
            _ => Self::Hard,
        }
    }

    fn close_link(&self, link: &PairLink) {
        match self {
            Self::Hard | Self::TimedOut | Self::TargetClosed => link.close(),
            Self::Graceful => link.finish(),
            Self::Abort(abort) => match abort.to_send() {
                Some(msg) => {
                    link.send(vec![msg]);
                    link.finish();
                }
                None => link.close(),
            },
        }
    }

    fn reason(&self, prompted: bool) -> &'static str {
        match self {
            Self::TimedOut
            | Self::Abort(Abort {
                why: PairAbortReason::Timeout,
                ..
            }) if prompted => "expired",
            Self::Abort(Abort {
                why: PairAbortReason::UserRejected,
                ..
            }) => "rejected",
            Self::TargetClosed => "target_window_closed",
            _ => "failed",
        }
    }
}

#[derive(Clone, Copy)]
struct PairTimeouts {
    handshake: Duration,
    dialog: Duration,
    confirm: Duration,
}

/// Mesin alur pairing: membungkus `PairingWindow` (penjawab) dan satu
/// `OutboundPairing` (pemrakarsa), mengatur pekerja [`PairLink`], menegakkan
/// tenggat yang tidak dimiliki WS-11 (`pair_dialog_timeout`, `pair_confirm_timeout`,
/// tenggat jabat tangan sampai `Commit`), dan menyinkronkan `PairAcceptGate`.
///
/// Aturan yang ditegakkan (rujukan D-08 + kewajiban WS-11/WS-10 di papan):
/// * `open` -> `PairingWindow::open` lalu `gate.open_until(tenggat jendela)`; JANGAN
///   `gate.open()` tanpa tenggat. `close`, kedaluwarsa, 3 percobaan habis, atau
///   pairing sukses -> `gate.close()`.
/// * Aktor MENGGERAKKAN I/O: setelah tiap `step/decide` kirim `Progress.send` via
///   `PairLink::send` lalu `PairLink::read(tenggat)` kecuali sedang menunggu keputusan
///   pengguna (kode tampil) atau sesi `Done`.
/// * Tenggat: sampai `Commit` (penjawab) = `handshake_timeout`; kode tampil -> keputusan
///   = `pair_dialog_timeout`; setelah keputusan lokal -> `Confirm`/`ConfirmAck` =
///   `pair_confirm_timeout`; habis -> tutup link dan `PairingWindow::disconnected`
///   / `OutboundPairing::disconnected` (menghasilkan `Paired { pending: true }` bila
///   `Confirm` kedua sisi sudah bertukar).
/// * `PairMsg`, `CandidateView`, `Progress`, `SasCode` TIDAK pernah di-log (Debug
///   `SasCode` sudah tersamar; `PairMsg` tidak).
/// * Hanya satu pairing keluar sekaligus; `PairWith` kedua -> galat `Busy`
///   (`EngineError { code: "sibuk" }`).
pub(crate) struct PairingFlow {
    window: PairingWindow,
    gate: PairAcceptGate,
    fp_self: [u8; 32],
    name: String,
    rename_due: bool,
    outbound: Option<OutLink>,
    next_attempt: u64,
    inbound: BTreeMap<InboundId, InLink>,
    by_link: BTreeMap<PairLinkId, InboundId>,
    /// Keluaran yang muncul di luar pemanggilan yang mengembalikannya (mis. `view`/`open`);
    /// dikembalikan `tick` berikutnya. Selama tak kosong, `next_deadline` = sekarang.
    outbox: Vec<PairingOut>,
    gate_open: bool,
    last_state: Option<WindowState>,
    needs_poll: bool,
    clock: Option<Instant>,
    timeouts: PairTimeouts,
    rng: OsNonces,
}

impl PairingFlow {
    pub fn new(identity: &Identity, name: String, gate: PairAcceptGate) -> Self {
        let fp_self = identity.fingerprint();
        let defaults = NetTuning::default();
        PairingFlow {
            window: PairingWindow::new(fp_self, name.clone()),
            gate,
            fp_self,
            name,
            rename_due: false,
            outbound: None,
            next_attempt: 0,
            inbound: BTreeMap::new(),
            by_link: BTreeMap::new(),
            outbox: Vec::new(),
            gate_open: false,
            last_state: None,
            needs_poll: false,
            clock: None,
            timeouts: PairTimeouts {
                handshake: defaults.handshake_timeout,
                dialog: defaults.pair_dialog_timeout,
                confirm: defaults.pair_confirm_timeout,
            },
            rng: OsNonces,
        }
    }

    /// Tambahan: terapkan tenggat dari `NetTuning` (tes memakai nilai kecil). Tanpa
    /// pemanggilan ini berlaku nilai produksi (`NetTuning::default()`).
    pub fn set_tuning(&mut self, tuning: &NetTuning) {
        self.timeouts = PairTimeouts {
            handshake: tuning.handshake_timeout,
            dialog: tuning.pair_dialog_timeout,
            confirm: tuning.pair_confirm_timeout,
        };
    }

    /// Nama lokal berubah (dipakai `Commit`/`Nonce`); berlaku di jendela berikutnya.
    pub fn set_name(&mut self, name: String) {
        self.name = name;
        self.rename_due = true;
    }

    /// Penghitung `attempt` untuk `PairWith`/prompt (monoton dari 1).
    pub fn next_attempt(&mut self) -> u64 {
        self.next_attempt += 1;
        self.next_attempt
    }

    /// `OpenPairing` (aksi eksplisit). `Err(argumen_tidak_valid)` bila ada kandidat
    /// menunggu keputusan (`OpenError::CandidateWaiting`, F-8).
    pub fn open(&mut self, now: Instant) -> Result<(), EngineError> {
        self.clock = Some(now);
        if self.rename_due
            && self.inbound.is_empty()
            && matches!(self.window.state(now), WindowState::Closed(_))
        {
            self.window = PairingWindow::new(self.fp_self, self.name.clone());
            self.rename_due = false;
        }
        self.window.open(now).map_err(|_| {
            EngineError::new(
                codes::INVALID_ARGUMENT,
                "A pairing request is waiting for a response.",
            )
        })?;
        // Gerbang transport dibuka SAMPAI tenggat jendela (K30-16), bukan tanpa batas.
        if let WindowState::Open { until, .. } = self.window.state(now) {
            self.gate.open_until(until);
            self.gate_open = true;
        }
        self.last_state = None;
        // `PairingWindow::open` mengantre `Abort Busy` untuk sesi lama; `tick` memprosesnya.
        self.needs_poll = true;
        Ok(())
    }

    /// `ClosePairing`: `Cancelled`. Mengembalikan keluaran (mis. `WindowClosed`).
    pub fn close(&mut self, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        self.window.close(now);
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    /// `PairWith`: catat percobaan keluar yang menunggu koneksi (`attempt`).
    pub fn expect_outbound(&mut self, attempt: u64, now: Instant) -> Result<(), EngineError> {
        self.clock = Some(now);
        if self.outbound.is_some() {
            return Err(EngineError::new(
                ERR_BUSY,
                "Another outgoing pairing attempt is in progress.",
            ));
        }
        self.outbound = Some(OutLink {
            attempt,
            deadline: now.checked_add(PAIR_DIAL_BUDGET),
            target: None,
            link: None,
            pairing: None,
            awaiting_decision: false,
            decision: None,
            reported: false,
        });
        Ok(())
    }

    /// Event dari pekerja pairing.
    pub fn on_net(&mut self, ev: PairNetEvent, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        match ev {
            PairNetEvent::Inbound {
                link,
                peer_cert,
                exporter,
                ..
            } => self.on_inbound(link, peer_cert, exporter, now),
            PairNetEvent::Outbound {
                attempt,
                link,
                peer_cert,
                exporter,
                target,
            } => self.on_outbound(attempt, link, peer_cert, exporter, target, now),
            PairNetEvent::OutboundFailed { attempt, error } => {
                if self.outbound.as_ref().is_some_and(|o| o.attempt == attempt) {
                    self.end_outbound(if error.unknown_ca {
                        End::TargetClosed
                    } else {
                        End::Hard
                    });
                }
            }
            PairNetEvent::Io { link, io } => self.on_io(link, io, now),
        }
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    /// `ConfirmPairing`. `accept = false` -> `decide(false)` (Abort `UserRejected`).
    /// `attempt` tak dikenal -> `Err(argumen_tidak_valid)`.
    pub fn confirm(
        &mut self,
        attempt: u64,
        accept: bool,
        perms: Perms,
        make_controller: bool,
        now: Instant,
    ) -> Result<Vec<PairingOut>, EngineError> {
        self.clock = Some(now);
        let unknown = || EngineError::new(codes::INVALID_ARGUMENT, "Unknown pairing attempt.");
        let decision = Some((perms, make_controller));
        let inbound_id = self
            .inbound
            .iter()
            .find(|(_, il)| il.attempt == Some(attempt) && il.awaiting_decision)
            .map(|(id, _)| *id);
        if let Some(id) = inbound_id {
            match self.window.decide(id, accept, now) {
                Ok(progress) => {
                    if let Some(il) = self.inbound.get_mut(&id) {
                        il.decision = decision;
                        il.awaiting_decision = false;
                    }
                    self.on_inbound_progress(id, progress, now);
                }
                Err(abort) => self.end_inbound(id, now, End::Abort(abort)),
            }
        } else if self
            .outbound
            .as_ref()
            .is_some_and(|o| o.attempt == attempt && o.awaiting_decision)
        {
            let outcome = self
                .outbound
                .as_mut()
                .and_then(|o| o.pairing.as_mut())
                .map(|p| p.decide(accept, now));
            match outcome {
                Some(Ok(progress)) => {
                    if let Some(o) = self.outbound.as_mut() {
                        o.decision = decision;
                        o.awaiting_decision = false;
                    }
                    self.on_outbound_progress(progress, now);
                }
                Some(Err(abort)) => self.end_outbound(End::Abort(abort)),
                None => return Err(unknown()),
            }
        } else {
            return Err(unknown());
        }
        self.sync(now);
        Ok(std::mem::take(&mut self.outbox))
    }

    /// Tenggat: `PairingWindow::poll`, tenggat dialog/konfirmasi/jabat tangan.
    pub fn tick(&mut self, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        self.needs_poll = false;
        self.sync(now);
        let due: Vec<InboundId> = self
            .inbound
            .iter()
            .filter(|(_, il)| il.deadline.is_some_and(|d| d <= now))
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.end_inbound(id, now, End::TimedOut);
        }
        if self
            .outbound
            .as_ref()
            .is_some_and(|o| o.deadline.is_some_and(|d| d <= now))
        {
            self.end_outbound(End::TimedOut);
        }
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        if self.needs_poll || !self.outbox.is_empty() {
            return self.clock;
        }
        self.inbound
            .values()
            .filter_map(|il| il.deadline)
            .chain(self.outbound.as_ref().and_then(|o| o.deadline))
            .chain(self.window.next_deadline())
            .min()
    }

    /// `AppState.pairing`. `unix_ms_now` = jam dinding mesin untuk `open_until`.
    pub fn view(&mut self, now: Instant, unix_ms_now: u64) -> PairingView {
        self.clock = Some(now);
        self.sync(now);
        match self.window.state(now) {
            WindowState::Open {
                until,
                attempts_left,
            } => PairingView {
                open_until: Some(
                    unix_ms_now
                        .saturating_add(until.saturating_duration_since(now).as_millis() as u64),
                ),
                attempts_left,
                closed_reason: None,
            },
            WindowState::Closed(reason) => PairingView {
                open_until: None,
                attempts_left: 0,
                closed_reason: reason.map(closed_reason),
            },
        }
    }

    pub fn lifecycle_busy(&self) -> bool {
        self.gate_open || self.outbound.is_some() || !self.inbound.is_empty()
    }

    /// Tutup semua link dan jendela (`Shutdown`).
    pub fn shutdown(&mut self) {
        let now = Instant::now();
        for il in self.inbound.values() {
            il.link.close();
        }
        self.inbound.clear();
        self.by_link.clear();
        if let Some(link) = self.outbound.take().and_then(|o| o.link) {
            link.close();
        }
        self.window.close(now);
        self.gate.close();
        self.gate_open = false;
        self.outbox.clear();
    }

    // ---- internal ----

    fn on_inbound(
        &mut self,
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        now: Instant,
    ) {
        match self.window.accept(peer_cert, exporter, now, &mut self.rng) {
            Err(abort) => {
                // Jendela tertutup/penuh/sertifikat buruk: `Abort` lalu tutup anggun.
                if let Some(msg) = abort.to_send() {
                    link.send(vec![msg]);
                }
                link.finish();
            }
            Ok(id) => {
                // Sampai `Commit`: tenggat jabat tangan 2 detik (K30-17).
                link.read(self.timeouts.handshake);
                self.by_link.insert(link.id, id);
                self.inbound.insert(
                    id,
                    InLink {
                        link,
                        deadline: now.checked_add(self.timeouts.handshake),
                        attempt: None,
                        awaiting_decision: false,
                        decision: None,
                        reported: false,
                    },
                );
            }
        }
    }

    fn on_outbound(
        &mut self,
        attempt: u64,
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        target: Option<RouteTarget>,
        now: Instant,
    ) {
        if !self.outbound.as_ref().is_some_and(|o| o.attempt == attempt) {
            link.close();
            return;
        }
        match OutboundPairing::new(
            peer_cert,
            exporter,
            self.fp_self,
            self.name.clone(),
            &mut self.rng,
        ) {
            Ok((pairing, commit)) => {
                link.send(vec![commit]);
                link.read(self.timeouts.handshake);
                if let Some(o) = self.outbound.as_mut() {
                    o.link = Some(link);
                    o.pairing = Some(pairing);
                    o.target = target;
                    o.deadline = now.checked_add(self.timeouts.handshake);
                }
            }
            Err(_) => {
                link.close();
                self.end_outbound(End::Hard);
            }
        }
    }

    fn on_io(&mut self, link: PairLinkId, io: PairIo, now: Instant) {
        if let Some(&id) = self.by_link.get(&link) {
            match io {
                PairIo::Msg(msg) => match self.window.step(id, msg, now) {
                    Ok(progress) => self.on_inbound_progress(id, progress, now),
                    Err(abort) => self.end_inbound(id, now, End::Abort(abort)),
                },
                PairIo::Failed(kind) => self.end_inbound(id, now, End::io_failure(kind)),
                PairIo::TargetClosed => self.end_inbound(id, now, End::Hard),
            }
            return;
        }
        let ours = self
            .outbound
            .as_ref()
            .and_then(|o| o.link.as_ref())
            .is_some_and(|l| l.id == link);
        if !ours {
            return;
        }
        match io {
            PairIo::Msg(msg) => {
                let outcome = self
                    .outbound
                    .as_mut()
                    .and_then(|o| o.pairing.as_mut())
                    .map(|p| p.step(msg, now));
                match outcome {
                    Some(Ok(progress)) => self.on_outbound_progress(progress, now),
                    Some(Err(abort)) => self.end_outbound(End::Abort(abort)),
                    None => self.end_outbound(End::Hard),
                }
            }
            PairIo::Failed(kind) => self.end_outbound(End::io_failure(kind)),
            PairIo::TargetClosed => self.end_outbound(End::TargetClosed),
        }
    }

    fn on_inbound_progress(&mut self, id: InboundId, progress: pairing::Progress, now: Instant) {
        let pairing::Progress {
            send,
            prompt,
            paired,
        } = progress;
        if let Some(view) = prompt {
            let attempt = self.next_attempt();
            if let Some(il) = self.inbound.get_mut(&id) {
                il.attempt = Some(attempt);
                il.awaiting_decision = true;
                il.deadline = now.checked_add(self.timeouts.dialog);
            }
            self.outbox.push(PairingOut::Prompt {
                attempt,
                name: view.name,
                code: view.code.digits(),
                fingerprint: fp_hex(&view.fingerprint),
                initiator: view.initiator,
            });
        }
        let Some(il) = self.inbound.get_mut(&id) else {
            return;
        };
        if !send.is_empty() {
            il.link.send(send);
        }
        if let Some(paired) = paired {
            let attempt = il.attempt;
            let decision = il.decision;
            il.reported = true;
            let attempt = attempt.unwrap_or_else(|| self.next_attempt());
            self.emit_paired(attempt, paired, decision, false, None);
            self.end_inbound(id, now, End::Graceful);
            return;
        }
        if il.awaiting_decision {
            il.link.watch();
            return;
        }
        let timeout = if il.decision.is_some() {
            self.timeouts.confirm
        } else {
            self.timeouts.handshake
        };
        il.deadline = now.checked_add(timeout);
        il.link.read(timeout);
    }

    fn on_outbound_progress(&mut self, progress: pairing::Progress, now: Instant) {
        let pairing::Progress {
            send,
            prompt,
            paired,
        } = progress;
        let Some(o) = self.outbound.as_mut() else {
            return;
        };
        let attempt = o.attempt;
        if let Some(view) = prompt {
            o.awaiting_decision = true;
            o.deadline = now.checked_add(self.timeouts.dialog);
            self.outbox.push(PairingOut::Prompt {
                attempt,
                name: view.name,
                code: view.code.digits(),
                fingerprint: fp_hex(&view.fingerprint),
                initiator: view.initiator,
            });
        }
        let Some(o) = self.outbound.as_mut() else {
            return;
        };
        if let (Some(link), false) = (&o.link, send.is_empty()) {
            link.send(send);
        }
        if let Some(paired) = paired {
            o.reported = true;
            let (decision, target) = (o.decision, o.target.clone());
            self.emit_paired(attempt, paired, decision, true, target);
            self.end_outbound(End::Graceful);
            return;
        }
        if o.awaiting_decision {
            if let Some(link) = &o.link {
                link.watch();
            }
            return;
        }
        let timeout = if o.decision.is_some() {
            self.timeouts.confirm
        } else {
            self.timeouts.handshake
        };
        o.deadline = now.checked_add(timeout);
        if let Some(link) = &o.link {
            link.read(timeout);
        }
    }

    fn emit_paired(
        &mut self,
        attempt: u64,
        paired: Paired,
        decision: Option<(Perms, bool)>,
        initiator: bool,
        dialed: Option<RouteTarget>,
    ) {
        let (perms, make_controller) = decision.unwrap_or_default();
        let peer = paired.fingerprint;
        self.outbox.push(PairingOut::Paired(PairedPeer {
            attempt,
            paired,
            perms,
            make_controller,
            initiator,
            dialed,
        }));
        self.outbox.push(PairingOut::Result {
            attempt,
            ok: true,
            peer: Some(peer),
            why: None,
        });
        self.outbox.push(PairingOut::Dirty);
    }

    fn emit_failed(&mut self, attempt: u64, why: &str) {
        self.outbox.push(PairingOut::Result {
            attempt,
            ok: false,
            peer: None,
            why: Some(why.to_owned()),
        });
        self.outbox.push(PairingOut::Dirty);
    }

    /// Akhiri satu sesi masuk. `PairingWindow::disconnected` SELALU dipanggil (membebaskan
    /// slot dan menghasilkan `Paired { pending }` bila `Confirm` sudah bertukar).
    fn end_inbound(&mut self, id: InboundId, now: Instant, how: End) {
        let Some(il) = self.inbound.remove(&id) else {
            return;
        };
        self.by_link.remove(&il.link.id);
        how.close_link(&il.link);
        match self.window.disconnected(id, now) {
            Some(paired) => {
                let attempt = il.attempt.unwrap_or_else(|| self.next_attempt());
                self.emit_paired(attempt, paired, il.decision, false, None);
            }
            None if !il.reported => {
                if let Some(attempt) = il.attempt {
                    self.emit_failed(attempt, how.reason(true));
                }
            }
            None => {}
        }
    }

    /// Akhiri pairing keluar (K30-20: koneksinya ditutup engine sendiri).
    fn end_outbound(&mut self, how: End) {
        let Some(mut o) = self.outbound.take() else {
            return;
        };
        if let Some(link) = &o.link {
            how.close_link(link);
        }
        match o.pairing.as_mut().and_then(OutboundPairing::disconnected) {
            Some(paired) => self.emit_paired(o.attempt, paired, o.decision, true, o.target.take()),
            None if !o.reported => self.emit_failed(
                o.attempt,
                how.reason(o.awaiting_decision || o.decision.is_some()),
            ),
            None => {}
        }
    }

    /// Selaraskan dengan `PairingWindow`: penghentian antre, gerbang transport, dan
    /// `Dirty`/`WindowClosed`. Gerbang tertutup begitu jendela tertutup (kedaluwarsa,
    /// percobaan habis, dibatalkan, atau berpasangan).
    fn sync(&mut self, now: Instant) {
        for (id, abort) in self.window.poll(now) {
            self.end_inbound(id, now, End::Abort(abort));
        }
        let state = self.window.state(now);
        match state {
            WindowState::Open { until, .. } => {
                if !self.gate_open {
                    self.gate.open_until(until);
                    self.gate_open = true;
                }
            }
            WindowState::Closed(reason) => {
                if self.gate_open {
                    self.gate.close();
                    self.gate_open = false;
                    self.outbox.push(PairingOut::WindowClosed(
                        reason.unwrap_or(CloseReason::Cancelled),
                    ));
                }
            }
        }
        if self.last_state != Some(state) {
            self.last_state = Some(state);
            self.outbox.push(PairingOut::Dirty);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_max_and_resets() {
        let cfg = BackoffCfg {
            min: Duration::from_millis(100),
            max: Duration::from_millis(350),
        };
        let mut b = Backoff::new(cfg);
        let t0 = Instant::now();
        assert!(b.due(t0));
        assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(100));
        assert!(!b.due(t0));
        assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(200));
        assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(350));
        assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(350));
        assert_eq!(b.failures(), 4);
        b.reset();
        assert!(b.due(t0));
        assert_eq!(b.failures(), 0);
        assert_eq!(b.next_at(), None);
    }

    #[test]
    fn backoff_does_not_overflow_after_many_failures() {
        let mut b = Backoff::new(BackoffCfg::default());
        let t0 = Instant::now();
        for _ in 0..200 {
            b.on_failure(t0);
        }
        assert_eq!(b.next_at(), Some(t0 + Duration::from_secs(60)));
    }

    #[test]
    fn inbound_route_kind_from_remote_address() {
        let lo = classify_inbound("127.0.0.1:5000".parse().unwrap());
        assert_eq!(lo.kind, RouteKind::Loopback);
        assert_eq!(lo.class, RouteClass::Fast);
        let lan = classify_inbound("192.168.1.5:5000".parse().unwrap());
        assert_eq!(lan.kind, RouteKind::Lan);
        assert_eq!(lan.class, RouteClass::Fast);
        let ts = classify_inbound("100.101.102.103:5000".parse().unwrap());
        assert_eq!(ts.kind, RouteKind::Tailscale);
        assert_eq!(ts.class, RouteClass::Slow);
    }

    #[test]
    fn pairing_close_reasons_map_per_papan() {
        use PairingClosedReason as P;
        assert_eq!(closed_reason(CloseReason::Expired), P::Expired);
        assert_eq!(
            closed_reason(CloseReason::AttemptsExhausted),
            P::AttemptsExhausted
        );
        assert_eq!(closed_reason(CloseReason::Paired), P::Paired);
        for r in [
            CloseReason::Cancelled,
            CloseReason::Rejected,
            CloseReason::Failed,
        ] {
            assert_eq!(closed_reason(r), P::Closed);
        }
    }

    // ------------------------------------------------------------ tes WS-30 sub-tugas 2 dan 3

    use crate::discovery::DiscoveredPeer;
    use crate::engine::Ev;
    use crate::proto::{MAX_PART_BYTES, MAX_PART_BYTES_SLOW};
    use crate::trust::TrustedPeer;
    use std::io::Read;

    const WAIT: Duration = Duration::from_secs(5);

    fn loopback() -> NetTuning {
        NetTuning {
            bind: BindMode::Loopback,
            advertise: false,
            tailscale_auto: None,
            ..NetTuning::default()
        }
    }

    struct Side {
        id: Arc<Identity>,
        trust: TrustStore,
        gate: PairAcceptGate,
        net: Net,
        rx: Receiver<Ev>,
    }

    impl Side {
        fn new(tuning: NetTuning) -> Side {
            let id = Arc::new(Identity::generate().expect("identitas uji"));
            let trust = TrustStore::new();
            let gate = PairAcceptGate::default();
            let (ev, rx) = EvTx::channel();
            let net = Net::new(NetInit {
                identity: id.clone(),
                trust: trust.clone(),
                gate: gate.clone(),
                advert_name: "uji".into(),
                own_id8: "00000000".into(),
                tuning,
                ev,
            });
            Side {
                id,
                trust,
                gate,
                net,
                rx,
            }
        }

        fn device(&self) -> DeviceId {
            self.id.fingerprint()
        }

        fn trusts(&self, other: &Side) {
            let peer = TrustedPeer::new(other.id.certificate().clone(), "peer", Perms::default())
                .expect("sertifikat uji");
            self.trust.insert(peer);
        }

        fn listen(&mut self) -> SocketAddr {
            let port = self.net.set_listening(true, 0).expect("mendengar");
            SocketAddr::from(([127, 0, 0, 1], port))
        }
    }

    fn next_net(rx: &Receiver<Ev>, wait: Duration) -> Option<NetEvent> {
        let end = Instant::now() + wait;
        loop {
            let left = end.checked_duration_since(Instant::now())?;
            match rx.recv_timeout(left) {
                Ok(Ev::Net(event)) => return Some(event),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    fn dial_trusted(from: &Side, to: &Side, addr: SocketAddr, channel: Channel) -> Connection {
        let stream = TcpStream::connect(addr).expect("tcp");
        connect_trusted(
            stream,
            &from.id,
            &from.trust,
            to.device(),
            channel,
            Duration::from_secs(2),
        )
        .expect("jabat tangan")
    }

    #[test]
    fn rate_limiter_caps_burst_per_address_and_resets_after_window() {
        let mut limiter = RateLimiter::new(3, Duration::from_secs(10));
        let t0 = Instant::now();
        let a: IpAddr = "192.168.1.5".parse().unwrap();
        let b: IpAddr = "192.168.1.6".parse().unwrap();
        for _ in 0..3 {
            assert!(limiter.allow(a, t0));
        }
        assert!(!limiter.allow(a, t0), "koneksi ke-4 dalam jendela ditolak");
        assert!(limiter.allow(b, t0), "alamat lain tidak terpengaruh");
        assert!(!limiter.allow(a, t0 + Duration::from_secs(9)));
        assert!(
            limiter.allow(a, t0 + Duration::from_secs(10)),
            "jendela baru"
        );
        let mut one = RateLimiter::new(1, Duration::from_secs(10));
        assert!(one.allow("10.0.0.1".parse().unwrap(), t0));
        assert!(
            !one.allow("::ffff:10.0.0.1".parse().unwrap(), t0),
            "v4-mapped = alamat v4 yang sama"
        );
    }

    #[test]
    fn handshake_slots_cap_at_eight_and_release() {
        let slots = Slots::new(8);
        let mut held: Vec<_> = (0..8).map(|_| slots.try_acquire().expect("slot")).collect();
        assert!(slots.try_acquire().is_none(), "ke-9 ditolak");
        held.pop();
        let again = slots.try_acquire();
        assert!(again.is_some(), "slot yang dilepas bisa dipakai lagi");
        assert!(slots.try_acquire().is_none());
    }

    #[test]
    fn bind_on_shares_one_port_and_marks_v6_only() {
        let (listeners, port) = bind_on(Ipv4Addr::LOCALHOST, Some(Ipv6Addr::LOCALHOST), 0).unwrap();
        assert_ne!(port, 0);
        assert_eq!(listeners[0].local_addr().unwrap().port(), port);
        match listeners.get(1) {
            Some(v6) => {
                assert_eq!(v6.local_addr().unwrap().port(), port);
                assert!(socket2::SockRef::from(v6).only_v6().unwrap());
            }
            None => eprintln!("IPv6 loopback tidak tersedia: jatuh ke IPv4 saja (sah)"),
        }
        let (only4, _) = bind_on(Ipv4Addr::LOCALHOST, None, 0).unwrap();
        assert_eq!(only4.len(), 1);
    }

    #[test]
    fn listening_is_idempotent_and_off_refuses_new_connections() {
        let mut s = Side::new(loopback());
        let port = s.net.set_listening(true, 0).unwrap();
        assert_ne!(port, 0);
        assert_eq!(s.net.listening_port(), Some(port));
        assert_eq!(s.net.set_listening(true, 0).unwrap(), port);
        assert_eq!(s.net.set_listening(true, port).unwrap(), port);
        TcpStream::connect(("127.0.0.1", port)).expect("menerima");
        s.net.set_listening(false, 0).unwrap();
        assert_eq!(s.net.listening_port(), None);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        let again = s.net.set_listening(true, 0).unwrap();
        assert_ne!(again, 0);
        s.net.shutdown();
        s.net.shutdown();
        assert!(s.net.set_listening(true, 0).is_err(), "setelah shutdown");
    }

    #[test]
    fn silent_peers_hold_at_most_eight_slots_and_hit_the_deadline() {
        let mut s = Side::new(NetTuning {
            handshake_timeout: Duration::from_millis(600),
            ..loopback()
        });
        let addr = s.listen();
        let started = Instant::now();
        let mut conns: Vec<TcpStream> = (0..9)
            .map(|_| TcpStream::connect(addr).expect("tcp"))
            .collect();
        thread::sleep(Duration::from_millis(200));
        let mut byte = [0u8; 1];
        // Ke-9 dijatuhkan segera (kuota 8); 8 pertama masih ditahan (lawan diam).
        conns[8]
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        match conns[8].read(&mut byte) {
            Ok(0) => {}
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            other => panic!("sambungan ke-9 harus ditutup, dapat {other:?}"),
        }
        conns[0]
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let held = conns[0].read(&mut byte);
        assert!(
            matches!(&held, Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)),
            "sambungan pertama masih ditahan: {held:?}"
        );
        // Tenggat jabat tangan menutup lawan diam.
        for conn in conns.iter_mut().take(8) {
            conn.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            loop {
                match conn.read(&mut byte) {
                    Ok(_) => break,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        assert!(
                            started.elapsed() < Duration::from_millis(2500),
                            "tenggat tidak ditegakkan"
                        );
                    }
                    Err(_) => break,
                }
            }
        }
        assert!(
            started.elapsed() >= Duration::from_millis(500),
            "ditutup sebelum tenggat"
        );
        // Utas pekerja melepas SlotGuard sesaat setelah menutup soket; beri waktu singkat agar deterministik di Windows.
        let deadline = Instant::now() + Duration::from_millis(500);
        while s.net.slots.used.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.net.slots.used.load(Ordering::SeqCst), 0, "slot dilepas");
        assert!(next_net(&s.rx, Duration::from_millis(50)).is_none());
    }

    #[test]
    fn data_opener_is_read_within_deadline_and_sorted_by_channel() {
        let mut s = Side::new(NetTuning {
            handshake_timeout: Duration::from_millis(600),
            ..loopback()
        });
        let c = Side::new(loopback());
        s.trusts(&c);
        c.trusts(&s);
        let addr = s.listen();

        let _control = dial_trusted(&c, &s, addr, Channel::Control);
        match next_net(&s.rx, WAIT) {
            Some(NetEvent::Incoming { peer, remote, .. }) => {
                assert_eq!(peer, c.device());
                assert!(remote.ip().is_loopback());
            }
            _ => panic!("harus Incoming"),
        }

        let mut data = dial_trusted(&c, &s, addr, Channel::Data);
        data.send_data_offer([7; 16]).unwrap();
        match next_net(&s.rx, WAIT) {
            Some(NetEvent::DataConn { peer, offer, .. }) => {
                assert_eq!(peer, c.device(), "peer dari koneksi itu sendiri (K30-01)");
                assert_eq!(offer, [7; 16]);
            }
            _ => panic!("harus DataConn"),
        }

        // Tanpa pembuka sah dalam tenggat: tidak ada event, koneksi dibuang.
        let _silent = dial_trusted(&c, &s, addr, Channel::Data);
        assert!(next_net(&s.rx, Duration::from_millis(1200)).is_none());

        // Klien tak dikenal server: tidak pernah menjadi event.
        let stranger = Side::new(loopback());
        stranger.trusts(&s);
        let mut intruder = dial_trusted(&stranger, &s, addr, Channel::Data);
        let _ = intruder.send_data_offer([1; 16]);
        assert!(next_net(&s.rx, Duration::from_millis(900)).is_none());
    }

    fn first_ping(conn: &mut Connection) {
        let payload = msg_frame(&Message::Ping { n: 7 }).unwrap();
        conn.write_frame(&payload).unwrap();
    }

    #[test]
    fn control_dial_returns_first_message_and_remote() {
        let mut a = Side::new(loopback());
        let mut b = Side::new(loopback());
        a.trusts(&b);
        b.trusts(&a);
        let addr = a.listen();
        b.net.restore_addresses(a.device(), &[addr.to_string()]);
        b.net.dial_control(a.device());
        let Some(NetEvent::Incoming { mut conn, peer, .. }) = next_net(&a.rx, WAIT) else {
            panic!("harus Incoming");
        };
        assert_eq!(peer, b.device());
        first_ping(&mut conn);
        match next_net(&b.rx, WAIT) {
            Some(NetEvent::Dialed {
                peer,
                target,
                first,
                remote,
                ..
            }) => {
                assert_eq!(peer, a.device());
                assert_eq!(target, RouteTarget::Ip(addr));
                assert_eq!(remote, Some(addr));
                assert_eq!(first, Message::Ping { n: 7 });
            }
            _ => panic!("harus Dialed"),
        }
    }

    #[test]
    fn rejected_certificate_surfaces_unknown_ca() {
        let mut a = Side::new(loopback());
        let mut b = Side::new(loopback());
        b.trusts(&a); // a TIDAK mempercayai b
        let addr = a.listen();
        b.net.restore_addresses(a.device(), &[addr.to_string()]);
        b.net.dial_control(a.device());
        match next_net(&b.rx, WAIT) {
            Some(NetEvent::DialFailed { peer, errors }) => {
                assert_eq!(peer, a.device());
                assert_eq!(errors.len(), 1);
                assert!(errors[0].1.unknown_ca, "{:?}", errors[0].1);
                b.net.note_dial_failed(peer, &errors);
            }
            _ => panic!("harus DialFailed"),
        }
        // Tanpa alamat sama sekali: gagal tanpa galat per alamat.
        b.net.dial_control([9; 32]);
        match next_net(&b.rx, WAIT) {
            Some(NetEvent::DialFailed { errors, .. }) => assert!(errors.is_empty()),
            _ => panic!("harus DialFailed"),
        }
    }

    /// alert `unknown_ca` polos sebelum server terverifikasi (penyerang di rute)
    /// tidak boleh ditandai `unknown_ca` (yang akan menghapus entri `pending`).
    #[test]
    fn plaintext_unknown_ca_before_server_auth_is_not_trusted() {
        use std::io::{Read, Write};
        let a = Side::new(loopback());
        let mut b = Side::new(loopback());
        b.trusts(&a);
        let fake = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = fake.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = fake.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf); // ClientHello
            s.write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x30])
                .unwrap();
            thread::sleep(Duration::from_millis(200));
        });
        b.net.restore_addresses(a.device(), &[addr.to_string()]);
        b.net.dial_control(a.device());
        match next_net(&b.rx, WAIT) {
            Some(NetEvent::DialFailed { peer, errors }) => {
                assert_eq!(peer, a.device());
                assert_eq!(errors.len(), 1);
                assert!(!errors[0].1.unknown_ca, "{:?}", errors[0].1);
            }
            _ => panic!("harus DialFailed"),
        }
        server.join().unwrap();
    }

    fn ts_status(nodes: &[(&str, &str, bool)]) -> TailscaleStatus {
        let peers: Vec<String> = nodes
            .iter()
            .enumerate()
            .map(|(i, (name, ip, online))| {
                format!(
                    r#""n{i}":{{"HostName":"{name}","TailscaleIPs":["{ip}"],"Online":{online}}}"#
                )
            })
            .collect();
        let json = format!(
            r#"{{"BackendState":"Running","Self":{{"HostName":"saya","TailscaleIPs":["100.64.0.1"],"Online":true}},"Peer":{{{}}}}}"#,
            peers.join(",")
        );
        tailscale::parse_status(json.as_bytes()).expect("status tiruan")
    }

    fn ts_targets(net: &Net, peer: DeviceId) -> Vec<RouteTarget> {
        net.routes
            .attempt_order(peer)
            .into_iter()
            .filter(|(_, s)| *s == RouteSource::Tailscale)
            .map(|(t, _)| t)
            .collect()
    }

    /// peer dipasangkan lewat LAN/manual; alamat itu gagal; probe Tailscale
    /// (tiruan) memberi node tailnet -> dial berikutnya berhasil lewat tailnet, dengan
    /// sertifikat ter-pin, lalu node itu terikat ke peer (rute tunggal + `paired_hint`).
    #[test]
    fn lan_fails_then_dial_succeeds_via_tailnet_and_binds_the_node() {
        let mut a = Side::new(loopback());
        let mut b = Side::new(loopback());
        a.trusts(&b);
        b.trusts(&a);
        let live = a.listen();
        // Alamat "LAN" lama yang kini mati (port yang sama, IP lain tidak menjawab).
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);
        b.net
            .restore_addresses(a.device(), &[dead_addr.to_string()]);
        let ts_ip: IpAddr = "100.101.102.103".parse().unwrap();
        test_remap::set(SocketAddr::new(ts_ip, dead_addr.port()), live);
        // Node lain yang juga menjalankan Tetituts (sertifikat berbeda) dicoba lebih dulu:
        // pin sertifikat menolaknya, dial lanjut ke node berikutnya.
        let mut c = Side::new(loopback());
        let impostor = c.listen();
        let other: IpAddr = "100.101.102.104".parse().unwrap();
        test_remap::set(SocketAddr::new(other, dead_addr.port()), impostor);
        b.net.apply_tailscale(ts_status(&[
            ("aaa-lain", "100.101.102.104", true),
            ("alfa", "100.101.102.103", true),
            ("mati", "100.101.102.105", false),
        ]));
        let order = b.net.routes.attempt_order(a.device());
        assert_eq!(order[0], (RouteTarget::Ip(dead_addr), RouteSource::Manual));
        let ts = ts_targets(&b.net, a.device());
        assert_eq!(
            ts,
            vec![
                RouteTarget::Ip(SocketAddr::new(other, dead_addr.port())),
                RouteTarget::Ip(SocketAddr::new(ts_ip, dead_addr.port())),
            ],
            "hanya node online; urutan setelah manual"
        );
        b.net.dial_control(a.device());
        let Some(NetEvent::Incoming { mut conn, peer, .. }) = next_net(&a.rx, WAIT) else {
            panic!("harus Incoming");
        };
        assert_eq!(peer, b.device());
        first_ping(&mut conn);
        let target = match next_net(&b.rx, WAIT) {
            Some(NetEvent::Dialed { peer, target, .. }) => {
                assert_eq!(peer, a.device());
                target
            }
            _ => panic!("harus Dialed lewat tailnet"),
        };
        assert_eq!(
            target,
            RouteTarget::Ip(SocketAddr::new(ts_ip, dead_addr.port()))
        );
        b.net.note_connected(a.device(), Some(&target), None);
        // Probe berikutnya: node terikat = satu-satunya target Tailscale peer itu.
        b.net.apply_tailscale(ts_status(&[
            ("aaa-lain", "100.101.102.104", true),
            ("alfa", "100.101.102.103", true),
        ]));
        assert_eq!(ts_targets(&b.net, a.device()), vec![target.clone()]);
        let cands = b.net.candidates(&BTreeMap::new());
        let hint = |ip: &str| {
            cands
                .iter()
                .find(|c| c.addresses.first().map(String::as_str) == Some(ip))
                .map(|c| c.paired_hint)
        };
        assert_eq!(hint("100.101.102.103"), Some(true));
        assert_eq!(hint("100.101.102.104"), Some(false));
        // Tailscale tidak berjalan: rute tidak diubah.
        let mut stopped = ts_status(&[]);
        stopped.state = TailscaleState::Stopped;
        b.net.apply_tailscale(stopped);
        assert_eq!(ts_targets(&b.net, a.device()), vec![target]);
    }

    /// node yang terikat ke peer lain tidak ditawarkan ke peer belum terikat; node
    /// bernama sama dengan peer didahulukan.
    #[test]
    fn unbound_peers_skip_nodes_bound_to_other_peers_and_prefer_matching_names() {
        let mut b = Side::new(loopback());
        let a = Side::new(loopback());
        let c = Side::new(loopback());
        b.trusts(&a);
        b.trusts(&c);
        let a_ts: SocketAddr = "100.70.0.1:24832".parse().unwrap();
        b.net
            .restore_addresses(a.device(), &[format!("last:{a_ts}")]);
        let c_name = b.trust.get(&c.device()).unwrap().name.to_lowercase();
        b.net.apply_tailscale(ts_status(&[
            ("x1", "100.70.0.9", true),
            ("x2", "100.70.0.1", true),
            (c_name.as_str(), "100.70.0.5", true),
        ]));
        assert_eq!(ts_targets(&b.net, a.device()), vec![RouteTarget::Ip(a_ts)]);
        let for_c = ts_targets(&b.net, c.device());
        assert_eq!(
            for_c,
            vec![
                RouteTarget::Ip("100.70.0.5:24832".parse().unwrap()),
                RouteTarget::Ip("100.70.0.9:24832".parse().unwrap()),
            ]
        );
    }

    #[test]
    fn magicdns_bound_peer_updates_tailscale_direct_and_paired_hint() {
        let mut b = Side::new(loopback());
        let a = Side::new(loopback());
        b.trusts(&a);
        let magic = RouteTarget::Host {
            host: "hype-r.tailnet.ts.net".into(),
            port: DEFAULT_PORT,
        };
        b.net.add_manual(a.device(), magic.clone());
        b.net.note_connected(a.device(), Some(&magic), None);
        assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Slow));

        let status = tailscale::TailscaleStatus {
            state: TailscaleState::Running,
            self_node: None,
            peers: vec![tailscale::TsNode {
                host_name: "hype-r".into(),
                dns_name: "hype-r.tailnet.ts.net".into(),
                ips: vec!["100.70.0.42".parse().unwrap()],
                online: true,
                os: "windows".into(),
                direct: Some(true),
            }],
            detail: None,
        };
        b.net.apply_tailscale(status);
        assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Fast));
        let cands = b.net.candidates(&BTreeMap::new());
        assert_eq!(cands.len(), 1);
        assert!(cands[0].paired_hint);
    }

    #[test]
    fn reject_incoming_delivers_bye_as_first_message() {
        let mut a = Side::new(loopback());
        let mut b = Side::new(loopback());
        a.trusts(&b);
        b.trusts(&a);
        let addr = a.listen();
        b.net.restore_addresses(a.device(), &[addr.to_string()]);
        b.net.dial_control(a.device());
        let Some(NetEvent::Incoming { conn, .. }) = next_net(&a.rx, WAIT) else {
            panic!("harus Incoming");
        };
        a.net.reject_incoming(conn, ByeReason::Duplicate);
        match next_net(&b.rx, WAIT) {
            Some(NetEvent::Dialed { first, .. }) => {
                assert_eq!(
                    first,
                    Message::Bye {
                        why: ByeReason::Duplicate
                    }
                );
            }
            _ => panic!("harus Dialed dengan Bye"),
        }
    }

    #[test]
    fn data_dialer_picks_route_at_open_and_binds_to_the_control_session() {
        let mut a = Side::new(loopback());
        let mut b = Side::new(loopback());
        a.trusts(&b);
        b.trusts(&a);
        let addr = a.listen();
        b.net.restore_addresses(a.device(), &[addr.to_string()]);
        b.net.dial_control(a.device());
        let Some(NetEvent::Incoming { mut conn, .. }) = next_net(&a.rx, WAIT) else {
            panic!("harus Incoming");
        };
        first_ping(&mut conn);
        let Some(NetEvent::Dialed {
            conn: dialed,
            target,
            ..
        }) = next_net(&b.rx, WAIT)
        else {
            panic!("harus Dialed");
        };
        let nb_a = conn.into_nonblocking().unwrap();
        let nb_b = dialed.into_nonblocking().unwrap();
        let dialer = b
            .net
            .data_dialer(a.device(), nb_b.binding.clone(), RouteClass::Fast)
            .expect("dialer dibuat tanpa memeriksa rute");
        // Belum ada rute aktif: open gagal (BUKAN dialer None) dan tanpa dial.
        assert_eq!(
            dialer.open([5; 16]).err().map(|e| e.kind()),
            Some(io::ErrorKind::NotConnected)
        );
        b.net.note_connected(a.device(), Some(&target), None);
        let opener = thread::spawn(move || dialer.open([5; 16]));
        let Some(NetEvent::DataConn {
            peer,
            offer,
            conn: mut data_a,
        }) = next_net(&a.rx, WAIT)
        else {
            panic!("harus DataConn");
        };
        assert_eq!((peer, offer), (b.device(), [5; 16]));
        data_a.bind_data_with(&nb_a.binding, offer).unwrap();
        let mut data_b = opener.join().unwrap().expect("open berhasil");
        data_b.write_frame(b"halo").unwrap();
        assert_eq!(data_a.read_frame().unwrap(), b"halo");
        // Koneksi kendali putus: rute dilupakan, open berikutnya gagal.
        b.net.note_disconnected(a.device(), None);
        let again = b
            .net
            .data_dialer(a.device(), nb_b.binding.clone(), RouteClass::Fast)
            .unwrap();
        assert!(again.open([6; 16]).is_err());
    }

    #[test]
    fn route_class_and_mux_config_follow_the_active_route() {
        let s = &mut Side::new(loopback());
        let peer = [9; 32];
        assert_eq!(s.net.mux_config(peer).part_bytes, MAX_PART_BYTES);
        let ts: SocketAddr = "100.101.102.103:5000".parse().unwrap();
        s.net.note_connected(peer, None, Some(ts));
        assert_eq!(
            s.net.active_route(peer),
            Some(PeerRoute {
                kind: RouteKind::Tailscale,
                class: RouteClass::Slow
            })
        );
        assert_eq!(s.net.route_class(peer), Some(RouteClass::Slow));
        let slow = s.net.mux_config(peer);
        assert_eq!(slow.part_bytes, MAX_PART_BYTES_SLOW);
        assert_eq!(
            slow.send_buffer_bytes,
            MuxConfig::for_route(RouteClass::Slow).send_buffer_bytes
        );
        assert_ne!(slow.part_bytes, MuxConfig::default().part_bytes);
        for remote in [
            "127.0.0.1:1",
            "192.168.1.5:1",
            "100.64.0.9:1",
            "[fd7a:115c:a1e0::5]:1",
        ] {
            let remote: SocketAddr = remote.parse().unwrap();
            s.net.note_connected(peer, None, Some(remote));
            assert_eq!(s.net.active_route(peer), Some(classify_inbound(remote)));
        }
        s.net.note_disconnected(peer, None);
        assert_eq!(s.net.active_route(peer), None);
        assert_eq!(s.net.mux_config(peer).part_bytes, MAX_PART_BYTES);
    }

    #[test]
    fn addresses_persist_in_canonical_forms_per_device() {
        let mut s = Side::new(loopback());
        let (peer, other) = ([1; 32], [2; 32]);
        s.net.restore_addresses(
            peer,
            &[
                "10.0.0.5:24832".to_owned(),
                "last:192.168.1.9:24832".to_owned(),
                "bukan alamat".to_owned(),
            ],
        );
        let mut saved = s.net.persisted_addresses(peer);
        saved.sort();
        assert_eq!(saved, ["10.0.0.5:24832", "last:192.168.1.9:24832"]);
        let mut again = Side::new(loopback());
        again.net.restore_addresses(peer, &saved);
        let mut round = again.net.persisted_addresses(peer);
        round.sort();
        assert_eq!(round, saved, "simpan-muat tidak menumpuk");
        // BLE: bentuk kanonis ble://<id> (hanya last_ok yang diingat).
        let ble = RouteTarget::Ble("abc".into());
        s.net.add_manual(other, ble.clone());
        s.net.note_connected(other, Some(&ble), None);
        assert_eq!(s.net.persisted_addresses(other), ["last:ble://abc"]);
        s.net.forget(other);
        assert!(s.net.persisted_addresses(other).is_empty());
        assert!(
            s.net.persisted_addresses(peer).len() == 2,
            "peer lain tak terpengaruh"
        );
    }

    fn found(fullname: &str, addr: &str, id8: Option<&str>) -> DiscoveredPeer {
        DiscoveredPeer {
            fullname: fullname.into(),
            name: fullname.split('.').next().unwrap().into(),
            addresses: vec![addr.parse().unwrap()],
            id8: id8.map(str::to_owned),
        }
    }

    #[test]
    fn lan_changes_skip_own_advert_and_unify_addresses_per_device() {
        let mut s = Side::new(loopback());
        let peer = [4; 32];
        let trusted: BTreeMap<String, DeviceId> = [("aabbccdd".to_owned(), peer)].into();
        let upsert = |p| DiscoveryChange::Upsert(p);
        // Tanpa BrowseLan, perubahan terlambat diabaikan.
        assert!(!s.net.apply_lan_change(
            upsert(found("a._t.", "192.168.1.9:24832", Some("aabbccdd"))),
            &trusted
        ));
        s.net.browse = Some(Arc::new(AtomicBool::new(false)));
        // Iklan milik sendiri (own_id8 = 00000000) dibuang.
        assert!(!s.net.apply_lan_change(
            upsert(found("self._t.", "192.168.1.2:24832", Some("00000000"))),
            &trusted
        ));
        assert!(s.net.candidates(&trusted).is_empty());
        // Dua iklan satu id8 -> dua alamat pada DeviceId yang sama.
        assert!(s.net.apply_lan_change(
            upsert(found("a._t.", "192.168.1.9:24832", Some("aabbccdd"))),
            &trusted
        ));
        assert!(s.net.apply_lan_change(
            upsert(found("b._t.", "10.1.1.1:24832", Some("aabbccdd"))),
            &trusted
        ));
        let order: Vec<RouteTarget> = s
            .net
            .routes
            .attempt_order(peer)
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert_eq!(order.len(), 2);
        assert!(order.contains(&RouteTarget::Ip("192.168.1.9:24832".parse().unwrap())));
        assert!(order.contains(&RouteTarget::Ip("10.1.1.1:24832".parse().unwrap())));
        // id8 yang tak dikenal tidak menyentuh RouteBook.
        assert!(s.net.apply_lan_change(
            upsert(found("c._t.", "10.9.9.9:24832", Some("11111111"))),
            &trusted
        ));
        assert!(s.net.routes.attempt_order([5; 32]).is_empty());
        let cands = s.net.candidates(&trusted);
        assert_eq!(cands.len(), 3);
        assert_eq!(cands.iter().filter(|c| c.paired_hint).count(), 2);
        assert!(cands.iter().all(|c| c.source == CandidateSource::Lan));
        assert!(s
            .net
            .apply_lan_change(DiscoveryChange::Removed("c._t.".into()), &trusted));
        s.net.browse_lan(false).unwrap();
        assert!(
            s.net.candidates(&trusted).is_empty(),
            "berhenti membuang kandidat"
        );
    }

    #[test]
    fn ninth_manual_address_is_refused_without_evicting() {
        let mut s = Side::new(loopback());
        let peer = [3; 32];
        let addr = |i: u8| RouteTarget::Ip(format!("10.0.0.{i}:24832").parse().unwrap());
        for i in 0..8 {
            s.net.try_add_manual(peer, addr(i)).unwrap();
        }
        let err = s.net.try_add_manual(peer, addr(99)).unwrap_err();
        assert_eq!(err.code, "alamat_manual_penuh");
        assert_eq!(err.code, ERR_MANUAL_FULL);
        s.net
            .try_add_manual(peer, addr(0))
            .expect("alamat yang sudah ada tetap sah");
        s.net.add_manual(peer, addr(99));
        let saved = s.net.persisted_addresses(peer);
        assert_eq!(saved.len(), 8);
        assert!(
            saved.contains(&"10.0.0.0:24832".to_owned()),
            "tertua tidak diusir"
        );
        assert!(!saved.contains(&"10.0.0.99:24832".to_owned()));
        s.net
            .try_add_manual([8; 32], addr(99))
            .expect("peer lain punya kuota sendiri");
    }

    #[test]
    fn ble_and_malformed_endpoints_are_refused_early() {
        let mut s = Side::new(loopback());
        let ble = s
            .net
            .start_pair_outbound(&Endpoint::Ble("x".into()), 1)
            .unwrap_err();
        assert_eq!(ble.code, codes::NOT_AVAILABLE);
        let bad = s
            .net
            .start_pair_outbound(&Endpoint::Ip("bukan host!!".into()), 2)
            .unwrap_err();
        assert_eq!(bad.code, codes::INVALID_ARGUMENT);
        assert_eq!(
            s.net.browse_ble(true).unwrap_err().code,
            codes::NOT_AVAILABLE
        );
        assert_eq!(s.net.tailscale_view().state, TailscaleState::Unknown);
    }

    #[test]
    fn ble_remote_marker_is_never_a_real_remote() {
        assert_eq!(ble_remote_id(ble_remote(7)), Some(7));
        for real in ["127.0.0.1:5", "192.168.1.5:7", "[::1]:7"] {
            assert_eq!(ble_remote_id(real.parse().unwrap()), None, "{real}");
        }
    }

    #[test]
    fn ble_inbound_session_records_a_slow_ble_route_without_any_address() {
        let mut s = Side::new(loopback());
        let fake = crate::testkit::FakeBle::new();
        s.net.attach_ble(fake.transport("sisi"));
        let peer = [9; 32];
        s.net.note_connected(peer, None, Some(ble_remote(3)));
        let route = s.net.active_route(peer).expect("rute aktif");
        assert_eq!(
            (route.kind, route.class),
            (RouteKind::Ble, RouteClass::Slow)
        );
        assert!(s.net.persisted_addresses(peer).is_empty());
        s.net.note_disconnected(peer, None);
        assert_eq!(s.net.active_route(peer), None);
    }

    #[test]
    fn ble_dials_last_when_ip_targets_exist() {
        let t = |s: &str| RouteTarget::Ble(s.into());
        let ip = |s: &str| RouteTarget::Ip(s.parse().unwrap());
        let mut order = vec![
            (t("x"), RouteSource::Ble),
            (ip("10.0.0.2:1"), RouteSource::Lan),
            (t("y"), RouteSource::Ble),
            (ip("10.0.0.3:1"), RouteSource::Manual),
        ];
        ble_last(&mut order);
        let got: Vec<_> = order.into_iter().map(|(t, _)| t).collect();
        assert_eq!(got, [ip("10.0.0.2:1"), ip("10.0.0.3:1"), t("x"), t("y")]);
        // Hanya BLE: urutan tak berubah.
        let mut only = vec![(t("b"), RouteSource::Ble), (t("a"), RouteSource::Ble)];
        ble_last(&mut only);
        assert_eq!(only[0].0, t("b"));
    }

    /// review-WS-74-ulang-1 N-2: pemanggil `ble_last` di `dial_control`. Rute `last_ok` BLE yang
    /// HIDUP (tujuan mengiklankan) tetap dicoba sesudah alamat IP.
    #[test]
    fn dial_control_tries_ip_before_a_remembered_ble_route() {
        let fake = crate::testkit::FakeBle::new();
        let mut a = Side::new(loopback());
        let mut b = Side::new(loopback());
        a.net.attach_ble(fake.transport("a")); // kandidat "fake-ble-0"
        b.net.attach_ble(fake.transport("b"));
        a.trusts(&b);
        b.trusts(&a);
        let addr = a.listen(); // juga mengiklankan BLE
        thread::sleep(Duration::from_millis(200));
        let ble = RouteTarget::Ble("fake-ble-0".into());
        b.net.try_add_manual(a.device(), ble.clone()).unwrap();
        b.net.add_manual(a.device(), RouteTarget::Ip(addr));
        assert_eq!(
            b.net.routes.attempt_order(a.device())[0].0,
            ble,
            "prasyarat: last_ok BLE di depan"
        );
        b.net.dial_control(a.device());
        let mut conn = loop {
            match next_net(&a.rx, WAIT) {
                Some(NetEvent::Incoming { conn, .. }) => break conn,
                Some(_) => {}
                None => panic!("harus Incoming"),
            }
        };
        first_ping(&mut conn);
        let target = loop {
            match next_net(&b.rx, WAIT) {
                Some(NetEvent::Dialed { target, .. }) => break target,
                Some(_) => {}
                None => panic!("harus Dialed"),
            }
        };
        assert_eq!(target, RouteTarget::Ip(addr), "BLE didial lebih dulu");
    }

    #[test]
    fn silent_ble_pipes_never_take_ip_handshake_slots() {
        let mut s = Side::new(NetTuning {
            ble_handshake_timeout: Duration::from_secs(3),
            ..loopback()
        });
        let fake = crate::testkit::FakeBle::new();
        let other = fake.transport("lain");
        s.net.attach_ble(fake.transport("sisi"));
        let addr = s.listen();
        // `set_listening` mem-post `advertise(true)` secara asinkron; beri waktu singkat agar siap.
        let mut pipes = Vec::new();
        for _ in 0..(BLE_HANDSHAKE_SLOTS + 6) {
            let deadline = Instant::now() + Duration::from_secs(1);
            let pipe = loop {
                match other.connect("fake-ble-1") {
                    Ok(p) => break p,
                    Err(e)
                        if e.kind() == io::ErrorKind::ConnectionRefused
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("pipa BLE diam: {e:?}"),
                }
            };
            pipes.push(pipe);
        }
        thread::sleep(Duration::from_millis(300));
        let ble_used = s
            .net
            .ble
            .as_ref()
            .unwrap()
            .slots
            .used
            .load(Ordering::SeqCst);
        assert_eq!(
            ble_used, BLE_HANDSHAKE_SLOTS,
            "BLE dibatasi slotnya sendiri"
        );
        assert_eq!(s.net.slots.used.load(Ordering::SeqCst), 0, "slot IP utuh");
        // Delapan sambungan TCP diam semuanya diterima (kuota IP penuh tersedia).
        let mut conns: Vec<TcpStream> = (0..8)
            .map(|_| TcpStream::connect(addr).expect("tcp"))
            .collect();
        thread::sleep(Duration::from_millis(200));
        let mut byte = [0u8; 1];
        let last = &mut conns[7];
        last.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(
            matches!(last.read(&mut byte), Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)),
            "TCP ke-8 harus ditahan (diterima), bukan ditutup"
        );
        assert_eq!(s.net.slots.used.load(Ordering::SeqCst), 8);
        drop(pipes);
    }

    #[test]
    fn ble_browse_lists_advertisers_and_stops_cleanly() {
        let mut s = Side::new(loopback());
        let fake = crate::testkit::FakeBle::new();
        let other = fake.transport("lain");
        s.net.attach_ble(fake.transport("sisi"));
        let (tx, _rx) = mpsc::channel();
        other.advertise(true, tx).expect("iklan lawan");
        s.net.browse_ble(true).expect("browse");
        let found = loop {
            match next_net(&s.rx, WAIT) {
                Some(NetEvent::BleFound(c)) => break c,
                Some(_) => {}
                None => panic!("kandidat BLE tidak datang"),
            }
        };
        assert!(s.net.apply_ble_found(found.clone()));
        assert!(
            !s.net.apply_ble_found(found.clone()),
            "kandidat sama = tak berubah"
        );
        let cands = s.net.candidates(&BTreeMap::new());
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].source, CandidateSource::Ble);
        assert_eq!(cands[0].ble_id.as_deref(), Some(found.id.as_str()));
        assert!(cands[0].addresses.is_empty());
        s.net.browse_ble(false).expect("berhenti");
        assert!(s.net.candidates(&BTreeMap::new()).is_empty());
        // Id yang bukan `ble://<id>` sah dibuang (spasi).
        s.net.browse_ble(true).expect("browse lagi");
        let bad = BleCandidate {
            id: "ada spasi".into(),
            name: "x".into(),
            rssi: None,
        };
        assert!(!s.net.apply_ble_found(bad));
    }

    #[test]
    fn pair_frames_over_the_cap_are_rejected_before_decode() {
        let mut s = Side::new(loopback());
        let c = Side::new(loopback());
        let addr = s.listen();
        s.gate.open_until(Instant::now() + Duration::from_secs(10));
        let (mut conn, _cert) = connect_pairing(
            TcpStream::connect(addr).unwrap(),
            &c.id,
            Duration::from_secs(2),
        )
        .unwrap();
        let Some(NetEvent::Pair(PairNetEvent::Inbound { link, .. })) = next_net(&s.rx, WAIT) else {
            panic!("harus Pair::Inbound");
        };
        link.read(Duration::from_secs(2));
        conn.write_frame(&encode_pair(&PairMsg::Confirm).unwrap())
            .unwrap();
        match next_net(&s.rx, WAIT) {
            Some(NetEvent::Pair(PairNetEvent::Io {
                io: PairIo::Msg(PairMsg::Confirm),
                ..
            })) => {}
            _ => panic!("pesan sah harus lolos"),
        }
        link.read(Duration::from_secs(2));
        conn.write_frame(&vec![0u8; MAX_PAIR_MSG_BYTES + 1])
            .unwrap();
        match next_net(&s.rx, WAIT) {
            Some(NetEvent::Pair(PairNetEvent::Io {
                io: PairIo::Failed(kind),
                ..
            })) => assert_eq!(kind, io::ErrorKind::InvalidData),
            _ => panic!("frame terlalu besar harus gagal"),
        }
    }

    // ---- alur pairing ujung ke ujung (dua `Net` + dua `PairingFlow`, tanpa aktor engine)

    #[derive(Default)]
    struct Log {
        codes: Vec<String>,
        /// (attempt, initiator) tiap prompt, untuk keputusan yang ditunda.
        prompts: Vec<(u64, bool)>,
        paired: Vec<PairedPeer>,
        results: Vec<(bool, Option<String>)>,
        closed: Vec<CloseReason>,
    }

    /// `decide`: `Some(accept)` = jawab prompt segera; `None` = biarkan menunggu.
    fn absorb(flow: &mut PairingFlow, outs: Vec<PairingOut>, decide: Option<bool>, log: &mut Log) {
        let mut queue: VecDeque<PairingOut> = outs.into();
        while let Some(out) = queue.pop_front() {
            match out {
                PairingOut::Prompt {
                    attempt,
                    code,
                    initiator,
                    ..
                } => {
                    log.codes.push(code);
                    log.prompts.push((attempt, initiator));
                    if let Some(accept) = decide {
                        let more = flow
                            .confirm(attempt, accept, Perms::default(), initiator, Instant::now())
                            .expect("confirm");
                        queue.extend(more);
                    }
                }
                PairingOut::Paired(p) => log.paired.push(p),
                PairingOut::Result { ok, why, .. } => log.results.push((ok, why)),
                PairingOut::WindowClosed(reason) => log.closed.push(reason),
                PairingOut::Dirty => {}
            }
        }
    }

    struct Pair {
        a: Side,
        b: Side,
        fa: PairingFlow,
        fb: PairingFlow,
        la: Log,
        lb: Log,
        addr: SocketAddr,
    }

    impl Pair {
        /// `a` menjawab (jendela terbuka), `b` memulai `PairWith`.
        fn start(tuning: NetTuning) -> Pair {
            Self::start_with(tuning, true)
        }

        fn start_with(tuning: NetTuning, open: bool) -> Pair {
            let mut a = Side::new(tuning.clone());
            let b = Side::new(tuning.clone());
            let addr = a.listen();
            let mut fa = PairingFlow::new(&a.id, "Alfa".into(), a.gate.clone());
            let mut fb = PairingFlow::new(&b.id, "Beta".into(), b.gate.clone());
            fa.set_tuning(&tuning);
            fb.set_tuning(&tuning);
            let mut p = Pair {
                a,
                b,
                fa,
                fb,
                la: Log::default(),
                lb: Log::default(),
                addr,
            };
            let now = Instant::now();
            if open {
                p.fa.open(now).expect("buka jendela");
                assert!(p.a.gate.is_open(), "gerbang dibuka bersama jendela");
            }
            let attempt = p.fb.next_attempt();
            assert_eq!(attempt, 1);
            p.fb.expect_outbound(attempt, now).unwrap();
            assert_eq!(
                p.fb.expect_outbound(2, now).unwrap_err().code,
                ERR_BUSY,
                "satu pairing keluar sekaligus"
            );
            p.b.net
                .start_pair_outbound(&Endpoint::Ip(addr.to_string()), attempt)
                .unwrap();
            p
        }

        /// Pompa event sampai `done` benar atau 10 detik habis.
        fn run(&mut self, da: Option<bool>, db: Option<bool>, done: impl Fn(&Pair) -> bool) {
            let end = Instant::now() + Duration::from_secs(10);
            while !done(self) {
                assert!(Instant::now() < end, "pairing tidak selesai");
                let now = Instant::now();
                if self.fa.next_deadline().is_some_and(|d| d <= now) {
                    let outs = self.fa.tick(now);
                    absorb(&mut self.fa, outs, da, &mut self.la);
                }
                if self.fb.next_deadline().is_some_and(|d| d <= now) {
                    let outs = self.fb.tick(now);
                    absorb(&mut self.fb, outs, db, &mut self.lb);
                }
                while let Ok(ev) = self.a.rx.try_recv() {
                    if let Ev::Net(NetEvent::Pair(pe)) = ev {
                        let outs = self.fa.on_net(pe, Instant::now());
                        absorb(&mut self.fa, outs, da, &mut self.la);
                    }
                }
                while let Ok(ev) = self.b.rx.try_recv() {
                    if let Ev::Net(NetEvent::Pair(pe)) = ev {
                        let outs = self.fb.on_net(pe, Instant::now());
                        absorb(&mut self.fb, outs, db, &mut self.lb);
                    }
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn pairing_flow_pairs_two_devices_end_to_end() {
        let mut p = Pair::start(loopback());
        p.run(Some(true), Some(true), |p| {
            !p.la.paired.is_empty() && !p.lb.paired.is_empty()
        });
        assert_eq!(p.la.codes.len(), 1);
        assert_eq!(
            p.la.codes, p.lb.codes,
            "kedua sisi melihat kode SAS yang sama"
        );
        let (pa, pb) = (&p.la.paired[0], &p.lb.paired[0]);
        assert_eq!(pa.paired.fingerprint, p.b.device());
        assert_eq!(pb.paired.fingerprint, p.a.device());
        assert!(!pa.paired.pending && !pb.paired.pending);
        assert!(!pa.initiator && pb.initiator);
        assert!(pb.make_controller && !pa.make_controller);
        assert_eq!(pb.dialed, Some(RouteTarget::Ip(p.addr)));
        assert_eq!(pa.dialed, None);
        assert!(p.la.results.contains(&(true, None)));
        assert!(p.lb.results.contains(&(true, None)));
        // Berpasangan menutup jendela dan gerbang transport (K30-16).
        assert!(!p.a.gate.is_open());
        let view = p.fa.view(Instant::now(), 1_000);
        assert_eq!(view.closed_reason, Some(PairingClosedReason::Paired));
        assert_eq!(view.open_until, None);
        // Sesi dan link dibersihkan; pairing keluar baru boleh dimulai.
        assert!(p.fa.inbound.is_empty());
        p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
        p.fa.shutdown();
        p.fb.shutdown();
    }

    #[test]
    fn pairing_flow_reports_rejection_by_the_responder() {
        let mut p = Pair::start(loopback());
        p.run(Some(false), Some(true), |p| {
            !p.la.results.is_empty() && !p.lb.results.is_empty()
        });
        assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
        assert_eq!(
            p.la.results.last(),
            Some(&(false, Some("rejected".to_owned())))
        );
        assert_eq!(
            p.lb.results.last(),
            Some(&(false, Some("rejected".to_owned())))
        );
        assert!(!p.a.gate.is_open(), "penolakan menutup jendela (D-08)");
        p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
    }

    /// jendela pemasangan tujuan belum dibuka -> pemrakarsa mendapat alasan
    /// khusus, bukan "failed".
    #[test]
    fn pairing_to_a_closed_window_reports_target_window_closed() {
        let mut p = Pair::start_with(loopback(), false);
        p.run(None, Some(true), |p| !p.lb.results.is_empty());
        assert!(p.lb.paired.is_empty() && p.lb.codes.is_empty());
        assert_eq!(
            p.lb.results.last(),
            Some(&(false, Some("target_window_closed".to_owned())))
        );
        assert!(p.la.results.is_empty(), "tujuan tidak melihat apa pun");
        p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
    }

    #[test]
    fn pairing_flow_gives_up_when_nobody_decides() {
        let mut p = Pair::start(NetTuning {
            pair_dialog_timeout: Duration::from_secs(5),
            ..loopback()
        });
        p.run(None, None, prompts_shown);
        // Kedua aktor melihat tenggat dialog sebelum menerima EOF dari lawan.
        let now = Instant::now() + Duration::from_secs(5);
        let a = p.fa.tick(now);
        absorb(&mut p.fa, a, None, &mut p.la);
        let b = p.fb.tick(now);
        absorb(&mut p.fb, b, None, &mut p.lb);
        assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
        assert_eq!(p.la.results, [(false, Some("expired".to_owned()))]);
        assert_eq!(p.lb.results, [(false, Some("expired".to_owned()))]);
        assert!(p.fa.inbound.is_empty(), "sesi masuk dibebaskan");
        p.fb.expect_outbound(2, Instant::now())
            .expect("koneksi keluar ditutup sendiri");
    }

    #[test]
    fn pairing_window_expiry_reports_the_reason_to_both_dialogs() {
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let now = Instant::now() + pairing::PAIRING_WINDOW;
        let a = p.fa.tick(now);
        absorb(&mut p.fa, a, None, &mut p.la);
        p.run(None, None, |p| !p.lb.results.is_empty());
        assert!(p.la.closed.contains(&CloseReason::Expired));
        assert_eq!(p.la.results, [(false, Some("expired".to_owned()))]);
        assert_eq!(p.lb.results, [(false, Some("expired".to_owned()))]);
        assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
    }

    /// K30-P10: dialog lawan harus tertutup segera, jauh sebelum tenggat dialog
    /// (bawaan 120 s) bila satu sisi menolak atau koneksinya hilang.
    const P10_BUDGET: Duration = Duration::from_secs(4);

    fn prompts_shown(p: &Pair) -> bool {
        !p.la.prompts.is_empty() && !p.lb.prompts.is_empty()
    }

    #[test]
    fn rejection_by_the_initiator_closes_the_responder_dialog_at_once() {
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let t0 = Instant::now();
        let (attempt, _) = p.lb.prompts[0];
        let outs =
            p.fb.confirm(attempt, false, Perms::default(), false, Instant::now())
                .unwrap();
        absorb(&mut p.fb, outs, None, &mut p.lb);
        p.run(None, None, |p| !p.la.results.is_empty());
        assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
        assert_eq!(
            p.la.results.last(),
            Some(&(false, Some("rejected".to_owned())))
        );
        assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
        assert!(p.fa.inbound.is_empty(), "sesi masuk dibebaskan");
    }

    #[test]
    fn rejection_by_the_responder_closes_the_initiator_dialog_at_once() {
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let t0 = Instant::now();
        let (attempt, _) = p.la.prompts[0];
        let outs =
            p.fa.confirm(attempt, false, Perms::default(), false, Instant::now())
                .unwrap();
        absorb(&mut p.fa, outs, None, &mut p.la);
        p.run(None, None, |p| !p.lb.results.is_empty());
        assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
        assert_eq!(
            p.lb.results.last(),
            Some(&(false, Some("rejected".to_owned())))
        );
        assert!(p.lb.paired.is_empty() && p.la.paired.is_empty());
        p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
    }

    #[test]
    fn peer_connection_loss_closes_the_responder_dialog() {
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let t0 = Instant::now();
        p.fb.shutdown();
        p.run(None, None, |p| !p.la.results.is_empty());
        assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
        assert_eq!(
            p.la.results.last(),
            Some(&(false, Some("failed".to_owned())))
        );
        assert!(p.la.paired.is_empty());
        assert!(p.fa.inbound.is_empty(), "sesi masuk dibebaskan");
    }

    #[test]
    fn peer_connection_loss_closes_the_initiator_dialog() {
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let t0 = Instant::now();
        p.fa.shutdown();
        p.run(None, None, |p| !p.lb.results.is_empty());
        assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
        assert_eq!(
            p.lb.results.last(),
            Some(&(false, Some("failed".to_owned())))
        );
        assert!(p.lb.paired.is_empty());
        p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
    }

    #[test]
    fn early_peer_confirm_is_kept_until_the_local_decision() {
        // B menyetujui lebih dulu (Confirm terkirim); A masih membuka dialog dan
        // mengamati koneksi. Confirm itu tidak boleh hilang saat A menyetujui.
        let mut p = Pair::start(loopback());
        p.run(None, Some(true), prompts_shown);
        // Beri kesempatan pengamat A menerima Confirm (benar dengan ataupun tanpa
        // pengamatan dini; ini hanya menajamkan jalur "tertahan").
        let settle = Instant::now() + Duration::from_millis(250);
        p.run(None, Some(true), |_| Instant::now() >= settle);
        assert!(
            p.la.results.is_empty() && p.la.paired.is_empty(),
            "A masih menunggu"
        );
        let (attempt, _) = p.la.prompts[0];
        let outs =
            p.fa.confirm(attempt, true, Perms::default(), false, Instant::now())
                .unwrap();
        absorb(&mut p.fa, outs, None, &mut p.la);
        p.run(None, Some(true), |p| {
            !p.la.results.is_empty() && !p.lb.results.is_empty()
        });
        assert!(p.la.results.contains(&(true, None)), "{:?}", p.la.results);
        assert!(p.lb.results.contains(&(true, None)), "{:?}", p.lb.results);
        assert_eq!(p.la.paired.len(), 1);
        assert_eq!(p.lb.paired.len(), 1);
        assert!(!p.la.paired[0].paired.pending && !p.lb.paired[0].paired.pending);
    }

    #[test]
    fn peer_loss_after_early_confirm_closes_the_dialog_at_once() {
        // N-1: B menyetujui (Confirm tertahan di A) lalu koneksi B putus; dialog
        // A harus tertutup segera, bukan menunggu tenggat 120 s.
        let mut p = Pair::start(loopback());
        p.run(None, Some(true), prompts_shown);
        let settle = Instant::now() + Duration::from_millis(250);
        p.run(None, Some(true), |_| Instant::now() >= settle);
        assert!(p.la.results.is_empty(), "A masih menunggu");
        let t0 = Instant::now();
        p.fb.shutdown();
        p.run(None, None, |p| !p.la.results.is_empty());
        assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
        assert_eq!(
            p.la.results.last(),
            Some(&(false, Some("failed".to_owned())))
        );
        assert!(p.la.paired.is_empty());
        assert!(p.fa.inbound.is_empty(), "sesi masuk dibebaskan");
    }

    #[test]
    fn flood_of_pair_frames_during_the_dialog_fails_the_session() {
        // E-2: peer belum dipercaya membanjiri frame non-Abort selama dialog SAS;
        // frame ke-(PAIR_HELD_MAX+1) harus menggagalkan sesi, bukan antre tanpa batas.
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let t0 = Instant::now();
        let link = p.fb.outbound.as_ref().unwrap().link.as_ref().unwrap();
        // Sengaja literal: 9 = PAIR_HELD_MAX (8) + 1, agar mutasi batas ikut terdeteksi.
        assert!(link.send(vec![PairMsg::Confirm; 9]));
        p.run(None, None, |p| !p.la.results.is_empty());
        assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
        assert_eq!(p.la.results, [(false, Some("failed".to_owned()))]);
        assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
        assert!(p.fa.inbound.is_empty(), "sesi masuk dibebaskan");
    }

    #[test]
    fn pairing_window_closing_blocks_new_pair_connections() {
        let mut a = Side::new(loopback());
        let c = Side::new(loopback());
        let addr = a.listen();
        let mut flow = PairingFlow::new(&a.id, "Alfa".into(), a.gate.clone());
        let now = Instant::now();
        flow.open(now).unwrap();
        assert!(a.gate.is_open());
        let outs = flow.close(now);
        assert!(!a.gate.is_open());
        assert!(outs
            .iter()
            .any(|o| matches!(o, PairingOut::WindowClosed(CloseReason::Cancelled))));
        let refused = connect_pairing(
            TcpStream::connect(addr).unwrap(),
            &c.id,
            Duration::from_secs(2),
        );
        // TLS 1.3: penolakan tampil di bacaan pertama, tetapi server tidak mengirim event.
        drop(refused);
        assert!(next_net(&a.rx, Duration::from_millis(500)).is_none());
    }
}
