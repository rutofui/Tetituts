//! Semua yang bergantung pada rute (WS-30 sub-tugas 2, 3, 4): pendengar dan
//! pekerja jabat tangan, dial, `RouteBook`, penemuan, Tailscale, diagnosis, dan
//! alur pairing ujung ke ujung. `mod.rs` memanggil berkas ini SECARA GENERIK
//! (tanpa mengetahui TCP/IP/BLE) sehingga rute BLE hidup di sini; mod.rs hanya
//! meneruskan `Adapters.ble` (`Net::attach_ble`) dan dua event `BleFound`/`BleStopped`.
//!
//! # Model
//! `Net` dan `PairingFlow` hidup di thread aktor (dimiliki `Core`) dan
//! hanya dipanggil dari sana; semua metodenya TIDAK memblokir pada jaringan.
//! Pekerjaan jaringan dikerjakan thread yang dimiliki berkas ini:
//!
//! * dua pendengar (IPv4 + IPv6 `IPV6_V6ONLY`, atau IPv4 saja) -> kumpulan
//!   pekerja jabat tangan (maks 8 serentak, tenggat 2 detik absolut, batas laju
//!   per alamat; D-06) -> `accept_any` -> `NetEvent`;
//! * pekerja dial kendali (satu per percobaan per peer), pekerja dial pairing,
//!   pekerja pairing (I/O diatur aktor, lihat `PairLink`), poller LAN,
//!   pekerja Tailscale/diagnosis.
//!
//! Semua thread hanya MENGIRIM `NetEvent` ke aktor lewat `EvTx::net`; tidak ada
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
//! Masuk (tanpa `RouteTarget` dial): [`routes::route_kind`] menurunkan jenis dari
//! alamat soket lawan (loopback -> `Loopback`; `routes::is_tailscale_addr` ->
//! `Tailscale`; selain itu `Lan`) lalu `routes::route_class`. `MuxConfig::for_route
//! (class)` memilih batas mux sesuai kelas rute.
#![allow(dead_code)] // bidang payload yang hanya dibaca lewat Debug

mod discovery;
mod pairing_flow;
#[cfg(test)]
use pairing_flow::closed_reason;
pub(crate) use pairing_flow::{PairedPeer, PairingFlow, PairingOut};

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
    /// masuk -> catat rute aktif dari [`routes::route_kind`] (tidak menambah target).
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

#[cfg(test)]
mod tests;
