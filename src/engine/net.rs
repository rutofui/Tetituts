//! Semua yang bergantung pada rute (WS-30 sub-tugas 2, 3, 4): pendengar dan
//! pekerja jabat tangan, dial, `RouteBook`, penemuan, Tailscale, diagnosis, dan
//! alur pairing ujung ke ujung. `mod.rs` memanggil berkas ini SECARA GENERIK
//! (tanpa mengetahui TCP/IP/BLE) sehingga rute BLE hidup di sini; mod.rs hanya
//! meneruskan `Adapters.ble` (`Net::attach_ble`) dan event radio.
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

mod ble_io;
mod dial;
mod discovery;
mod listener;
mod local;
mod pair_link;
mod pairing_flow;
mod radio;

use ble_io::{admit_ble, ble_remote_id};
use listener::Listening;
pub(crate) use pair_link::PairNetEvent;
use pair_link::{PairIo, PairLink, PairLinkId};
#[cfg(test)]
use pairing_flow::closed_reason;
pub(crate) use pairing_flow::{PairedPeer, PairingFlow, PairingOut};

use super::api::{
    codes, BleStatus, BleView, CandidateSource, CandidateView, DataDialer, DiagStep, DiscoveryView,
    Endpoint, EngineError, PairingClosedReason, PairingRequest, PairingView, PeerRoute,
    TailscaleState, TailscaleView, DEFAULT_PORT,
};
use super::EvTx;
use crate::ble_link::{BleLink, CreditPacing, LinkOpts, LinkRole};
use crate::discovery::{DiscoveryChange, LanBrowser, LanCandidates};
use crate::identity::Identity;
use crate::link::ControlBinding;
#[cfg(test)]
use crate::link::MuxConfig;
use crate::netdiag::{self, DiagOptions};
use crate::pair_sas::{Abort, OsNonces, PairAbortReason};
use crate::pairing::{
    self, CloseReason, InboundId, OutboundPairing, Paired, PairingWindow, WindowState,
};
use crate::ports::{BleCandidate, BleTransport, MessagePipe};
#[cfg(test)]
use crate::proto::RouteKind;
use crate::proto::{
    self, ByeReason, DeviceId, FrameTag, Limits, Message, OfferId, Perms, RouteClass,
};
use crate::routes::{self, RouteBook, RouteSource, RouteTarget};
use crate::tailscale::{self, TailscaleStatus};
use crate::transport::{
    self, accept_any, connect_pairing, connect_trusted, Accepted, Channel, Connection,
    PairAcceptGate,
};
use crate::trust::TrustStore;
use rustls::pki_types::CertificateDer;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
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
    /// Limit this run's automatic control connections to Bluetooth. Keep the
    /// saved addresses intact so a normal launch can use IP routes again.
    pub bluetooth_control_only: bool,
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
    /// Tenggat per keputusan pengguna. Pada pair/2, peninjauan permintaan
    /// mendapat satu tenggat baru sejak Confirm pemrakarsa.
    pub pair_dialog_timeout: Duration,
    /// Tenggat `Confirm`/`ConfirmAck`, juga kelonggaran pengiriman saat
    /// menunggu keputusan pengguna di komputer lain pada pair/2.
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
            bluetooth_control_only: false,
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
    /// Nama perangkat yang terlihat di pengaturan dan iklan mDNS.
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

/// One batch of route attempts for one peer. Stop trying more routes when
/// an incoming session is usable. A handshake already in progress must
/// finish so both peers can apply the same crossed-dial rule.
#[derive(Clone, Default)]
pub(crate) struct DialAttempt(Arc<AtomicBool>);

impl DialAttempt {
    pub(super) fn stop_retries(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub(super) fn stopped(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub(super) fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

// ------------------------------------------------------------------ event ke aktor

/// Semua event jaringan ke aktor (`Ev::Net`). Tanpa `Debug` (memuat `Connection`).
pub(crate) enum NetEvent {
    /// Hasil `Net::set_listening`/pengikatan ulang di thread pendengar (bila terjadi).
    ListenFailed {
        listener: Arc<AtomicBool>,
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
    /// Completed a background check. Never feed this through ordinary
    /// duplicate resolution, which can tear down the working connection.
    Alternate {
        peer: DeviceId,
        attempt: DialAttempt,
        result: Option<Alternate>,
    },
    /// Dial kendali berhasil (jabat tangan + pembacaan awal sukses).
    Dialed {
        peer: DeviceId,
        attempt: DialAttempt,
        target: RouteTarget,
        conn: Connection,
        /// Pesan pertama lawan (`Hello`, atau `Bye` bila ditolak) yang sudah terbaca.
        first: Box<Message>,
        remote: Option<SocketAddr>,
    },
    /// Semua alamat gagal. `errors` urut sesuai urutan coba.
    DialFailed {
        peer: DeviceId,
        attempt: DialAttempt,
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
    Lan(Arc<AtomicBool>, DiscoveryChange),
    LanStopped(Arc<AtomicBool>),
    Tailscale(TailscaleStatus),
    Diagnosis {
        endpoint: String,
        request_id: Option<u64>,
        steps: Vec<DiagStep>,
    },
    /// Addresses belong to the exact listener that enumerated them.
    LocalAddresses {
        listener: Arc<AtomicBool>,
        addresses: Vec<String>,
    },
    /// The cancellation token identifies one particular scan or advertisement.
    BleFound(Arc<AtomicBool>, BleCandidate),
    BleStatus(Arc<AtomicBool>, BleStatus),
}

pub(crate) enum Alternate {
    Standby {
        conn: Box<Connection>,
        remote: Option<SocketAddr>,
        link: Option<BleLink>,
    },
    Legacy(Duration),
}

// ------------------------------------------------------------------ backoff (murni)

/// Backoff dial per peer: berlipat ganda dari `min` sampai `max`; `reset` saat
/// sambung berhasil. Tidak memakai jam sendiri.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Backoff {
    cfg: BackoffCfg,
    failures: u32,
    next_at: Option<Instant>,
    lan_restored: Option<Instant>,
}

impl Backoff {
    pub fn new(cfg: BackoffCfg) -> Self {
        Backoff {
            cfg,
            failures: 0,
            next_at: None,
            lan_restored: None,
        }
    }

    /// Catat kegagalan; kembalikan waktu coba berikutnya
    /// (`now + min(max, min * 2^(failures-1))`).
    pub fn on_failure(&mut self, now: Instant) -> Instant {
        self.lan_restored = None;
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

    fn retry_soon(&mut self, now: Instant) {
        self.reset();
        self.next_at = Some(
            now + Duration::from_millis(750)
                .min(self.cfg.min)
                .min(self.cfg.max),
        );
    }

    pub(super) fn lan_restored(&mut self, now: Instant) {
        self.reset();
        self.lan_restored = Some(now);
    }

    // A link can report UP while the OS still has an unreachable neighbor
    // cached. Give a transient failure one retry, including when the link
    // came back in the middle of a dial. Never retry a rejection this way.
    pub(super) fn after_dial_failure(&mut self, now: Instant, errors: &[(RouteTarget, DialError)]) {
        use std::io::ErrorKind as K;
        let recent = self
            .lan_restored
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(5));
        if recent
            && !errors.is_empty()
            && errors.iter().all(|(target, error)| {
                !error.unknown_ca
                    && !error.duplicate
                    && routes::route_kind(target, RouteSource::Manual)
                        == crate::proto::RouteKind::Lan
                    && matches!(
                        error.kind,
                        K::TimedOut
                            | K::HostUnreachable
                            | K::NetworkDown
                            | K::NetworkUnreachable
                            | K::AddrNotAvailable
                    )
            })
        {
            self.retry_soon(now);
        } else {
            self.on_failure(now);
        }
    }

    /// Sesudah timeout sesi LAN yang sudah menyelesaikan Hello, beri satu
    /// kesempatan singkat untuk kabel terpasang lagi. Percobaan yang gagal
    /// tetap memulai urutan tunggu biasa. Penolakan dan sesi yang belum
    /// terverifikasi tetap tunduk pada jeda penuh agar tidak berulang cepat.
    pub(super) fn after_session(&mut self, now: Instant, lived: Duration, lan_timeout: bool) {
        if lived >= Duration::from_secs(10) {
            self.reset();
        } else if lan_timeout && lived >= Duration::from_secs(1) {
            self.retry_soon(now);
        } else {
            self.on_failure(now);
        }
    }

    /// Sambung berhasil atau perintah `Connect` eksplisit: coba segera lagi bila putus.
    pub fn reset(&mut self) {
        self.failures = 0;
        self.next_at = None;
        self.lan_restored = None;
    }

    pub(super) fn failures(&self) -> u32 {
        self.failures
    }

    pub fn next_at(&self) -> Option<Instant> {
        self.next_at
    }

    /// `true` bila boleh dial sekarang.
    #[cfg(test)]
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
        rtt_ms: None,
        direct: None,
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

fn msg_frame(msg: &Message) -> io::Result<Vec<u8>> {
    let body = proto::encode_msg_frame(msg)?;
    let mut payload = Vec::with_capacity(1 + body.len());
    payload.push(FrameTag::Msg.as_u8());
    payload.extend_from_slice(&body);
    Ok(payload)
}

fn spawn_named(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
    thread::Builder::new().name(name.to_owned()).spawn(f)
}

fn fp_hex(fp: &[u8; 32]) -> String {
    fp.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- batas laju dan kuota jabat tangan (murni)

/// Batas laju per alamat sumber: paling banyak `burst` koneksi per `window`
/// (jendela tetap). Tabel dibatasi [`LIMITER_CAP`].
/// Group IPv6 privacy addresses by their network prefix.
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

    fn source(ip: IpAddr) -> IpAddr {
        match ip.to_canonical() {
            IpAddr::V6(v) => IpAddr::V6((u128::from(v) & (!0u128 << 64)).into()),
            v => v,
        }
    }
    fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let ip = Self::source(ip);
        if self.seen.len() >= LIMITER_CAP && !self.seen.contains_key(&ip) {
            let window = self.window;
            self.seen
                .retain(|_, (start, _)| now.saturating_duration_since(*start) < window);
            if self.seen.len() >= LIMITER_CAP {
                if let Some((&oldest, _)) = self.seen.iter().min_by_key(|(_, (start, _))| *start) {
                    self.seen.remove(&oldest);
                }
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

/// Bahan pekerja jabat tangan (satu per sesi `set_listening(true)`).
struct ListenCx {
    identity: Arc<Identity>,
    trust: TrustStore,
    gate: PairAcceptGate,
    ev: EvTx,
    timeout: Duration,
    limiter: Arc<Mutex<RateLimiter>>,
    slots: Slots,
    active_sources: Mutex<HashMap<IpAddr, usize>>,
    stop: Arc<AtomicBool>,
    link_ids: Arc<AtomicU64>,
    /// Tenggat jabat tangan BLE (`NetTuning::ble_handshake_timeout`).
    ble_timeout: Duration,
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
    limiter: Mutex<RateLimiter>,
    opts: LinkOpts,
    timeout: Duration,
    next_id: Arc<AtomicU64>,
    /// Link masuk yang sesinya belum dibentuk aktor (kunci = id penanda `remote`).
    incoming: Mutex<HashMap<u16, BleLink>>,
    /// Link hasil dial kendali yang belum dibentuk aktor.
    dialed: Mutex<HashMap<DeviceId, BleLink>>,
    /// Link sesi kendali hidup (untuk `open_data` milik `DataDialer`).
    live: Mutex<HashMap<DeviceId, BleLink>>,
    /// Slot jabat tangan BLE sendiri: lawan BLE yang diam tidak pernah mengambil slot IP.
    slots: Slots,
    /// Include pairing and unfinished handshakes when a user turns off BLE.
    /// Weak references must not extend a link's lifetime. None retires this
    /// adapter even if a pending OS connection succeeds after the change.
    channels: Mutex<Option<Vec<std::sync::Weak<BleLink>>>>,
}

/// Slot jabat tangan BLE serentak (tenggat BLE 20 s, jadi kecil; terpisah dari slot IP).
const BLE_HANDSHAKE_SLOTS: usize = 2;

impl BleShared {
    fn next_id(&self) -> u16 {
        // 0 dicadangkan (bukan id link).
        (self.next_id.fetch_add(1, Ordering::Relaxed) % u64::from(u16::MAX) + 1) as u16
    }

    fn close_all(&self) {
        let channels = lock(&self.channels).take().unwrap_or_default();
        for channel in channels.into_iter().filter_map(|weak| weak.upgrade()) {
            channel.close();
        }
        let mut all: Vec<BleLink> = Vec::new();
        all.extend(lock(&self.incoming).drain().map(|(_, l)| l));
        all.extend(lock(&self.dialed).drain().map(|(_, l)| l));
        all.extend(lock(&self.live).drain().map(|(_, l)| l));
        for link in all {
            link.close();
        }
    }
}

// ------------------------------------------------------------------ Net (fasad sisi aktor)

/// Fasad jaringan di thread aktor. Semua metode TIDAK memblokir pada jaringan
/// (kerja berat -> thread milik berkas ini). Lihat dokumentasi modul.
pub(crate) struct Net {
    init_tuning: NetTuning,
    routes: RouteBook,
    lan: LanCandidates,
    discovery: DiscoveryView,
    last_lan_refresh: Option<Instant>,
    lan_retry: BTreeMap<(DeviceId, SocketAddr), Instant>,
    tailscale: Option<TailscaleStatus>,
    /// Putaran sinkron rute Tailscale (rotasi kandidat node yang belum terikat).
    ts_round: usize,
    /// Bendera henti thread poll LAN; `Some` = sedang `BrowseLan`.
    browse: Option<Arc<AtomicBool>>,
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
    ble_ids: Arc<AtomicU64>,
    /// The picker and background recovery take turns using one native scan.
    ble_browse: Option<Arc<AtomicBool>>,
    recovery: radio::BleRecovery,
    ble_advert: Option<Arc<AtomicBool>>,
    advert_retry: Option<Instant>,
    radio: BleView,
    ble_cands: Vec<BleCandidate>,
}

/// Batas kandidat BLE yang diingat.
const MAX_BLE_CANDIDATES: usize = 32;
/// Nama target BLE untuk rute aktif sesi MASUK (bukan alamat; tidak pernah dipakai dial).
const BLE_INBOUND: &str = "masuk";

impl Net {
    pub(super) fn multi_route(&self) -> bool {
        !self.init_tuning.bluetooth_control_only && !self.down
    }

    pub(super) fn known_ble(&self, peer: DeviceId) -> bool {
        self.routes.ble_id(peer).is_some()
    }

    pub(super) fn stage_ble(&self, peer: DeviceId, link: BleLink) {
        if let Some(ble) = &self.ble {
            lock(&ble.dialed).insert(peer, link);
        }
    }

    pub(super) fn incoming_kind(&self, remote: SocketAddr) -> crate::proto::RouteKind {
        if ble_remote_id(remote).is_some() {
            return crate::proto::RouteKind::Ble;
        }
        routes::route_kind(&RouteTarget::Ip(remote), RouteSource::Manual)
    }

    pub fn new(init: NetInit) -> Net {
        let mut tuning = init.tuning;
        if tuning.bluetooth_control_only {
            tuning.bind = BindMode::Loopback;
            tuning.advertise = false;
            tuning.background_lan = false;
            tuning.tailscale_auto = None;
        }
        Net {
            limiter: Arc::new(Mutex::new(RateLimiter::new(
                tuning.rate_burst,
                tuning.rate_window,
            ))),
            slots: Slots::new(tuning.max_handshakes),
            init_tuning: tuning,
            routes: RouteBook::new(),
            lan: LanCandidates::new(),
            discovery: DiscoveryView::default(),
            last_lan_refresh: None,
            lan_retry: BTreeMap::new(),
            tailscale: None,
            ts_round: 0,
            browse: None,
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
            ble_ids: Arc::new(AtomicU64::new(0)),
            ble_browse: None,
            recovery: Default::default(),
            ble_advert: None,
            advert_retry: None,
            radio: BleView::default(),
            ble_cands: Vec::new(),
        }
    }

    pub(super) fn set_ble_credit_pacing(&self, peer: DeviceId, pacing: CreditPacing) -> bool {
        let link = self
            .ble
            .as_ref()
            .and_then(|ble| lock(&ble.live).get(&peer).cloned());
        let Some(link) = link else { return false };
        link.set_credit_pacing(pacing);
        true
    }

    /// Pasang transport BLE. Iklan mengikuti pendengar yang sudah aktif.
    /// Gagal membuat thread transport = tetap tanpa BLE.
    pub fn attach_ble(&mut self, transport: Box<dyn BleTransport>) {
        if self.down || self.ble.is_some() {
            return;
        }
        let Ok(host) = BleHost::spawn(transport) else {
            return;
        };
        self.ble = Some(Arc::new(BleShared {
            host,
            limiter: Mutex::new(RateLimiter::new(
                self.init_tuning.rate_burst,
                self.init_tuning.rate_window,
            )),
            opts: LinkOpts::default(),
            timeout: self.init_tuning.ble_handshake_timeout,
            next_id: self.ble_ids.clone(),
            incoming: Mutex::new(HashMap::new()),
            dialed: Mutex::new(HashMap::new()),
            live: Mutex::new(HashMap::new()),
            slots: Slots::new(BLE_HANDSHAKE_SLOTS),
            channels: Mutex::new(Some(Vec::new())),
        }));
        self.start_ble_advert();
    }

    /// Tolak koneksi masuk yang belum non-blocking (duplikat/dicabut/versi): pekerja
    /// pendek menulis frame `Msg(Bye { why })` lalu menutup anggun
    /// (alert/`Bye` tidak hilang karena RST).
    pub fn reject_incoming(&mut self, conn: Connection, why: ByeReason) {
        static REJECTS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(|| Slots::new(8));
        let Some(slot) = REJECTS.try_acquire() else {
            return;
        };
        let _ = spawn_named("tetituts-reject", move || {
            let _slot = slot;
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

    /// Setelah autentikasi koneksi kendali: dial -> `RouteBook::mark_ok(peer, target)`;
    /// masuk -> catat rute aktif dari [`routes::route_kind`] (tidak menambah target).
    pub fn note_connected(
        &mut self,
        peer: DeviceId,
        dialed: Option<&RouteTarget>,
        remote: Option<SocketAddr>,
    ) {
        match (dialed, remote) {
            (Some(target), remote) => {
                if let RouteTarget::Ip(addr) = target {
                    self.lan_retry.remove(&(peer, *addr));
                }
                if let (RouteTarget::Ble(_), Some(ble)) = (target, &self.ble) {
                    // Replace a rotated radio ID only after peer authentication.
                    self.routes
                        .replace_source(peer, RouteSource::Ble, vec![target.clone()]);
                    lock(&ble.live).remove(&peer);
                    if let Some(link) = lock(&ble.dialed).remove(&peer) {
                        lock(&ble.live).insert(peer, link);
                    }
                } else if let Some(ble) = &self.ble {
                    lock(&ble.live).remove(&peer);
                }
                // Keep the hostname for the next control connection. Within
                // this session use its authenticated endpoint, even if a DNS
                // answer changes between the review and opening a data stream.
                self.routes.mark_ok(peer, target);
                let data_target = match (target, remote) {
                    (RouteTarget::Host { .. }, Some(addr)) => RouteTarget::Ip(addr),
                    _ => target.clone(),
                };
                lock(&self.dial_targets).insert(peer, data_target);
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
            // When simultaneous dials collide, the winning outbound link
            // can already be waiting here as the old session is torn down.
            lock(&ble.dialed).retain(|_, link| !link.is_closed());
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

    /// Keep one previously paired Bluetooth endpoint across IP sessions.
    /// Both forms are supported by older profiles and route parsers.
    pub fn persisted_addresses(&self, peer: DeviceId) -> Vec<String> {
        let mut addresses = self.routes.persisted_addresses(peer);
        if let Some(id) = self.routes.ble_id(peer) {
            if !addresses.iter().any(|a| a.starts_with("last:ble://")) {
                addresses.push(format!("ble://{id}"));
            }
        }
        addresses
    }

    #[cfg(test)]
    pub fn add_manual(&mut self, peer: DeviceId, target: RouteTarget) {
        let _ = self.try_add_manual(peer, target);
    }

    /// Save a pairing address without evicting another manual address.
    pub fn try_add_manual(
        &mut self,
        peer: DeviceId,
        target: RouteTarget,
    ) -> Result<(), EngineError> {
        if let RouteTarget::Ble(id) = &target {
            // Pairing has already verified this address, even if an IP session is live.
            let was_active = self.routes.active(peer).is_some();
            if let Some(old) = self.routes.ble_id(peer).filter(|old| *old != id) {
                self.routes.remove(peer, &RouteTarget::Ble(old.to_owned()));
            }
            self.routes
                .replace_source(peer, RouteSource::Ble, vec![target.clone()]);
            if !was_active {
                self.routes.mark_ok(peer, &target);
                self.routes.clear_active(peer);
            }
            return Ok(());
        }
        if super::manual_full(&self.persisted_addresses(peer), &target) {
            return Err(EngineError::new(
                ERR_MANUAL_FULL,
                "That computer already has 8 manual addresses. Remove one before adding another.",
            ));
        }
        self.routes.add(peer, target, RouteSource::Manual);
        Ok(())
    }

    /// `Forget`: `RouteBook::forget`.
    pub fn forget(&mut self, peer: DeviceId) {
        self.recovery.hints.remove(&peer);
        self.lan_retry.retain(|(id, _), _| *id != peer);
        self.routes.forget(peer);
        lock(&self.dial_targets).remove(&peer);
        if let Some(ble) = &self.ble {
            lock(&ble.dialed).remove(&peer);
            lock(&ble.live).remove(&peer);
        }
    }

    /// Rute aktif (`PeerView.route`); `None` bila offline.
    pub fn active_route(&self, peer: DeviceId) -> Option<PeerRoute> {
        self.routes.active(peer).map(|(kind, class)| PeerRoute {
            kind,
            class,
            rtt_ms: None,
            direct: None,
        })
    }

    /// Classify the actual endpoint. A short DNS name can resolve to a
    /// tailnet IP, and the first CLI sample may predate authentication.
    /// Never borrow a direct-path hint from another candidate for this peer.
    pub(super) fn socket_route(
        &self,
        peer: DeviceId,
        remote: Option<SocketAddr>,
    ) -> Option<PeerRoute> {
        use crate::proto::RouteKind;
        let mut route = self.active_route(peer)?;
        if route.kind == RouteKind::Tailscale
            || remote.is_some_and(|r| routes::is_tailscale_addr(r.ip()))
        {
            route.kind = RouteKind::Tailscale;
            route.direct = self.direct_for(remote);
            route.class = routes::route_class(route.kind, route.direct);
        }
        Some(route)
    }

    #[cfg(test)]
    pub fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
        self.routes.route_class(peer)
    }

    /// `MuxConfig` untuk koneksi kendali `peer` menurut kelas rutenya
    /// (`MuxConfig::for_route`, BUKAN `default()`; K30-28). Rute belum tercatat -> cepat.
    #[cfg(test)]
    pub fn mux_config(&self, peer: DeviceId) -> MuxConfig {
        MuxConfig::for_route(self.route_class(peer).unwrap_or(RouteClass::Fast))
    }

    /// Hentikan pendengar, penemuan, dan kanal BLE. Idempoten.
    pub fn shutdown(&mut self) {
        if self.down {
            return;
        }
        self.down = true;
        self.stop_ble_recovery();
        self.stop_listeners();
        if let Some(stop) = self.browse.take() {
            stop.store(true, Ordering::SeqCst);
        }
        let _ = self.browse_ble(false);
        if let Some(ble) = &self.ble {
            ble.close_all();
        }
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        // Workers can hold their own handles even if the actor exits early.
        self.shutdown();
    }
}

#[cfg(test)]
mod tests;
