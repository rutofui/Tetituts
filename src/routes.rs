//! Pemilihan rute ke peer: buku alamat per `DeviceId`, urutan coba, kelas rute dan parameter turunannya.
//!
//! Modul MURNI (tanpa fitur `net`): hanya `std` dan `crate::proto`. Tidak ada I/O, resolver, jam,
//! atau utas; semua keputusan deterministik sehingga mudah diuji. Pemakai: engine (`engine/net.rs`,
//! WS-30) untuk dialer, penyatuan alamat per `DeviceId` setelah autentikasi, `route_class(peer)`
//! untuk `HookCtx`, `PeerRoute {kind, class}` di IPC, dan tenggat I/O kanal data.
//!
//! Aturan yang dikodekan:
//! - D-14: alamat disatukan per `DeviceId`; urutan coba LAN, manual, Tailscale, lalu Bluetooth
//!   ([`RouteSource`] berurut menurut prioritas ini). Keputusan K16-3: alamat TERAKHIR yang berhasil
//!   ([`RouteBook::mark_ok`]) dicoba lebih dulu bila masih tercatat; sisanya menurut sumber, stabil
//!   dalam satu sumber (urutan penambahan), tanpa duplikat.
//! - D-04/D-05: kelas [`RouteClass`] menentukan lease (`LEASE_FAST_DEFAULT`/`LEASE_SLOW_DEFAULT`),
//!   ukuran `Part` (16 KiB / 2 KiB) dan batas ukuran berkas (`Limits::max_file_bytes`).
//! - D-13/F-16: tenggat I/O per frame kanal data setelah terikat: cepat 30 s, lambat 120 s.
//! - Kelas: Lan/Loopback cepat; Ble lambat; Tailscale lambat kecuali ada petunjuk jalur langsung
//!   (`tailscale_direct == Some(true)`), karena relay tidak terdeteksi dari alamat (konservatif).
//!
//! Penyimpanan: `PeerRecord.addresses` (`Vec<String>`) memakai bentuk kanonis [`RouteTarget`]
//! `Display`/`FromStr` ("1.2.3.4:24832", "[::1]:24832", "[fe80::1%4]:24832", "host:port",
//! "ble://<id>"), ditambah paling banyak satu alamat ingatan berawalan [`REMEMBERED_PREFIX`]
//! ("last:<kanonis>"); lihat [`RouteBook::persisted_addresses`].
//!
//! Satu tata bahasa alamat: masukan pengguna lewat [`RouteTarget::parse_input`] (toleran:
//! boleh tanpa port, IPv6 tanpa kurung, titik akhir FQDN, huruf besar); bentuk simpanan lewat
//! `FromStr` (ketat: port wajib). Keduanya memakai [`valid_host`] yang sama, yang juga menjadi
//! aturan nama host bagi `discovery`, `tailscale`, dan WS-53. `FromStr` dan `Display` round-trip
//! untuk setiap hasil `parse_input`.
//!
//! Sumber: satu alamat bisa terlihat dari beberapa sumber sekaligus; entri menyimpan
//! HIMPUNAN sumber, sehingga hilangnya satu sumber (mis. LAN berhenti melihat) tidak mengusir alamat
//! yang juga ditambahkan sumber lain (mis. Manual). Tiap sumber punya batas sendiri.
//! WS-74 memakai varian BLE ([`RouteSource::Ble`], [`RouteTarget::Ble`], [`RouteKind::Ble`]) yang sudah
//! tersedia di sini.

use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::str::FromStr;
use std::time::Duration;

use crate::proto::{
    DeviceId, LeaseTiming, Limits, RouteClass, RouteKind, LEASE_FAST_DEFAULT, LEASE_SLOW_DEFAULT,
    MAX_PART_BYTES, MAX_PART_BYTES_SLOW,
};

/// Tenggat I/O per frame kanal data setelah terikat, rute cepat.
pub const DATA_IO_TIMEOUT_FAST: Duration = Duration::from_secs(30);
/// Tenggat I/O per frame kanal data setelah terikat, rute lambat.
pub const DATA_IO_TIMEOUT_SLOW: Duration = Duration::from_secs(120);
/// Batas jumlah alamat bersumber LAN per peer (lihat [`RouteBook::add`]).
pub const MAX_LAN_TARGETS: usize = 8;
/// Batas jumlah alamat bersumber Manual per peer.
pub const MAX_MANUAL_TARGETS: usize = 8;
/// Batas jumlah alamat bersumber Tailscale per peer.
pub const MAX_TAILSCALE_TARGETS: usize = 4;
/// Batas jumlah alamat bersumber BLE per peer.
pub const MAX_BLE_TARGETS: usize = 2;
/// Jumlah semua batas sumber (batas keras entri per peer).
pub const MAX_TARGETS_PER_PEER: usize =
    MAX_LAN_TARGETS + MAX_MANUAL_TARGETS + MAX_TAILSCALE_TARGETS + MAX_BLE_TARGETS;
/// Awalan alamat ingatan di `PeerRecord.addresses`: "last:<kanonis>" = alamat terakhir yang
/// berhasil, BUKAN niat pengguna (lihat [`RouteBook::persisted_addresses`]).
pub const REMEMBERED_PREFIX: &str = "last:";
/// Awalan bentuk kanonis target BLE.
const BLE_PREFIX: &str = "ble://";
/// Panjang maksimum nama host (byte), sama dengan batas DNS.
pub const MAX_HOST_BYTES: usize = 253;
/// Panjang maksimum pengenal BLE (byte).
pub const MAX_BLE_ID_BYTES: usize = 64;

/// Kontrak (dipakai `discovery`, `netdiag`, `tailscale`; `tailscale::is_tailscale_addr`
/// me-re-export fungsi ini). Benar bila `ip` berada di rentang alamat Tailscale:
/// `100.64.0.0/10` (CGNAT) atau `fd7a:115c:a1e0::/48`. Alamat IPv4-mapped IPv6 dinormalkan
/// dulu. Penentuan berdasarkan rentang, bukan nama antarmuka. Signature beku dalam WS-16.
pub fn is_tailscale_addr(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xC0) == 64
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

// ---------------------------------------------------------------- sumber dan target

/// Asal sebuah alamat. Urutan varian = prioritas coba D-14 (`Lan` paling awal); `Ord` mengikutinya.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RouteSource {
    /// Hasil browse mDNS di jaringan lokal.
    Lan,
    /// Dimasukkan pengguna (nama host atau IP), juga alamat yang dimuat dari `PeerRecord`.
    Manual,
    /// Hasil penemuan/penelusuran tailnet.
    Tailscale,
    /// Bluetooth.
    Ble,
}

impl RouteSource {
    const ALL: [RouteSource; 4] = [
        RouteSource::Lan,
        RouteSource::Manual,
        RouteSource::Tailscale,
        RouteSource::Ble,
    ];

    fn bit(self) -> u8 {
        1 << (self as u8)
    }

    fn max_targets(self) -> usize {
        match self {
            RouteSource::Lan => MAX_LAN_TARGETS,
            RouteSource::Manual => MAX_MANUAL_TARGETS,
            RouteSource::Tailscale => MAX_TAILSCALE_TARGETS,
            RouteSource::Ble => MAX_BLE_TARGETS,
        }
    }

    /// Sumber berprioritas terendah (nilai terkecil) dalam himpunan `mask` (tidak kosong).
    fn lowest(mask: u8) -> RouteSource {
        RouteSource::ALL
            .into_iter()
            .find(|s| mask & s.bit() != 0)
            .unwrap_or(RouteSource::Ble)
    }
}

/// Tujuan dial. Tanpa resolver: `Host` diurai saat dial oleh pemanggil.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RouteTarget {
    /// Alamat soket literal.
    Ip(SocketAddr),
    /// Nama manual atau MagicDNS beserta port. Dibuat lewat [`FromStr`] nama dinormalkan ke huruf kecil;
    /// konstruksi langsung tidak dinormalkan (dedup membandingkan apa adanya).
    Host { host: String, port: u16 },
    /// Pengenal perangkat BLE (buram).
    Ble(String),
}

/// Galat penguraian [`RouteTarget`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteParseError {
    Empty,
    /// Tidak ada ":port".
    MissingPort,
    /// Port bukan angka 1..=65535.
    BadPort,
    /// Nama host tidak sah (atau IPv6 tanpa kurung siku).
    BadHost,
    /// Alamat berkurung siku tidak sah.
    BadAddress,
    /// Pengenal BLE kosong, terlalu panjang, atau berisi spasi/kontrol.
    BadBleId,
}

impl fmt::Display for RouteParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RouteParseError::Empty => "empty address",
            RouteParseError::MissingPort => "missing port (expected host:port)",
            RouteParseError::BadPort => "the port must be between 1 and 65535",
            RouteParseError::BadHost => {
                "invalid hostname (enclose IPv6 addresses in brackets, for example [::1]:24832)"
            }
            RouteParseError::BadAddress => "invalid bracketed IP address",
            RouteParseError::BadBleId => {
                "invalid BLE identifier (1 to 64 bytes, with no spaces or control characters)"
            }
        })
    }
}

impl std::error::Error for RouteParseError {}

fn parse_port(s: &str) -> Result<u16, RouteParseError> {
    match s.parse::<u16>() {
        Ok(p) if p != 0 && s.bytes().all(|b| b.is_ascii_digit()) => Ok(p),
        _ => Err(RouteParseError::BadPort),
    }
}

/// Aturan nama host bersama (dipakai `discovery`, `tailscale`, dan WS-53). Satu titik akhir
/// dibuang dulu (`mac.tail1.ts.net.` sah). Lalu: tidak kosong, paling banyak [`MAX_HOST_BYTES`]
/// (253) byte, tiap label 1..=63 byte, hanya ASCII huruf/angka atau `-`, tidak diawali atau
/// diakhiri `-`, TANPA `_`; seluruh host tidak boleh hanya angka dan titik (mirip IPv4 tidak sah).
pub fn valid_host(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || host.len() > MAX_HOST_BYTES {
        return false;
    }
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Host sah dinormalkan: huruf kecil, tanpa titik akhir. Prasyarat: `valid_host(host)`.
fn normalize_host(host: &str) -> String {
    host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase()
}

fn nonzero_port(port: u16) -> Result<u16, RouteParseError> {
    if port == 0 {
        Err(RouteParseError::BadPort)
    } else {
        Ok(port)
    }
}

fn ble_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_BLE_ID_BYTES
        && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// Mengurai `[v6]`, `[v6%scope]` dengan sufiks `:port` bila ada. `default_port = None` berarti
/// port wajib (`FromStr`).
fn parse_bracketed(
    bracketed: &str,
    default_port: Option<u16>,
) -> Result<RouteTarget, RouteParseError> {
    let (host, suffix) = bracketed
        .split_once(']')
        .ok_or(RouteParseError::BadAddress)?;
    let port = if suffix.is_empty() {
        match default_port {
            Some(p) => nonzero_port(p)?,
            None => return Err(RouteParseError::BadAddress),
        }
    } else {
        parse_port(
            suffix
                .strip_prefix(':')
                .ok_or(RouteParseError::BadAddress)?,
        )?
    };
    let (host, scope_id) = match host.split_once('%') {
        Some((host, scope)) => (
            host,
            scope
                .parse::<u32>()
                .ok()
                .filter(|index| *index != 0 && scope.bytes().all(|b| b.is_ascii_digit()))
                .ok_or(RouteParseError::BadAddress)?,
        ),
        None => (host, 0),
    };
    let ip = host
        .parse::<Ipv6Addr>()
        .map_err(|_| RouteParseError::BadAddress)?;
    Ok(RouteTarget::Ip(
        SocketAddrV6::new(ip, port, 0, scope_id).into(),
    ))
}

impl FromStr for RouteTarget {
    type Err = RouteParseError;

    /// Bentuk kanonis penyimpanan, murni, tanpa resolver: `1.2.3.4:24832`, `[::1]:24832`,
    /// `[fe80::1%4]:24832`, `host:port` (host lolos [`valid_host`]; huruf kecil, satu titik akhir
    /// dinormalkan), `ble://<id>`. Port wajib; untuk masukan pengguna pakai
    /// [`RouteTarget::parse_input`]. `ble:80` adalah host bernama `ble`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(RouteParseError::Empty);
        }
        if let Some(id) = s.strip_prefix(BLE_PREFIX) {
            return if ble_id_ok(id) {
                Ok(RouteTarget::Ble(id.to_string()))
            } else {
                Err(RouteParseError::BadBleId)
            };
        }
        if let Some(rest) = s.strip_prefix('[') {
            return parse_bracketed(rest, None);
        }
        if let Ok(a) = s.parse::<SocketAddr>() {
            return nonzero_port(a.port()).map(|_| RouteTarget::Ip(a));
        }
        let (host, port) = s.rsplit_once(':').ok_or(RouteParseError::MissingPort)?;
        let port = parse_port(port)?;
        if !valid_host(host) {
            return Err(RouteParseError::BadHost);
        }
        Ok(RouteTarget::Host {
            host: normalize_host(host),
            port,
        })
    }
}

impl fmt::Display for RouteTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteTarget::Ip(SocketAddr::V6(a)) if a.scope_id() != 0 => {
                write!(f, "[{}%{}]:{}", a.ip(), a.scope_id(), a.port())
            }
            RouteTarget::Ip(a) => write!(f, "{a}"),
            RouteTarget::Host { host, port } => write!(f, "{host}:{port}"),
            RouteTarget::Ble(id) => write!(f, "{BLE_PREFIX}{id}"),
        }
    }
}

impl RouteTarget {
    /// Mengurai masukan pengguna (toleran). Spasi pinggir dibuang. Bentuk yang diterima:
    /// `[v6]`, `[v6]:port`, `[v6%scope]:port` (scope = indeks antarmuka desimal bukan nol; kurung
    /// tanpa port memakai `default_port`); literal IP tanpa port (IPv4, atau IPv6 TANPA kurung
    /// seperti `fe80::1`) memakai `default_port`; `host:port` (dipisah pada ':' pertama; host yang
    /// ternyata IP menjadi `Ip`); `host` saja memakai `default_port`. Host harus lolos
    /// [`valid_host`], disimpan huruf kecil dan tanpa titik akhir. `default_port` 0 atau port 0 →
    /// `BadPort`. Tidak pernah menghasilkan `Ble` (BLE bukan masukan pengguna). Hasil `Ok` selalu
    /// round-trip lewat `to_string()` dan `FromStr`.
    pub fn parse_input(input: &str, default_port: u16) -> Result<RouteTarget, RouteParseError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(RouteParseError::Empty);
        }
        if let Some(rest) = input.strip_prefix('[') {
            return parse_bracketed(rest, Some(default_port));
        }
        if let Ok(ip) = input.parse::<IpAddr>() {
            return Ok(RouteTarget::Ip(SocketAddr::new(
                ip,
                nonzero_port(default_port)?,
            )));
        }
        // IPv6 tanpa kurung yang bukan literal sah (mis. `fe80::1%4`): pesan BadHost menyebut kurung.
        if input.matches(':').count() > 1 {
            return Err(RouteParseError::BadHost);
        }
        let (host, port) = match input.split_once(':') {
            Some((host, port)) => (host, parse_port(port)?),
            None => (input, nonzero_port(default_port)?),
        };
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(RouteTarget::Ip(SocketAddr::new(ip, port)));
        }
        if !valid_host(host) {
            return Err(RouteParseError::BadHost);
        }
        Ok(RouteTarget::Host {
            host: normalize_host(host),
            port,
        })
    }

    fn is_loopback(&self) -> bool {
        match self {
            RouteTarget::Ip(a) => a.ip().to_canonical().is_loopback(),
            RouteTarget::Host { host, .. } => host.eq_ignore_ascii_case("localhost"),
            RouteTarget::Ble(_) => false,
        }
    }

    fn is_tailscale(&self) -> bool {
        match self {
            RouteTarget::Ip(a) => is_tailscale_addr(a.ip()),
            // Nama MagicDNS.
            RouteTarget::Host { host, .. } => host.to_ascii_lowercase().ends_with(".ts.net"),
            RouteTarget::Ble(_) => false,
        }
    }
}

// ---------------------------------------------------------------- jenis dan kelas rute

/// Jenis rute untuk `target` yang berasal dari `source`. Prioritas: BLE (target atau sumber) →
/// Loopback (target loopback) → Tailscale (sumber Tailscale, alamat dalam rentang Tailscale, atau
/// nama `*.ts.net`) → Lan.
pub fn route_kind(target: &RouteTarget, source: RouteSource) -> RouteKind {
    if matches!(target, RouteTarget::Ble(_)) || source == RouteSource::Ble {
        RouteKind::Ble
    } else if target.is_loopback() {
        RouteKind::Loopback
    } else if source == RouteSource::Tailscale || target.is_tailscale() {
        RouteKind::Tailscale
    } else {
        RouteKind::Lan
    }
}

/// Kelas rute: Lan/Loopback cepat; Ble lambat; Tailscale lambat kecuali `tailscale_direct ==
/// Some(true)` (jalur langsung terdeteksi). `None` dan `Some(false)` berarti relay/tak diketahui.
pub fn route_class(kind: RouteKind, tailscale_direct: Option<bool>) -> RouteClass {
    match kind {
        RouteKind::Lan | RouteKind::Loopback => RouteClass::Fast,
        RouteKind::Ble => RouteClass::Slow,
        RouteKind::Tailscale => {
            if tailscale_direct == Some(true) {
                RouteClass::Fast
            } else {
                RouteClass::Slow
            }
        }
    }
}

/// Parameter operasional satu kelas rute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteParams {
    pub class: RouteClass,
    /// (masa lease, heartbeat, tenggat grant), D-05.
    pub lease: LeaseTiming,
    /// Ukuran maksimum satu `Part`.
    pub part_bytes: usize,
    /// Tenggat I/O per frame kanal data setelah terikat.
    pub data_io_timeout: Duration,
    /// Batas ukuran satu berkas (`Limits::max_file_bytes`).
    pub max_file_bytes: u64,
}

/// Parameter untuk `class` dengan batas operasional `limits`.
pub fn params(class: RouteClass, limits: &Limits) -> RouteParams {
    let (lease, part_bytes, data_io_timeout) = match class {
        RouteClass::Fast => (LEASE_FAST_DEFAULT, MAX_PART_BYTES, DATA_IO_TIMEOUT_FAST),
        RouteClass::Slow => (
            LEASE_SLOW_DEFAULT,
            MAX_PART_BYTES_SLOW,
            DATA_IO_TIMEOUT_SLOW,
        ),
    };
    RouteParams {
        class,
        lease,
        part_bytes,
        data_io_timeout,
        max_file_bytes: limits.max_file_bytes(class),
    }
}

// ---------------------------------------------------------------- RouteBook

#[derive(Clone, Debug)]
struct Entry {
    target: RouteTarget,
    /// Himpunan sumber (bitset menurut [`RouteSource::bit`]); tidak pernah kosong.
    sources: u8,
    /// Urutan penambahan (naik terus per peer); penentu urutan stabil dalam satu sumber.
    seq: u64,
}

impl Entry {
    fn has(&self, source: RouteSource) -> bool {
        self.sources & source.bit() != 0
    }

    fn lowest(&self) -> RouteSource {
        RouteSource::lowest(self.sources)
    }
}

#[derive(Clone, Debug, Default)]
struct PeerRoutes {
    entries: Vec<Entry>,
    next_seq: u64,
    last_ok: Option<RouteTarget>,
    /// Alamat nonmanual terakhir yang berhasil. Tetap tersedia sebagai cadangan
    /// bila dial gagal atau penemuan berhenti menawarkannya.
    remembered: Option<(RouteTarget, RouteSource)>,
    direct: Option<bool>,
    active: Option<(RouteTarget, RouteKind)>,
}

impl PeerRoutes {
    /// Turunkan prioritas alamat yang hilang setelah sumbernya diperbarui.
    fn prune_last_ok(&mut self, refreshed: Option<RouteSource>) {
        if let Some(t) = &self.last_ok {
            let remembered = self
                .remembered
                .as_ref()
                .is_some_and(|(target, source)| target == t && Some(*source) != refreshed);
            if !remembered && !self.entries.iter().any(|e| &e.target == t) {
                self.last_ok = None;
            }
        }
    }

    fn insert(&mut self, target: RouteTarget, source: RouteSource) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.target == target) {
            e.sources |= source.bit();
        } else {
            let seq = self.next_seq;
            self.next_seq += 1;
            self.entries.push(Entry {
                target,
                sources: source.bit(),
                seq,
            });
        }
        self.enforce_cap(source);
    }

    /// Bila `source` melebihi batasnya: cabut `source` (hanya itu) dari entri tertua yang
    /// memilikinya, `last_ok` dilindungi bila ada pilihan lain; entri dibuang bila himpunannya kosong.
    fn enforce_cap(&mut self, source: RouteSource) {
        while self.entries.iter().filter(|e| e.has(source)).count() > source.max_targets() {
            let last_ok = self.last_ok.as_ref();
            let victim = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.has(source))
                .min_by_key(|(_, e)| (Some(&e.target) == last_ok, e.seq))
                .map(|(i, _)| i);
            let Some(victim) = victim else { break };
            self.entries[victim].sources &= !source.bit();
            if self.entries[victim].sources == 0 {
                self.entries.remove(victim);
            }
        }
    }

    fn ordered(&self) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self.entries.iter().collect();
        v.sort_by_key(|e| (Some(&e.target) != self.last_ok.as_ref(), e.lowest(), e.seq));
        v
    }
}

/// Buku rute semua peer (murni, tanpa kunci; dimiliki utas engine). Lihat dok modul.
#[derive(Clone, Debug, Default)]
pub struct RouteBook {
    peers: HashMap<DeviceId, PeerRoutes>,
}

impl RouteBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tambah `source` ke himpunan sumber entri `target` (entri dibuat bila belum ada; satu entri
    /// per target, tanpa duplikat, posisi urutan tetap). Prioritas coba entri = sumber terendah di
    /// himpunannya. Tiap sumber dibatasi sendiri ([`MAX_LAN_TARGETS`], [`MAX_MANUAL_TARGETS`],
    /// [`MAX_TAILSCALE_TARGETS`], [`MAX_BLE_TARGETS`]): bila `source` melebihi batasnya, `source`
    /// dicabut dari entri tertua (seq terkecil) yang memilikinya, kecuali `last_ok` bila ada pilihan
    /// lain; entri dibuang hanya bila himpunannya jadi kosong. Menegakkan batas satu sumber tidak
    /// pernah mencabut sumber lain. Pengusiran ini DIAM (tanpa nilai balik): alamat Manual ke-9
    /// mengusir Manual tertua, dan [`RouteBook::restore`] tidak menghitungnya sebagai dilewati.
    /// Pemanggil UI wajib menolak alamat Manual ke-9 sebelum memanggil engine (r1-5).
    pub fn add(&mut self, peer: DeviceId, target: RouteTarget, source: RouteSource) {
        let p = self.peers.entry(peer).or_default();
        p.insert(target, source);
        p.prune_last_ok(None);
    }

    /// Hapus satu alamat (semua sumber). `last_ok` yang sama ikut terhapus; rute aktif tidak diubah
    /// (koneksi yang sudah berdiri tetap sah sampai [`RouteBook::clear_active`]).
    pub fn remove(&mut self, peer: DeviceId, target: &RouteTarget) {
        if let Some(p) = self.peers.get_mut(&peer) {
            p.entries.retain(|e| &e.target != target);
            if p.remembered.as_ref().is_some_and(|(t, _)| t == target) {
                p.remembered = None;
            }
            p.prune_last_ok(None);
        }
    }

    /// Ganti himpunan alamat bersumber `source` dengan `targets` (mis. hasil browse LAN/Tailscale
    /// terbaru). `source` dicabut dari entri yang tidak ada di `targets`; entri dibuang hanya bila
    /// himpunan sumbernya kosong (alamat Manual yang juga terlihat di LAN tidak hilang ketika LAN
    /// berhenti melihatnya, dan tetap bersumber Manual). Entri yang ada mempertahankan posisinya;
    /// yang baru ditambah menurut urutan `targets`, dengan batas per sumber aturan
    /// [`RouteBook::add`].
    pub fn replace_source(
        &mut self,
        peer: DeviceId,
        source: RouteSource,
        targets: Vec<RouteTarget>,
    ) {
        let p = self.peers.entry(peer).or_default();
        for e in p.entries.iter_mut() {
            if e.has(source) && !targets.contains(&e.target) {
                e.sources &= !source.bit();
            }
        }
        p.entries.retain(|e| e.sources != 0);
        for t in targets {
            p.insert(t, source);
        }
        p.prune_last_ok(Some(source));
    }

    /// Lupakan peer sepenuhnya (alamat, last_ok, petunjuk, rute aktif).
    pub fn forget(&mut self, peer: DeviceId) {
        self.peers.remove(&peer);
    }

    pub(crate) fn has_targets(&self, peer: DeviceId) -> bool {
        self.peers
            .get(&peer)
            .is_some_and(|p| !p.entries.is_empty() || p.remembered.is_some())
    }

    /// Urutan coba dial: `last_ok` lebih dulu, lalu alamat sesuai prioritas sumber.
    /// Alamat terakhir di luar daftar aktif tetap dicoba sebagai cadangan.
    pub fn attempt_order(&self, peer: DeviceId) -> Vec<(RouteTarget, RouteSource)> {
        let Some(p) = self.peers.get(&peer) else {
            return Vec::new();
        };
        let mut order: Vec<_> = p
            .ordered()
            .into_iter()
            .map(|e| (e.target.clone(), e.lowest()))
            .collect();
        if let Some((target, source)) = &p.remembered {
            if !order.iter().any(|(t, _)| t == target) {
                let i = if p.last_ok.as_ref() == Some(target) {
                    0
                } else {
                    order.len()
                };
                order.insert(i, (target.clone(), *source));
            }
        }
        order
    }

    /// Catat dial/autentikasi berhasil: `target` menjadi `last_ok` (bila tercatat) dan rute aktif.
    /// Target tak tercatat (mis. terganti browse saat dial) tetap menjadi rute aktif (jenis dihitung
    /// dengan sumber `Manual`) tetapi tidak menjadi `last_ok`.
    pub fn mark_ok(&mut self, peer: DeviceId, target: &RouteTarget) {
        let p = self.peers.entry(peer).or_default();
        let entry = p.entries.iter().find(|e| &e.target == target);
        let known = entry.map(Entry::lowest).or_else(|| {
            p.remembered
                .as_ref()
                .filter(|(t, _)| t == target)
                .map(|(_, source)| *source)
        });
        let kind = route_kind(target, known.unwrap_or(RouteSource::Manual));
        if let Some(source) = known {
            p.last_ok = Some(target.clone());
            p.remembered = if entry.is_some_and(|e| e.has(RouteSource::Manual)) {
                None
            } else {
                Some((target.clone(), source))
            };
        }
        p.active = Some((target.clone(), kind));
    }

    /// Catat dial gagal atau koneksi putus: bila `target` adalah `last_ok` atau rute aktif, dilepas.
    /// Alamat tetap dapat dicoba, tetapi tidak lagi didahulukan.
    pub fn mark_failed(&mut self, peer: DeviceId, target: &RouteTarget) {
        if let Some(p) = self.peers.get_mut(&peer) {
            if p.last_ok.as_ref() == Some(target) {
                p.last_ok = None;
            }
            if p.active.as_ref().map(|(t, _)| t) == Some(target) {
                p.active = None;
            }
        }
    }

    /// Petunjuk jalur Tailscale langsung (`Some(true)`) atau relay (`Some(false)`); `None` = tak
    /// diketahui. Mengubah kelas rute aktif Tailscale seketika.
    pub fn set_tailscale_direct(&mut self, peer: DeviceId, direct: Option<bool>) {
        self.peers.entry(peer).or_default().direct = direct;
    }

    /// Jenis dan kelas rute aktif (untuk `PeerRoute {kind, class}`); `None` bila tak ada rute aktif.
    pub fn active(&self, peer: DeviceId) -> Option<(RouteKind, RouteClass)> {
        let p = self.peers.get(&peer)?;
        let (_, kind) = p.active.as_ref()?;
        Some((*kind, route_class(*kind, p.direct)))
    }

    /// Alamat terakhir yang berhasil (dial/autentikasi), bila masih tercatat.
    pub fn last_ok(&self, peer: DeviceId) -> Option<&RouteTarget> {
        self.peers.get(&peer)?.last_ok.as_ref()
    }

    /// Alamat rute aktif, bila ada.
    pub fn active_target(&self, peer: DeviceId) -> Option<&RouteTarget> {
        self.peers.get(&peer)?.active.as_ref().map(|(t, _)| t)
    }

    /// Lepas rute aktif (koneksi ditutup); alamat dan `last_ok` tetap.
    pub fn clear_active(&mut self, peer: DeviceId) {
        if let Some(p) = self.peers.get_mut(&peer) {
            p.active = None;
        }
    }

    /// Kelas rute aktif (untuk `HookCtx::route_class`); `None` bila tak ada rute aktif.
    pub fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
        self.active(peer).map(|(_, c)| c)
    }

    /// Parameter rute aktif (lease, Part, tenggat I/O, batas berkas); `None` bila tak ada rute aktif.
    pub fn params(&self, peer: DeviceId, limits: &Limits) -> Option<RouteParams> {
        self.route_class(peer).map(|c| params(c, limits))
    }

    /// Alamat untuk `PeerRecord.addresses`, bentuk kanonis, urutan coba: semua entri yang
    /// himpunannya memuat `Manual` (niat pengguna), ditambah paling banyak satu entri
    /// `last:<kanonis>` ([`REMEMBERED_PREFIX`]) untuk alamat nonmanual yang pernah berhasil.
    /// Alamat LAN/Tailscale hasil penemuan cepat usang (DHCP, tailnet) sehingga hanya diingat lewat
    /// `last:`; awalan itu membuat [`RouteBook::restore`] tidak menjadikannya `Manual`, jadi tidak
    /// menumpuk antar siklus simpan-muat. Muat kembali dengan [`RouteBook::restore`].
    pub fn persisted_addresses(&self, peer: DeviceId) -> Vec<String> {
        let Some(p) = self.peers.get(&peer) else {
            return Vec::new();
        };
        let mut manual: Vec<_> = p
            .ordered()
            .into_iter()
            .filter(|e| e.has(RouteSource::Manual))
            .map(|e| e.target.to_string())
            .collect();
        if let Some((target, _)) = &p.remembered {
            let address = target.to_string();
            if !manual.contains(&address) {
                let i = if p.last_ok.as_ref() == Some(target) {
                    0
                } else {
                    manual.len()
                };
                manual.insert(i, format!("{REMEMBERED_PREFIX}{address}"));
            }
        }
        manual
    }

    /// Muat alamat tersimpan (`PeerRecord.addresses`, bentuk kanonis lewat `FromStr`, bukan
    /// `parse_input`). `last:<x>`: sumber disimpulkan (Ble untuk target Ble, Tailscale untuk rentang
    /// Tailscale atau `*.ts.net`, selain itu Lan), lalu menjadi `last_ok`; bila ada beberapa, yang
    /// terakhir menang dan hanya itu yang dimuat.
    /// Lainnya: `Ble` untuk target Ble, selain itu
    /// `Manual`. Alamat tidak sah dilewati; mengembalikan jumlah yang dilewati.
    pub fn restore(&mut self, peer: DeviceId, addresses: &[String]) -> usize {
        let mut skipped = 0;
        let mut remembered: Option<RouteTarget> = None;
        for a in addresses {
            // "last:80" adalah host bernama `last`; sisa awalan yang bukan target kanonis jatuh
            // ke penguraian biasa (sisa sah tidak pernah berupa angka tanpa port).
            if let Some(t) = a
                .strip_prefix(REMEMBERED_PREFIX)
                .and_then(|x| x.parse::<RouteTarget>().ok())
            {
                remembered = Some(t);
                continue;
            }
            match a.parse::<RouteTarget>() {
                Ok(t) => {
                    let src = if matches!(t, RouteTarget::Ble(_)) {
                        RouteSource::Ble
                    } else {
                        RouteSource::Manual
                    };
                    self.add(peer, t, src);
                }
                Err(_) => skipped += 1,
            }
        }
        if let Some(t) = remembered {
            let src = if matches!(t, RouteTarget::Ble(_)) {
                RouteSource::Ble
            } else if t.is_tailscale() {
                RouteSource::Tailscale
            } else {
                RouteSource::Lan
            };
            let p = self.peers.entry(peer).or_default();
            p.last_ok = Some(t.clone());
            p.remembered = Some((t, src));
        }
        skipped
    }
}

/// Tabel kasus tata bahasa masukan alamat: (masukan, default_port, kanonis atau `None` = ditolak).
/// Dipakai bersama oleh tes `routes` dan tes `discovery::ManualEndpoint`.
#[cfg(test)]
pub(crate) fn input_grammar_cases() -> &'static [(&'static str, u16, Option<&'static str>)] {
    &[
        (
            "mac.tail1.ts.net.:24832",
            24832,
            Some("mac.tail1.ts.net:24832"),
        ),
        ("fe80::1", 24832, Some("[fe80::1]:24832")),
        ("Mac.local", 24832, Some("mac.local:24832")),
        ("-bad:80", 24832, None),
        ("a_b.local:80", 24832, None),
        ("ble:80", 24832, Some("ble:80")),
        ("[fe80::1%4]:1234", 24832, Some("[fe80::1%4]:1234")),
        ("[fe80::1%4]", 24832, Some("[fe80::1%4]:24832")),
        ("[fe80::1%0]:1234", 24832, None),
        ("[fe80::1%eth0]:1234", 24832, None),
        (" 10.0.0.2 ", 24832, Some("10.0.0.2:24832")),
        ("10.0.0.2:0", 24832, None),
        ("10.0.0.2:99999", 24832, None),
        ("10.0.0.2:8080", 24832, Some("10.0.0.2:8080")),
        ("1.2.3", 24832, None),
        ("host:abc", 24832, None),
        ("host:+80", 24832, None),
        ("[::1]", 24832, Some("[::1]:24832")),
        ("[::1]:99", 24832, Some("[::1]:99")),
        ("[::1", 24832, None),
        ("[::1]x", 24832, None),
        ("[host]:80", 24832, None),
        ("::1", 24832, Some("[::1]:24832")),
        ("host", 0, None),
        ("host:80", 0, Some("host:80")),
        ("10.0.0.2", 0, None),
        ("", 24832, None),
        ("   ", 24832, None),
        ("a..b", 24832, None),
        ("a-.b:80", 24832, None),
        ("localhost", 24832, Some("localhost:24832")),
        ("HOST.Example:9", 24832, Some("host.example:9")),
        (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:80",
            24832,
            None,
        ),
        (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:80",
            24832,
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:80"),
        ),
        ("ble://x", 24832, None),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn id(n: u8) -> DeviceId {
        [n; 32]
    }
    fn ip(s: &str) -> RouteTarget {
        s.parse().unwrap()
    }
    fn order(b: &RouteBook, p: DeviceId) -> Vec<String> {
        b.attempt_order(p)
            .into_iter()
            .map(|(t, _)| t.to_string())
            .collect()
    }

    #[test]
    fn tailscale_range_boundaries() {
        let v4 = |s: &str| is_tailscale_addr(IpAddr::V4(s.parse::<Ipv4Addr>().unwrap()));
        let v6 = |s: &str| is_tailscale_addr(IpAddr::V6(s.parse::<Ipv6Addr>().unwrap()));
        assert!(!v4("100.63.255.255"));
        assert!(v4("100.64.0.0"));
        assert!(v4("100.127.255.255"));
        assert!(!v4("100.128.0.0"));
        assert!(!v4("192.168.1.1"));
        assert!(v6("fd7a:115c:a1e0::1"));
        assert!(!v6("fd7a:115c:a1e1::1"));
        assert!(v6("::ffff:100.64.0.1"));
        assert!(!v6("::ffff:100.63.0.1"));
    }

    #[test]
    fn order_follows_d14_across_sources() {
        let mut b = RouteBook::new();
        let p = id(1);
        b.add(p, RouteTarget::Ble("b1".into()), RouteSource::Ble);
        b.add(p, ip("100.64.0.5:24832"), RouteSource::Tailscale);
        b.add(p, ip("host.example:24832"), RouteSource::Manual);
        b.add(p, ip("10.0.0.2:24832"), RouteSource::Lan);
        assert_eq!(
            order(&b, p),
            [
                "10.0.0.2:24832",
                "host.example:24832",
                "100.64.0.5:24832",
                "ble://b1"
            ]
        );
        assert!(b.attempt_order(id(9)).is_empty());
    }

    #[test]
    fn order_is_stable_within_source() {
        let mut b = RouteBook::new();
        let p = id(1);
        for a in ["10.0.0.9:1", "10.0.0.3:1", "10.0.0.5:1"] {
            b.add(p, ip(a), RouteSource::Lan);
        }
        assert_eq!(order(&b, p), ["10.0.0.9:1", "10.0.0.3:1", "10.0.0.5:1"]);
    }

    #[test]
    fn last_ok_first_then_dropped_on_failure() {
        let mut b = RouteBook::new();
        let p = id(1);
        let lan = ip("10.0.0.2:1");
        let ts = ip("100.64.0.5:1");
        b.add(p, lan.clone(), RouteSource::Lan);
        b.add(p, ts.clone(), RouteSource::Tailscale);
        b.mark_ok(p, &ts);
        assert_eq!(order(&b, p), ["100.64.0.5:1", "10.0.0.2:1"]);
        b.mark_failed(p, &ts);
        assert_eq!(order(&b, p), ["10.0.0.2:1", "100.64.0.5:1"]);
        // gagal pada alamat yang bukan last_ok tidak mengubah apa pun
        b.mark_ok(p, &lan);
        b.mark_failed(p, &ts);
        assert_eq!(order(&b, p)[0], "10.0.0.2:1");
    }

    #[test]
    fn discovery_replaces_route_priority_and_manual_removal_drops_fallback() {
        let mut b = RouteBook::new();
        let p = id(1);
        let a = ip("10.0.0.2:1");
        b.add(p, a.clone(), RouteSource::Lan);
        b.add(p, ip("100.64.0.5:1"), RouteSource::Tailscale);
        b.mark_ok(p, &a);
        b.replace_source(p, RouteSource::Lan, vec![ip("10.0.0.3:1")]);
        assert_eq!(order(&b, p), ["10.0.0.3:1", "100.64.0.5:1", "10.0.0.2:1"]);
        b.mark_ok(p, &ip("100.64.0.5:1"));
        b.remove(p, &ip("100.64.0.5:1"));
        assert_eq!(order(&b, p), ["10.0.0.3:1"]);
        assert!(b.persisted_addresses(p).is_empty());
    }

    #[test]
    fn dedup_keeps_highest_priority_source() {
        let mut b = RouteBook::new();
        let p = id(1);
        b.add(p, ip("10.0.0.2:1"), RouteSource::Manual);
        b.add(p, ip("10.0.0.2:1"), RouteSource::Lan);
        b.add(p, ip("10.0.0.2:1"), RouteSource::Ble);
        let o = b.attempt_order(p);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].1, RouteSource::Lan);
        // sumber lebih rendah tidak menurunkan
        b.add(p, ip("10.0.0.2:1"), RouteSource::Tailscale);
        assert_eq!(b.attempt_order(p)[0].1, RouteSource::Lan);
    }

    #[test]
    fn replace_source_replaces_only_that_source() {
        let mut b = RouteBook::new();
        let p = id(1);
        b.add(p, ip("10.0.0.2:1"), RouteSource::Lan);
        b.add(p, ip("10.0.0.3:1"), RouteSource::Lan);
        b.add(p, ip("m.example:1"), RouteSource::Manual);
        b.replace_source(
            p,
            RouteSource::Lan,
            vec![ip("10.0.0.3:1"), ip("10.0.0.4:1")],
        );
        assert_eq!(order(&b, p), ["10.0.0.3:1", "10.0.0.4:1", "m.example:1"]);
        b.replace_source(p, RouteSource::Lan, vec![]);
        assert_eq!(order(&b, p), ["m.example:1"]);
        b.replace_source(id(7), RouteSource::Tailscale, vec![ip("100.64.0.1:1")]);
        assert_eq!(order(&b, id(7)), ["100.64.0.1:1"]);
    }

    #[test]
    fn caps_are_per_source_and_never_evict_other_sources() {
        assert_eq!(MAX_TARGETS_PER_PEER, 22);
        let mut b = RouteBook::new();
        let p = id(1);
        b.add(p, RouteTarget::Ble("old".into()), RouteSource::Ble);
        b.add(p, ip("m.example:1"), RouteSource::Manual);
        b.add(p, ip("100.64.0.1:1"), RouteSource::Tailscale);
        for i in 0..MAX_LAN_TARGETS + 5 {
            b.add(p, ip(&format!("10.0.0.{}:1", i + 1)), RouteSource::Lan);
        }
        let o = order(&b, p);
        // sumber lain utuh; hanya LAN terpangkas ke 8 terbaru (yang tertua keluar)
        assert_eq!(o.len(), MAX_LAN_TARGETS + 3);
        assert!(o.contains(&"ble://old".to_string()));
        assert!(o.contains(&"m.example:1".to_string()));
        assert!(o.contains(&"100.64.0.1:1".to_string()));
        assert!(!o.contains(&"10.0.0.1:1".to_string()));
        assert!(!o.contains(&"10.0.0.5:1".to_string()));
        assert!(o.contains(&"10.0.0.6:1".to_string()));
        assert_eq!(o[MAX_LAN_TARGETS - 1], "10.0.0.13:1");
        // batas lain
        for i in 0..MAX_TAILSCALE_TARGETS + 2 {
            b.add(
                p,
                ip(&format!("100.64.1.{}:1", i + 1)),
                RouteSource::Tailscale,
            );
        }
        for i in 0..MAX_BLE_TARGETS + 2 {
            b.add(p, RouteTarget::Ble(format!("d{i}")), RouteSource::Ble);
        }
        for i in 0..MAX_MANUAL_TARGETS + 2 {
            b.add(p, ip(&format!("h{i}.example:1")), RouteSource::Manual);
        }
        let count = |s: RouteSource| b.attempt_order(p).iter().filter(|(_, x)| *x == s).count();
        assert_eq!(count(RouteSource::Lan), MAX_LAN_TARGETS);
        assert_eq!(count(RouteSource::Manual), MAX_MANUAL_TARGETS);
        assert_eq!(count(RouteSource::Tailscale), MAX_TAILSCALE_TARGETS);
        assert_eq!(count(RouteSource::Ble), MAX_BLE_TARGETS);
        assert_eq!(b.attempt_order(p).len(), MAX_TARGETS_PER_PEER);
    }

    #[test]
    fn cap_only_revokes_the_source_not_the_entry() {
        let mut b = RouteBook::new();
        let p = id(1);
        let both = ip("10.0.0.1:1");
        b.add(p, both.clone(), RouteSource::Manual);
        b.add(p, both.clone(), RouteSource::Lan);
        for i in 2..MAX_LAN_TARGETS + 3 {
            b.add(p, ip(&format!("10.0.0.{i}:1")), RouteSource::Lan);
        }
        // sumber LAN dicabut dari entri tertua, tetapi Manual tetap
        let o = b.attempt_order(p);
        let e = o.iter().find(|(t, _)| *t == both).unwrap();
        assert_eq!(e.1, RouteSource::Manual);
        assert_eq!(b.persisted_addresses(p), ["10.0.0.1:1"]);
    }

    #[test]
    fn cap_protects_last_ok() {
        let mut b = RouteBook::new();
        let p = id(1);
        let first = ip("10.0.0.1:1");
        b.add(p, first.clone(), RouteSource::Lan);
        b.mark_ok(p, &first);
        for i in 2..MAX_LAN_TARGETS + 4 {
            b.add(p, ip(&format!("10.0.0.{i}:1")), RouteSource::Lan);
        }
        let o = order(&b, p);
        assert_eq!(o.len(), MAX_LAN_TARGETS);
        assert_eq!(o[0], "10.0.0.1:1");
        // yang tertua kedua (bukan last_ok) yang keluar
        assert!(!o.contains(&"10.0.0.2:1".to_string()));
    }

    #[test]
    fn kind_and_class_combinations() {
        use RouteSource::*;
        let lo4 = ip("127.0.0.1:1");
        let lo6 = ip("[::1]:1");
        let lan = ip("192.168.1.2:1");
        let ts = ip("100.100.1.1:1");
        let tsv6 = ip("[fd7a:115c:a1e0::5]:1");
        let magic = ip("Mac.tail1234.ts.net:1");
        let ble = RouteTarget::Ble("x".into());
        assert_eq!(route_kind(&lo4, Lan), RouteKind::Loopback);
        assert_eq!(route_kind(&lo6, Manual), RouteKind::Loopback);
        assert_eq!(route_kind(&ip("localhost:1"), Manual), RouteKind::Loopback);
        assert_eq!(route_kind(&lan, Lan), RouteKind::Lan);
        assert_eq!(route_kind(&lan, Manual), RouteKind::Lan);
        assert_eq!(route_kind(&ip("peer.local:1"), Manual), RouteKind::Lan);
        assert_eq!(route_kind(&ts, Manual), RouteKind::Tailscale);
        assert_eq!(route_kind(&ts, Lan), RouteKind::Tailscale);
        assert_eq!(route_kind(&tsv6, Manual), RouteKind::Tailscale);
        assert_eq!(route_kind(&magic, Manual), RouteKind::Tailscale);
        assert_eq!(route_kind(&lan, Tailscale), RouteKind::Tailscale);
        assert_eq!(route_kind(&ble, Ble), RouteKind::Ble);
        assert_eq!(route_kind(&ble, Manual), RouteKind::Ble);
        assert_eq!(route_kind(&lan, Ble), RouteKind::Ble);

        for d in [None, Some(false), Some(true)] {
            assert_eq!(route_class(RouteKind::Lan, d), RouteClass::Fast);
            assert_eq!(route_class(RouteKind::Loopback, d), RouteClass::Fast);
            assert_eq!(route_class(RouteKind::Ble, d), RouteClass::Slow);
        }
        assert_eq!(route_class(RouteKind::Tailscale, None), RouteClass::Slow);
        assert_eq!(
            route_class(RouteKind::Tailscale, Some(false)),
            RouteClass::Slow
        );
        assert_eq!(
            route_class(RouteKind::Tailscale, Some(true)),
            RouteClass::Fast
        );
    }

    #[test]
    fn params_match_proto_constants() {
        let l = Limits::default();
        let f = params(RouteClass::Fast, &l);
        assert_eq!(f.class, RouteClass::Fast);
        assert_eq!(
            f.lease,
            (
                Duration::from_millis(750),
                Duration::from_millis(200),
                Duration::from_millis(500)
            )
        );
        assert_eq!(f.part_bytes, 16384);
        assert_eq!(f.data_io_timeout, Duration::from_secs(30));
        assert_eq!(f.max_file_bytes, l.max_file_bytes_fast);
        let s = params(RouteClass::Slow, &l);
        assert_eq!(
            s.lease,
            (
                Duration::from_millis(1500),
                Duration::from_millis(400),
                Duration::from_millis(1500)
            )
        );
        assert_eq!(s.part_bytes, 2048);
        assert_eq!(s.data_io_timeout, Duration::from_secs(120));
        assert_eq!(s.max_file_bytes, 5 * 1024 * 1024);
        let custom = Limits {
            max_file_bytes_slow: 7,
            ..Limits::default()
        };
        assert_eq!(params(RouteClass::Slow, &custom).max_file_bytes, 7);
    }

    #[test]
    fn active_route_and_class_follow_hint() {
        let mut b = RouteBook::new();
        let p = id(1);
        let l = Limits::default();
        assert_eq!(b.active(p), None);
        assert_eq!(b.route_class(p), None);
        assert!(b.params(p, &l).is_none());
        let ts = ip("100.64.0.5:1");
        b.add(p, ts.clone(), RouteSource::Tailscale);
        b.mark_ok(p, &ts);
        assert_eq!(b.active(p), Some((RouteKind::Tailscale, RouteClass::Slow)));
        assert_eq!(b.params(p, &l).unwrap().part_bytes, 2048);
        b.set_tailscale_direct(p, Some(true));
        assert_eq!(b.active(p), Some((RouteKind::Tailscale, RouteClass::Fast)));
        assert_eq!(b.params(p, &l).unwrap().part_bytes, 16384);
        b.set_tailscale_direct(p, None);
        assert_eq!(b.route_class(p), Some(RouteClass::Slow));
        assert_eq!(b.active_target(p), Some(&ts));
        b.clear_active(p);
        assert_eq!(b.active(p), None);
        // last_ok bertahan setelah clear_active
        assert_eq!(order(&b, p)[0], "100.64.0.5:1");
        // gagal pada rute aktif melepasnya
        b.mark_ok(p, &ts);
        b.mark_failed(p, &ts);
        assert_eq!(b.active(p), None);
    }

    #[test]
    fn mark_ok_unknown_target_sets_active_only() {
        let mut b = RouteBook::new();
        let p = id(1);
        b.add(p, ip("10.0.0.2:1"), RouteSource::Lan);
        b.mark_ok(p, &ip("10.0.0.99:1"));
        assert_eq!(b.active(p), Some((RouteKind::Lan, RouteClass::Fast)));
        assert_eq!(order(&b, p), ["10.0.0.2:1"]);
    }

    #[test]
    fn forget_clears_everything() {
        let mut b = RouteBook::new();
        let p = id(1);
        let a = ip("10.0.0.2:1");
        b.add(p, a.clone(), RouteSource::Lan);
        b.mark_ok(p, &a);
        b.set_tailscale_direct(p, Some(true));
        b.forget(p);
        assert!(b.attempt_order(p).is_empty());
        assert_eq!(b.active(p), None);
        assert!(b.persisted_addresses(p).is_empty());
    }

    #[test]
    fn peers_are_independent() {
        let mut b = RouteBook::new();
        b.add(id(1), ip("10.0.0.2:1"), RouteSource::Lan);
        b.add(id(2), ip("10.0.0.3:1"), RouteSource::Lan);
        b.forget(id(1));
        assert_eq!(order(&b, id(2)), ["10.0.0.3:1"]);
    }

    #[test]
    fn persisted_addresses_manual_and_remembered_then_restore() {
        let mut b = RouteBook::new();
        let p = id(1);
        let lan = ip("10.0.0.2:1");
        b.add(p, lan.clone(), RouteSource::Lan);
        b.add(p, ip("100.64.0.5:1"), RouteSource::Tailscale);
        b.add(p, ip("mac.example:24832"), RouteSource::Manual);
        assert_eq!(b.persisted_addresses(p), ["mac.example:24832"]);
        b.mark_ok(p, &lan);
        assert_eq!(
            b.persisted_addresses(p),
            ["last:10.0.0.2:1", "mac.example:24832"]
        );
        // last_ok yang juga Manual tidak mendapat salinan last:
        b.mark_ok(p, &ip("mac.example:24832"));
        assert_eq!(b.persisted_addresses(p), ["mac.example:24832"]);
        b.mark_ok(p, &lan);
        b.add(p, RouteTarget::Ble("dev".into()), RouteSource::Ble);
        let saved = b.persisted_addresses(p);

        let mut c = RouteBook::new();
        let mut input = saved.clone();
        input.push("bukan alamat".into());
        assert_eq!(c.restore(p, &input), 1);
        assert_eq!(order(&c, p), ["10.0.0.2:1", "mac.example:24832"]);
        let o = c.attempt_order(p);
        assert_eq!(o[0].1, RouteSource::Lan, "alamat ingatan bukan Manual");
        assert_eq!(o[1].1, RouteSource::Manual);
        // Ble tersimpan kembali sebagai sumber Ble (urutan terakhir)
        let mut d = RouteBook::new();
        d.restore(p, &["ble://dev".into(), "x.example:5".into()]);
        assert_eq!(order(&d, p), ["x.example:5", "ble://dev"]);
    }

    #[test]
    fn restore_infers_source_for_remembered_and_last_one_wins() {
        let p = id(1);
        let src_of = |saved: &[&str]| {
            let mut b = RouteBook::new();
            let v: Vec<String> = saved.iter().map(|s| s.to_string()).collect();
            assert_eq!(b.restore(p, &v), 0);
            b.attempt_order(p)
        };
        assert_eq!(src_of(&["last:100.64.0.9:1"])[0].1, RouteSource::Tailscale);
        assert_eq!(
            src_of(&["last:mac.t1.ts.net:1"])[0].1,
            RouteSource::Tailscale
        );
        assert_eq!(src_of(&["last:192.168.1.2:1"])[0].1, RouteSource::Lan);
        assert_eq!(src_of(&["last:h.example:1"])[0].1, RouteSource::Lan);
        assert_eq!(src_of(&["last:ble://x"])[0].1, RouteSource::Ble);
        // host bernama "last" bukan alamat ingatan
        let o = src_of(&["last:80"]);
        assert_eq!(o[0].0.to_string(), "last:80");
        assert_eq!(o[0].1, RouteSource::Manual);
        // beberapa last: -> yang terakhir menang, hanya satu entri
        let mut b = RouteBook::new();
        b.restore(p, &["last:10.0.0.1:1".into(), "last:10.0.0.2:1".into()]);
        assert_eq!(order(&b, p), ["10.0.0.2:1"]);
        assert_eq!(b.persisted_addresses(p), ["last:10.0.0.2:1"]);
        // last: tak sah dihitung
        assert_eq!(RouteBook::new().restore(p, &["last:???".into()]), 1);
    }

    fn lan_cycle(manual: &[&str]) {
        let p = id(1);
        let mut saved: Vec<String> = manual.iter().map(|s| s.to_string()).collect();
        for n in 1..=20 {
            let mut b = RouteBook::new();
            assert_eq!(b.restore(p, &saved), 0);
            let t = ip(&format!("192.168.1.{n}:24832"));
            b.replace_source(p, RouteSource::Lan, vec![t.clone()]);
            b.mark_ok(p, &t);
            saved = b.persisted_addresses(p);
            assert!(saved.len() <= manual.len() + 1, "siklus {n}: {saved:?}");
            for m in manual {
                assert!(saved.contains(&m.to_string()), "manual hilang: {saved:?}");
            }
        }
        // book baru: LAN lama diingat, lalu LAN tidak terlihat lagi
        let mut b = RouteBook::new();
        b.restore(p, &saved);
        b.add(p, ip("100.64.0.5:24832"), RouteSource::Tailscale);
        let o = order(&b, p);
        let lan_before: Vec<_> = o.iter().filter(|a| a.starts_with("192.168.1.")).collect();
        assert_eq!(lan_before.len(), 1);
        let ts_pos = o.iter().position(|a| a == "100.64.0.5:24832").unwrap();
        assert!(o.iter().position(|a| a.starts_with("192.168.1.")).unwrap() < ts_pos);
        b.replace_source(p, RouteSource::Lan, vec![]);
        let o = order(&b, p);
        assert!(
            o.last().is_some_and(|a| a.starts_with("192.168.1.")),
            "{o:?}"
        );
        assert!(o.contains(&"100.64.0.5:24832".to_string()));
        for m in manual {
            assert!(o.contains(&m.to_string()));
        }
    }

    #[test]
    fn remembered_address_is_used_as_fallback_after_failure() {
        let p = id(1);
        let lan = ip("192.168.1.5:24832");
        let saved: Vec<String> = vec![
            "last:192.168.1.5:24832".into(),
            "rumah.example:24832".into(),
        ];
        let mut b = RouteBook::new();
        b.restore(p, &saved);
        b.add(p, ip("100.64.0.5:24832"), RouteSource::Tailscale);
        assert_eq!(
            order(&b, p),
            [
                "192.168.1.5:24832",
                "rumah.example:24832",
                "100.64.0.5:24832"
            ]
        );
        b.mark_failed(p, &lan);
        assert_eq!(
            order(&b, p),
            [
                "rumah.example:24832",
                "100.64.0.5:24832",
                "192.168.1.5:24832"
            ]
        );
        assert_eq!(
            b.persisted_addresses(p),
            ["rumah.example:24832", "last:192.168.1.5:24832"]
        );

        // dikonfirmasi penemuan LAN: gagal sekali tidak mencabutnya
        let mut b = RouteBook::new();
        b.restore(p, &saved);
        b.replace_source(p, RouteSource::Lan, vec![lan.clone()]);
        b.mark_failed(p, &lan);
        assert_eq!(order(&b, p), ["192.168.1.5:24832", "rumah.example:24832"]);

        // Alamat ingatan yang juga Manual tetap muncul satu kali.
        let mut b = RouteBook::new();
        b.restore(
            p,
            &["192.168.1.5:24832".into(), "last:192.168.1.5:24832".into()],
        );
        b.mark_failed(p, &lan);
        assert_eq!(b.attempt_order(p), [(lan.clone(), RouteSource::Manual)]);

        // gagal pada alamat lain tidak menyentuh alamat ingatan
        let mut b = RouteBook::new();
        b.restore(p, &saved);
        b.mark_failed(p, &ip("rumah.example:24832"));
        assert_eq!(order(&b, p)[0], "192.168.1.5:24832");
    }

    #[test]
    fn r1_6_unbracketed_scoped_ipv6_is_bad_host() {
        assert_eq!(
            RouteTarget::parse_input("fe80::1%4", 24832),
            Err(RouteParseError::BadHost)
        );
        assert_eq!(
            RouteTarget::parse_input("fe80::1%4:80", 24832),
            Err(RouteParseError::BadHost)
        );
        assert_eq!(
            RouteTarget::parse_input("[fe80::1%4]", 24832)
                .unwrap()
                .to_string(),
            "[fe80::1%4]:24832"
        );
    }

    #[test]
    fn m1_remembered_address_does_not_accumulate_as_manual() {
        lan_cycle(&[]);
        lan_cycle(&["rumah.example:24832"]);
    }

    #[test]
    fn m2_lan_churn_does_not_evict_manual() {
        let mut b = RouteBook::new();
        let p = id(1);
        b.add(p, ip("rumah.example:24832"), RouteSource::Manual);
        let lans: Vec<RouteTarget> = (1..=16)
            .map(|n| ip(&format!("192.168.1.{n}:24832")))
            .collect();
        b.replace_source(p, RouteSource::Lan, lans);
        let o = b.attempt_order(p);
        assert!(o
            .iter()
            .any(|(t, s)| t.to_string() == "rumah.example:24832" && *s == RouteSource::Manual));
        assert!(o.iter().filter(|(_, s)| *s == RouteSource::Lan).count() <= MAX_LAN_TARGETS);
        assert_eq!(b.persisted_addresses(p), ["rumah.example:24832"]);

        // alamat yang sama dari Manual dan Lan: LAN berhenti melihat -> tetap Manual dan tersimpan
        let mut b = RouteBook::new();
        let x = ip("192.168.1.50:24832");
        b.add(p, x.clone(), RouteSource::Manual);
        b.add(p, x.clone(), RouteSource::Lan);
        assert_eq!(b.attempt_order(p)[0].1, RouteSource::Lan);
        b.replace_source(p, RouteSource::Lan, vec![]);
        assert_eq!(b.attempt_order(p), [(x, RouteSource::Manual)]);
        assert_eq!(b.persisted_addresses(p), ["192.168.1.50:24832"]);
    }

    #[test]
    fn parse_display_round_trip() {
        for s in [
            "1.2.3.4:24832",
            "[::1]:24832",
            "[fd7a:115c:a1e0::1]:1",
            "host:80",
            "my-host.example.com:65535",
            "mac.tail1.ts.net:24832",
            "[fe80::1%4]:1234",
            "ble://AA:BB:CC",
            "ble://id_1",
            "ble:80",
        ] {
            let t: RouteTarget = s.parse().unwrap();
            assert_eq!(t.to_string(), s, "{s}");
        }
        assert_eq!(
            "1.2.3.4:24832".parse::<RouteTarget>().unwrap(),
            RouteTarget::Ip(SocketAddr::from(([1, 2, 3, 4], 24832)))
        );
        assert_eq!(
            "Host.Example:9".parse::<RouteTarget>().unwrap(),
            RouteTarget::Host {
                host: "host.example".into(),
                port: 9
            }
        );
    }

    #[test]
    fn parse_rejects_invalid() {
        use RouteParseError::*;
        let err = |s: &str| s.parse::<RouteTarget>().unwrap_err();
        assert_eq!(err(""), Empty);
        assert_eq!(err("host"), MissingPort);
        assert_eq!(err("1.2.3.4"), MissingPort);
        assert_eq!(err("host:0"), BadPort);
        assert_eq!(err("host:65536"), BadPort);
        assert_eq!(err("host:+80"), BadPort);
        assert_eq!(err("host:"), BadPort);
        assert_eq!(err("1.2.3.4:0"), BadPort);
        assert_eq!(err("[::1]:0"), BadPort);
        assert_eq!(err("1.2.3.4:99999"), BadPort);
        assert_eq!(err("::1:24832"), BadHost);
        assert_eq!(err("999.1.1.1:80"), BadHost);
        assert_eq!(err(":80"), BadHost);
        assert_eq!(err("a b:80"), BadHost);
        assert_eq!(err(".a:80"), BadHost);
        assert_eq!(err("a..b:80"), BadHost);
        assert_eq!(err("a-:80"), BadHost);
        assert_eq!(err("-a:80"), BadHost);
        assert_eq!(err("a_b.local:80"), BadHost);
        assert_eq!(err("-bad:80"), BadHost);
        assert_eq!(err("a..:80"), BadHost);
        assert_eq!(err(".:80"), BadHost);
        assert_eq!(err("[fe80::1%0]:80"), BadAddress);
        assert_eq!(err("[fe80::1%x]:80"), BadAddress);
        assert_eq!(err("[host]:80"), BadAddress);
        assert_eq!(err("[::1]"), BadAddress);
        assert_eq!(err("ble://"), BadBleId);
        assert_eq!(err("ble://a b"), BadBleId);
        assert_eq!(err("ble:"), BadPort);
        assert_eq!(err(&format!("ble://{}", "x".repeat(65))), BadBleId);
        assert_eq!(err(&format!("{}:80", "a".repeat(64))), BadHost);
        assert_eq!(err(&format!("{}:80", "a.".repeat(130) + "a")), BadHost);
        assert!(!err("host").to_string().is_empty());
        assert!(format!("ble://{}", "x".repeat(64))
            .parse::<RouteTarget>()
            .is_ok());
    }

    #[test]
    fn trailing_dot_is_normalized_by_from_str() {
        assert_eq!(
            "Mac.Tail1.ts.net.:24832"
                .parse::<RouteTarget>()
                .unwrap()
                .to_string(),
            "mac.tail1.ts.net:24832"
        );
        assert!(valid_host("a.b."));
        assert!(!valid_host("a.b.."));
        assert!(!valid_host("."));
        assert!(!valid_host("1.2.3.4."));
    }

    #[test]
    fn ble_prefix_and_plain_ble_host() {
        assert_eq!(
            "ble:80".parse::<RouteTarget>().unwrap(),
            RouteTarget::Host {
                host: "ble".into(),
                port: 80
            }
        );
        let t = RouteTarget::Ble("AA:BB".into());
        assert_eq!(t.to_string(), "ble://AA:BB");
        assert_eq!(t.to_string().parse::<RouteTarget>().unwrap(), t);
        assert!(RouteTarget::parse_input("ble://x", 24832).is_err());
    }

    #[test]
    fn ipv6_scope_round_trips() {
        let t = RouteTarget::parse_input("[fe80::1%4]:1234", 24832).unwrap();
        match &t {
            RouteTarget::Ip(SocketAddr::V6(a)) => assert_eq!(a.scope_id(), 4),
            other => panic!("{other:?}"),
        }
        assert_eq!(t.to_string(), "[fe80::1%4]:1234");
        assert_eq!(t.to_string().parse::<RouteTarget>().unwrap(), t);
        let d = RouteTarget::parse_input("[fe80::1%4]", 24832).unwrap();
        assert_eq!(d.to_string(), "[fe80::1%4]:24832");
    }

    #[test]
    fn input_grammar_table_and_round_trip() {
        for (input, port, want) in input_grammar_cases() {
            let got = RouteTarget::parse_input(input, *port);
            match want {
                None => assert!(got.is_err(), "{input:?} harus ditolak, dapat {got:?}"),
                Some(canon) => {
                    let t = got.unwrap_or_else(|e| panic!("{input:?}: {e}"));
                    assert_eq!(&t.to_string(), canon, "{input:?}");
                    assert_eq!(&t.to_string().parse::<RouteTarget>(), &Ok(t), "{input:?}");
                }
            }
            // setiap bentuk kanonis juga sah lewat FromStr
            if let Some(canon) = want {
                assert!(canon.parse::<RouteTarget>().is_ok(), "{canon:?}");
            }
        }
        assert!("-bad:80".parse::<RouteTarget>().is_err());
        assert!("a_b.local:80".parse::<RouteTarget>().is_err());
    }
}
