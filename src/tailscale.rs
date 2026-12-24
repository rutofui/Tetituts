//! Deteksi Tailscale dan kandidat tailnet.
//!
//! Tailscale dideteksi dengan menjalankan CLI `tailscale status --json` (batas waktu
//! [`STATUS_TIMEOUT`] = 2 s); LocalAPI ditolak. Engine memanggilnya saat start, berkala
//! (`NetTuning::tailscale_auto`, bawaan 60 s dengan backoff; C-1 review akhir), dan atas
//! permintaan pengguna (`EngineCommand::ProbeTailscale`). Berkas ini tidak menyentuh jaringan
//! sendiri.
//!
//! Keputusan desain:
//! - [`status`]/[`status_with`] tidak mengembalikan `Result`: setiap kegagalan sudah punya arti
//!   pada [`TailscaleState`] (CLI tidak ada = `Absent`, daemon mati/belum masuk/exit non-nol =
//!   `Stopped`, galat urai/batas waktu/galat lain = `Unknown`), dan penjelasan manusiawi ada di
//!   [`TailscaleStatus::detail`]. Engine cukup memanggil `view()`/`candidates()`.
//! - [`parse_status`] murni dan mengembalikan `io::Result` (JSON rusak = `InvalidData`).
//! - Kandidat: `addresses` = IP peer (urutan CLI) lalu nama MagicDNS (tanpa titik akhir) bila ada,
//!   agar pengguna dapat memakai MagicDNS; alamat tetap ada di depan untuk pemakai yang hanya
//!   membaca elemen pertama. `paired_hint` di sini selalu `false`; engine (`Net::candidates`)
//!   mengisinya untuk node yang IP-nya sudah diautentikasi sebagai peer tepercaya.
//! - Keluaran CLI tidak dipercaya (nama dikendalikan peer, termasuk node bersama dari tailnet
//!   lain): `HostName` disaring [`sanitize_name`]; `DNSName` hanya disimpan bila
//!   `routes::valid_host` (huruf kecil); `TailscaleIPs` didedup dan hanya yang
//!   [`is_tailscale_addr`]. Peer yang disimpan <= [`MAX_TS_PEERS`]: peer online dengan >= 1 IP
//!   Tailscale didahulukan (urutan kunci JSON acak terhadap status online), sisa kuota diisi
//!   peer lain; kelebihan hanya dihitung. Lalu diurutkan stabil; kandidat <= [`MAX_TS_CANDIDATES`].

use std::ffi::OsStr;
use std::io::{self, Read};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::Deserialize;

use crate::engine::api::{CandidateSource, CandidateView, TailscaleState, TailscaleView};

/// Kontrak: fungsi murni ada di `routes`; tidak diduplikasi.
pub use crate::routes::is_tailscale_addr;

/// Batas waktu `tailscale status --json`.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
/// Batas keluaran standar yang dibaca dari CLI.
pub const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
/// Batas peer yang diurai dari satu keluaran (sisanya dibuang saat penguraian).
pub const MAX_TS_PEERS: usize = 256;
/// Batas kandidat yang dikembalikan [`TailscaleStatus::candidates`].
pub const MAX_TS_CANDIDATES: usize = 256;
/// Batas panjang nama tampil (byte) setelah disaring.
const MAX_NAME_BYTES: usize = 63;
/// Batas keluaran galat yang disimpan untuk `detail`.
const MAX_STDERR_BYTES: usize = 16 * 1024;
/// Lama menunggu pembaca pipa setelah proses selesai.
const READER_GRACE: Duration = Duration::from_millis(500);

#[cfg(windows)]
const CLI_NAME: &str = "tailscale.exe";
#[cfg(not(windows))]
const CLI_NAME: &str = "tailscale";

/// Satu node tailnet (diri sendiri atau peer).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TsNode {
    /// `HostName` yang sudah disaring [`sanitize_name`] ("" bila hilang/kosong setelah disaring).
    pub host_name: String,
    /// Nama MagicDNS penuh huruf kecil tanpa titik akhir; "" bila tidak ada atau bukan
    /// `routes::valid_host`.
    pub dns_name: String,
    /// `TailscaleIPs` yang valid sebagai IP dan [`is_tailscale_addr`], tanpa duplikat (urutan
    /// pertama dipertahankan).
    pub ips: Vec<IpAddr>,
    pub online: bool,
    /// `OS` ("" bila hilang).
    pub os: String,
    /// Jalur aktif menurut CLI. `Some(true)` untuk koneksi langsung,
    /// `Some(false)` untuk DERP/peer relay, `None` saat idle atau tidak diketahui.
    pub direct: Option<bool>,
}

impl TsNode {
    /// Nama tampilan: `host_name`, cadangan label pertama `dns_name`.
    pub fn display_name(&self) -> String {
        if !self.host_name.is_empty() {
            return self.host_name.clone();
        }
        self.dns_name.split('.').next().unwrap_or("").to_string()
    }

    /// IP lalu nama MagicDNS (bila ada); dipakai `view()` dan `candidates()`.
    fn addresses(&self) -> Vec<String> {
        let mut a: Vec<String> = self.ips.iter().map(|ip| ip.to_string()).collect();
        if !self.dns_name.is_empty() {
            a.push(self.dns_name.clone());
        }
        a
    }
}

/// Menyaring nama yang dikendalikan peer: membuang karakter kontrol (termasuk `\n`, `\r`, `\t`,
/// BEL), karakter format/bidi/lebar nol (U+00AD, U+061C, U+180E, U+200B-U+200F, U+202A-U+202E,
/// U+2060-U+2069, U+FEFF, U+FFF9-U+FFFB) serta pemisah baris/paragraf U+2028/U+2029, memangkas
/// spasi tepi, lalu memotong <= 63 byte pada batas karakter.
pub fn sanitize_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    *c,
                    '\u{00AD}'
                        | '\u{061C}'
                        | '\u{180E}'
                        | '\u{200B}'..='\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                        | '\u{FFF9}'..='\u{FFFB}'
                )
        })
        .collect();
    let t = cleaned.trim();
    let mut end = t.len().min(MAX_NAME_BYTES);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    t[..end].trim_end().to_string()
}

/// Hasil deteksi Tailscale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailscaleStatus {
    pub state: TailscaleState,
    /// Node lokal (`Self`), bila ada di JSON.
    pub self_node: Option<TsNode>,
    /// Peer, diurutkan stabil menurut (nama kecil, `dns_name`, IP pertama).
    pub peers: Vec<TsNode>,
    /// Penjelasan untuk state selain `Running` (belum masuk vs mati, galat, batas waktu).
    /// Untuk state selain `Running`: penjelasan. Untuk `Running`: hanya catatan pemotongan peer
    /// ("peer dipotong: 256 dari N"), selain itu `None`.
    pub detail: Option<String>,
}

impl TailscaleStatus {
    fn bare(state: TailscaleState, detail: impl Into<String>) -> Self {
        TailscaleStatus {
            state,
            self_node: None,
            peers: Vec::new(),
            detail: Some(detail.into()),
        }
    }

    /// Tampilan untuk `AppState.me.tailscale`: alamat node lokal (hanya bila `Running`), yaitu IP
    /// diri lalu nama MagicDNS diri bila sah (format sama dengan `candidates()`), beserta
    /// detail pemeriksaan (mis. `NeedsLogin`) agar UI dapat menampilkan sebabnya.
    pub fn view(&self) -> TailscaleView {
        let addresses = match (&self.state, &self.self_node) {
            (TailscaleState::Running, Some(n)) => n.addresses(),
            _ => Vec::new(),
        };
        TailscaleView {
            state: self.state,
            addresses,
            detail: self.detail.clone(),
        }
    }

    /// Kandidat "Cari di Tailscale": hanya saat `Running`, peer online dengan >= 1 IP.
    /// `addresses` = IP lalu nama MagicDNS; `paired_hint` false.
    pub fn candidates(&self) -> Vec<CandidateView> {
        if self.state != TailscaleState::Running {
            return Vec::new();
        }
        self.peers
            .iter()
            .filter(|p| p.online && !p.ips.is_empty())
            .take(MAX_TS_CANDIDATES)
            .map(|p| CandidateView {
                name: p.display_name(),
                addresses: p.addresses(),
                source: CandidateSource::Tailscale,
                paired_hint: false,
                ble_id: None,
                rssi: None,
            })
            .collect()
    }
}

// ------------------------------------------------------------------ parse

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawNode {
    #[serde(rename = "HostName")]
    host_name: Option<String>,
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<String>>,
    #[serde(rename = "Online")]
    online: Option<bool>,
    #[serde(rename = "OS")]
    os: Option<String>,
    #[serde(rename = "Active")]
    active: Option<bool>,
    #[serde(rename = "PeerRelay")]
    peer_relay: Option<String>,
    #[serde(rename = "Relay")]
    relay: Option<String>,
    #[serde(rename = "CurAddr")]
    cur_addr: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawStatus {
    #[serde(rename = "BackendState")]
    backend_state: Option<String>,
    #[serde(rename = "Self")]
    self_node: Option<RawNode>,
    #[serde(rename = "Peer")]
    peers: Option<LimitedPeers>,
}

/// Peta `Peer` yang menyimpan paling banyak [`MAX_TS_PEERS`] node, peer online ber-IP Tailscale
/// lebih dulu (sisanya hanya dihitung). Ukuran masukan sudah dibatasi `MAX_STATUS_BYTES`.
#[derive(Default)]
struct LimitedPeers {
    nodes: Vec<RawNode>,
    total: usize,
}

impl<'de> Deserialize<'de> for LimitedPeers {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LimitedPeers;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("peta peer")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<LimitedPeers, A::Error> {
                let mut out = LimitedPeers::default();
                let mut rest = Vec::new();
                while m.next_key::<IgnoredAny>()?.is_some() {
                    out.total += 1;
                    let n = m.next_value::<RawNode>()?;
                    if n.usable() {
                        if out.nodes.len() < MAX_TS_PEERS {
                            out.nodes.push(n);
                        }
                    } else if rest.len() < MAX_TS_PEERS {
                        rest.push(n);
                    }
                }
                let room = MAX_TS_PEERS - out.nodes.len();
                out.nodes.extend(rest.into_iter().take(room));
                Ok(out)
            }
        }
        d.deserialize_map(V)
    }
}

impl RawNode {
    /// Online dengan >= 1 IP Tailscale (calon kandidat).
    fn usable(&self) -> bool {
        self.online == Some(true)
            && self
                .ips
                .iter()
                .flatten()
                .any(|s| s.trim().parse::<IpAddr>().is_ok_and(is_tailscale_addr))
    }

    fn into_node(self) -> TsNode {
        // An idle peer can still have a home DERP region. Mirror the active
        // status check in the CLI and tolerate versions without Active.
        let populated =
            |field: &Option<String>| field.as_deref().is_some_and(|s| !s.trim().is_empty());
        let direct = if self.active == Some(false) || self.online == Some(false) {
            None
        } else if populated(&self.cur_addr) {
            Some(true)
        } else if populated(&self.peer_relay) || populated(&self.relay) {
            Some(false)
        } else {
            None
        };
        let dns = self
            .dns_name
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_lowercase();
        let mut ips: Vec<IpAddr> = Vec::new();
        for ip in self
            .ips
            .unwrap_or_default()
            .iter()
            .filter_map(|s| s.trim().parse::<IpAddr>().ok())
            .filter(|ip| is_tailscale_addr(*ip))
        {
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        TsNode {
            host_name: sanitize_name(&self.host_name.unwrap_or_default()),
            dns_name: if crate::routes::valid_host(&dns) {
                dns
            } else {
                String::new()
            },
            ips,
            online: self.online.unwrap_or(false),
            os: self.os.unwrap_or_default(),
            direct,
        }
    }
}

/// Mengurai keluaran `tailscale status --json`. Field tak dikenal diabaikan, field hilang
/// ditoleransi. `BackendState`: "Running" = `Running`; "NeedsLogin", "NeedsMachineAuth",
/// "Stopped", "Starting", "NoState" = `Stopped` (dengan `detail` pembeda); hilang/tak dikenal =
/// `Unknown`. Masukan disaring dan dibatasi (lihat dok modul). JSON rusak atau bukan objek = `InvalidData`.
pub fn parse_status(json: &[u8]) -> io::Result<TailscaleStatus> {
    let raw: RawStatus = serde_json::from_slice(json)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON tailscale: {e}")))?;
    let (state, detail) = match raw.backend_state.as_deref() {
        Some("Running") => (TailscaleState::Running, None),
        Some("NeedsLogin") => (
            TailscaleState::Stopped,
            Some("Sign in to Tailscale to connect.".to_string()),
        ),
        Some("NeedsMachineAuth") => (
            TailscaleState::Stopped,
            Some("Tailscale is waiting for device approval.".to_string()),
        ),
        Some("Stopped") => (
            TailscaleState::Stopped,
            Some("Tailscale is stopped.".to_string()),
        ),
        Some("Starting") => (
            TailscaleState::Stopped,
            Some("Tailscale is starting.".to_string()),
        ),
        Some("NoState") => (
            TailscaleState::Stopped,
            Some("Tailscale has not reported its status yet.".to_string()),
        ),
        Some(other) => (
            TailscaleState::Unknown,
            Some(format!("Unrecognized Tailscale backend state: {other}")),
        ),
        None => (
            TailscaleState::Unknown,
            Some("Tailscale did not report a backend state.".to_string()),
        ),
    };
    let limited = raw.peers.unwrap_or_default();
    let detail = match (&state, limited.total > MAX_TS_PEERS) {
        (TailscaleState::Running, true) => Some(format!(
            "Showing {MAX_TS_PEERS} of {} Tailscale peers",
            limited.total
        )),
        _ => detail,
    };
    let mut peers: Vec<TsNode> = limited.nodes.into_iter().map(RawNode::into_node).collect();
    peers.sort_by_cached_key(|p| {
        (
            p.display_name().to_lowercase(),
            p.dns_name.clone(),
            p.ips.first().copied(),
        )
    });
    Ok(TailscaleStatus {
        state,
        self_node: raw.self_node.map(RawNode::into_node),
        peers,
        detail,
    })
}

// ------------------------------------------------------------------ locate

/// Mencari CLI Tailscale: lokasi baku OS, lalu direktori absolut di `PATH`.
pub fn locate_cli() -> Option<PathBuf> {
    locate_in(std::env::var_os("PATH").as_deref(), &common_locations())
}

/// Pencarian murni: `candidates` lalu tiap entri absolut `path_var` + nama CLI; hanya yang
/// ada dan berupa berkas yang cocok.
pub fn locate_in(path_var: Option<&OsStr>, candidates: &[PathBuf]) -> Option<PathBuf> {
    locate_all_in(path_var, candidates).into_iter().next()
}

/// Semua kandidat CLI Tailscale yang ada, dalam urutan prioritas [`locate_in`] tanpa duplikat.
fn locate_all_in(path_var: Option<&OsStr>, candidates: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut push = |c: PathBuf| {
        if c.is_absolute() && c.is_file() && !found.contains(&c) {
            found.push(c);
        }
    };
    for c in candidates {
        push(c.clone());
    }
    if let Some(p) = path_var {
        for dir in std::env::split_paths(p) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            push(dir.join(CLI_NAME));
        }
    }
    found
}

fn common_locations() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        [
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
    #[cfg(windows)]
    {
        let mut v = Vec::new();
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            v.push(PathBuf::from(pf).join("Tailscale").join("tailscale.exe"));
        }
        let fixed = PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe");
        if !v.contains(&fixed) {
            v.push(fixed);
        }
        v
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        [
            "/usr/bin/tailscale",
            "/usr/sbin/tailscale",
            "/usr/local/bin/tailscale",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
}

// ------------------------------------------------------------------ run

/// Mendeteksi Tailscale: cari CLI lalu [`status_with`] dengan [`STATUS_TIMEOUT`].
/// Blokir paling lama sekitar `STATUS_TIMEOUT`; engine memanggilnya dari utas kerja.
pub fn status() -> TailscaleStatus {
    let candidates = locate_all_in(std::env::var_os("PATH").as_deref(), &common_locations());
    status_from(&candidates, STATUS_TIMEOUT)
}

/// Coba kandidat CLI berurutan dalam satu anggaran `timeout`. Berhenti begitu ada
/// kandidat yang berhasil berbicara dengan daemon (`Running`/`Stopped`); bila kandidat
/// pertama gagal dijalankan atau mengeluarkan keluaran tak terurai (`Unknown`), coba
/// kandidat berikutnya selama sisa anggaran waktu masih ada.
fn status_from(candidates: &[PathBuf], timeout: Duration) -> TailscaleStatus {
    if candidates.is_empty() {
        return TailscaleStatus::bare(TailscaleState::Absent, "Tailscale CLI not found");
    }
    let deadline = Instant::now() + timeout;
    let mut first_err: Option<TailscaleStatus> = None;
    for cli in candidates {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let s = status_with(cli, remaining);
        if matches!(s.state, TailscaleState::Running | TailscaleState::Stopped) {
            return s;
        }
        if first_err.is_none()
            || first_err
                .as_ref()
                .is_some_and(|e| e.state == TailscaleState::Absent)
        {
            first_err = Some(s);
        }
    }
    first_err
        .unwrap_or_else(|| TailscaleStatus::bare(TailscaleState::Absent, "Tailscale CLI not found"))
}

fn read_limited<R: Read + Send + 'static>(
    mut r: R,
    limit: usize,
) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut r).take(limit as u64 + 1).read_to_end(&mut buf);
        let over = buf.len() > limit;
        buf.truncate(limit);
        // Lanjutkan menguras agar proses tidak macet menulis, tanpa menyimpan.
        let _ = io::copy(&mut r, &mut io::sink());
        let _ = tx.send((buf, over));
    });
    rx
}

/// Menjalankan `<cli> status --json` (stdin null, stdout/stderr dipipa dan dibaca di utas,
/// stdout <= [`MAX_STATUS_BYTES`]). Lewat `timeout`: proses di-kill lalu di-wait (tanpa zombie),
/// hasil `Unknown`. CLI tidak ada = `Absent`; exit non-nol = `Stopped` (detail dari stderr);
/// galat urai = `Unknown` dengan detail.
///
/// Catatan batas waktu: hanya proses anak langsung yang di-kill. Bila anak memiliki cucu yang
/// mewarisi pipa stdout/stderr, utas pembaca dapat bertahan sampai pipa itu tertutup (tanpa
/// memblokir pemanggil), dan stdout yang belum terbaca dalam `READER_GRACE` dianggap kosong
/// (hasil `Unknown`). Kelompok proses tidak dibuat/dibunuh karena tidak ada dependensi `libc`.
pub fn status_with(cli: &Path, timeout: Duration) -> TailscaleStatus {
    let mut cmd = Command::new(cli);
    #[cfg(target_os = "macos")]
    {
        // `/Applications/Tailscale.app/Contents/MacOS/Tailscale` memeriksa `TAILSCALE_BE_CLI`
        // atau `TERM` untuk membedakan mode CLI dan peluncuran GUI. Aplikasi GUI macOS yang
        // dibuka lewat LaunchServices tidak punya `TERM`, sehingga Tailscale.app mencoba
        // membuka instans GUI kedua lalu keluar 0 dengan teks galat alih-alih JSON.
        cmd.env("TAILSCALE_BE_CLI", "1");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: aplikasi GUI tidak boleh memunculkan jendela konsol tiap probe.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = match cmd
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return TailscaleStatus::bare(
                TailscaleState::Absent,
                format!("Tailscale CLI not found: {}", cli.display()),
            )
        }
        Err(e) => {
            return TailscaleStatus::bare(
                TailscaleState::Unknown,
                format!("Could not run {}: {e}", cli.display()),
            )
        }
    };
    let out_rx = child
        .stdout
        .take()
        .map(|s| read_limited(s, MAX_STATUS_BYTES));
    let err_rx = child
        .stderr
        .take()
        .map(|s| read_limited(s, MAX_STDERR_BYTES));

    let deadline = Instant::now() + timeout;
    let exit = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return TailscaleStatus::bare(
                    TailscaleState::Unknown,
                    format!("Could not wait for the Tailscale process: {e}"),
                );
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return TailscaleStatus::bare(
                TailscaleState::Unknown,
                format!(
                    "tailscale status timed out after {} ms (process terminated)",
                    timeout.as_millis()
                ),
            );
        }
        thread::sleep(Duration::from_millis(10));
    };

    let (stdout, over) = out_rx
        .and_then(|rx| rx.recv_timeout(READER_GRACE).ok())
        .unwrap_or_default();
    let (stderr, _) = err_rx
        .and_then(|rx| rx.recv_timeout(READER_GRACE).ok())
        .unwrap_or_default();

    if !exit.success() {
        let msg = String::from_utf8_lossy(&stderr);
        let first = msg
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        let detail = if first.is_empty() {
            format!("tailscale status failed ({exit})")
        } else {
            format!("tailscale status failed ({exit}): {first}")
        };
        return TailscaleStatus::bare(TailscaleState::Stopped, detail);
    }
    if over {
        return TailscaleStatus::bare(
            TailscaleState::Unknown,
            format!("Tailscale output exceeds {MAX_STATUS_BYTES} bytes"),
        );
    }
    parse_status(&stdout)
        .unwrap_or_else(|e| TailscaleStatus::bare(TailscaleState::Unknown, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::ws16::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn parse_stopped_and_needs_login_differ_by_detail() {
        let s = parse_status(TS_STOPPED.as_bytes()).unwrap();
        assert_eq!(s.state, TailscaleState::Stopped);
        assert!(s.detail.as_deref().unwrap().contains("stopped"));
        assert!(s.peers.is_empty());
        assert_eq!(s.view().addresses, Vec::<String>::new());
        assert!(s.candidates().is_empty());

        let l = parse_status(TS_NEEDS_LOGIN.as_bytes()).unwrap();
        assert_eq!(l.state, TailscaleState::Stopped);
        assert!(l.detail.as_deref().unwrap().contains("Sign in"));
        assert_ne!(s.detail, l.detail);

        let starting = parse_status(br#"{"BackendState":"Starting"}"#).unwrap();
        assert_eq!(starting.state, TailscaleState::Stopped);
        assert_eq!(
            starting.view().detail.as_deref(),
            Some("Tailscale is starting.")
        );
        assert!(starting.candidates().is_empty());
    }

    #[test]
    fn parse_running_no_peers() {
        let s = parse_status(TS_RUNNING_NO_PEERS.as_bytes()).unwrap();
        assert_eq!(s.state, TailscaleState::Running);
        assert_eq!(s.detail, None);
        assert!(s.peers.is_empty());
        let me = s.self_node.as_ref().unwrap();
        assert_eq!(me.host_name, "meja-kerja");
        assert_eq!(me.dns_name, "meja-kerja.contoh-tailnet.ts.net");
        assert_eq!(me.os, "macOS");
        assert_eq!(me.ips, vec![ip("100.101.102.1"), ip("fd7a:115c:a1e0::1")]);
        assert!(me.ips.iter().all(|i| is_tailscale_addr(*i)));
        assert_eq!(
            s.view(),
            TailscaleView {
                state: TailscaleState::Running,
                addresses: vec![
                    "100.101.102.1".into(),
                    "fd7a:115c:a1e0::1".into(),
                    "meja-kerja.contoh-tailnet.ts.net".into()
                ],
                detail: None,
            }
        );
        assert!(s.candidates().is_empty());
    }

    #[test]
    fn active_path_requires_current_evidence_and_accepts_peer_relays() {
        let direct = |data: &str| {
            serde_json::from_str::<RawNode>(data)
                .unwrap()
                .into_node()
                .direct
        };
        assert_eq!(direct(r#"{"Active":false,"Relay":"sea"}"#), None);
        assert_eq!(direct(r#"{"Active":false,"CurAddr":"192.0.2.1:8"}"#), None);
        assert_eq!(
            direct(r#"{"Active":true,"CurAddr":"","PeerRelay":"100.66.2.5:8:vni:1"}"#),
            Some(false)
        );
        assert_eq!(
            direct(r#"{"Active":true,"CurAddr":"192.0.2.1:8","Relay":"sea"}"#),
            Some(true)
        );
        assert_eq!(direct(r#"{"Active":true,"CurAddr":" ","Relay":" "}"#), None);
        assert_eq!(direct(r#"{"Online":false,"CurAddr":"192.0.2.1:8"}"#), None);
        // Older CLI versions may omit Active.
        assert_eq!(direct(r#"{"Relay":"sea"}"#), Some(false));
    }

    #[test]
    fn parse_peers_sorted_direct_relay_offline() {
        let s = parse_status(TS_RUNNING_PEER_OFFLINE.as_bytes()).unwrap();
        let names: Vec<_> = s.peers.iter().map(|p| p.host_name.as_str()).collect();
        assert_eq!(names, ["laptop-ani", "ponsel-cici", "tablet-budi"]);
        let (ani, cici, budi) = (&s.peers[0], &s.peers[1], &s.peers[2]);
        assert!(ani.online);
        assert_eq!(ani.direct, Some(true));
        assert_eq!(ani.os, "windows");
        assert!(cici.online);
        assert_eq!(cici.direct, Some(false));
        assert_eq!(cici.ips, vec![ip("100.101.102.30")]);
        assert!(!budi.online);
        assert_eq!(budi.direct, None);
        assert_eq!(budi.os, "");
    }

    #[test]
    fn candidates_only_online_with_ips_and_magicdns() {
        let s = parse_status(TS_RUNNING_PEER_OFFLINE.as_bytes()).unwrap();
        let c = s.candidates();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].name, "laptop-ani");
        assert_eq!(
            c[0].addresses,
            vec![
                "100.101.102.10".to_string(),
                "fd7a:115c:a1e0::10".to_string(),
                "laptop-ani.contoh-tailnet.ts.net".to_string()
            ]
        );
        assert_eq!(c[1].name, "ponsel-cici");
        assert_eq!(c[1].addresses[0], "100.101.102.30");
        for k in &c {
            assert_eq!(k.source, CandidateSource::Tailscale);
            assert!(!k.paired_hint);
            assert_eq!(k.ble_id, None);
        }
    }

    #[test]
    fn candidate_name_falls_back_to_dns_label_and_skips_no_ip() {
        let json = br#"{"BackendState":"Running","Peer":{
            "a":{"DNSName":"mesin-x.tn.ts.net.","TailscaleIPs":["100.64.0.5","bukan-ip"],"Online":true},
            "b":{"HostName":"tanpa-ip","Online":true,"TailscaleIPs":["xyz"]},
            "c":{"HostName":"kosong","Online":true}}}"#;
        let s = parse_status(json).unwrap();
        let c = s.candidates();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "mesin-x");
        assert_eq!(c[0].addresses, ["100.64.0.5", "mesin-x.tn.ts.net"]);
        assert_eq!(s.self_node, None);
    }

    #[test]
    fn parse_tolerant_and_errors() {
        assert_eq!(parse_status(b"{}").unwrap().state, TailscaleState::Unknown);
        let odd = parse_status(br#"{"BackendState":"Aneh","Extra":[1,2]}"#).unwrap();
        assert_eq!(odd.state, TailscaleState::Unknown);
        assert!(odd.detail.unwrap().contains("Aneh"));
        for bad in [&b"bukan json"[..], b"", b"[1,2]", b"{\"BackendState\": 5}"] {
            let e = parse_status(bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        }
        let truncated = &TS_RUNNING_PEER_OFFLINE.as_bytes()[..200];
        assert!(parse_status(truncated).is_err());
    }

    #[test]
    fn hostile_names_and_addresses_are_sanitized() {
        let s = parse_status(TS_RUNNING_HOSTILE.as_bytes()).unwrap();
        for p in &s.peers {
            let n = p.display_name();
            assert!(n.len() <= 63);
            assert!(!n
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{202E}' | '\u{200F}' | '\u{2066}')));
            assert!(!p.host_name.contains('\n'));
        }
        let c = s.candidates();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].name, "mac");
        assert_eq!(c[0].addresses, ["100.64.0.2", "mac.tail1.ts.net"]);
        assert_eq!(c[1].name, "xevil<script>");
        assert_eq!(c[1].addresses, ["100.64.0.1"]);
        assert_eq!(s.detail, None);
    }

    #[test]
    fn sanitize_name_cases() {
        assert_eq!(sanitize_name("  a\u{FEFF}b\u{61C}\u{202A}c\t "), "abc");
        assert_eq!(sanitize_name("\u{7}\n"), "");
        for c in [
            '\u{2028}', '\u{2029}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{AD}', '\u{180E}',
            '\u{2060}', '\u{2064}', '\u{FFF9}', '\u{FFFB}',
        ] {
            assert_eq!(
                sanitize_name(&format!("ma{c}c")),
                "mac",
                "U+{:04X}",
                c as u32
            );
        }
        let long = "é".repeat(100);
        let n = sanitize_name(&long);
        assert!(n.len() <= 63 && n.len() == 62);
        assert_eq!(sanitize_name(&"a".repeat(100)).len(), 63);
    }

    #[test]
    fn view_addresses_match_candidates_format() {
        let s = parse_status(TS_RUNNING_NO_PEERS.as_bytes()).unwrap();
        assert_eq!(
            s.view().addresses,
            [
                "100.101.102.1",
                "fd7a:115c:a1e0::1",
                "meja-kerja.contoh-tailnet.ts.net"
            ]
        );
    }

    #[test]
    fn many_peers_are_capped_with_note() {
        let json = ts_running_many_peers(40_000);
        let s = parse_status(json.as_bytes()).unwrap();
        assert_eq!(s.state, TailscaleState::Running);
        assert!(s.peers.len() <= MAX_TS_PEERS);
        assert!(s.candidates().len() <= MAX_TS_CANDIDATES);
        let d = s.detail.unwrap();
        assert!(d.contains("Showing") && d.contains("40000"), "{d}");
        let ok = parse_status(ts_running_many_peers(MAX_TS_PEERS).as_bytes()).unwrap();
        assert_eq!(ok.peers.len(), MAX_TS_PEERS);
        assert_eq!(ok.detail, None);
    }

    #[test]
    fn cap_keeps_online_peers_listed_last() {
        // 300 peer, hanya 44 terakhir (menurut urutan kunci) yang online
        let s = parse_status(ts_running_peers(300, 256).as_bytes()).unwrap();
        assert_eq!(s.peers.len(), MAX_TS_PEERS);
        assert_eq!(s.candidates().len(), 44);
        assert_eq!(s.peers.iter().filter(|p| !p.online).count(), 212);
        assert_eq!(
            s.detail.as_deref(),
            Some("Showing 256 of 300 Tailscale peers")
        );
    }

    #[test]
    fn locate_in_prefers_standard_install_then_absolute_path() {
        let dir = temp_dir("locate");
        let bin = dir.join("bin");
        let other = dir.join("lain");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let cand = dir.join("kandidat-tailscale");
        std::fs::write(&cand, b"x").unwrap();
        // Direktori bernama seperti CLI tidak dihitung (bukan berkas).
        std::fs::create_dir_all(other.join(CLI_NAME)).unwrap();
        let in_path = bin.join(CLI_NAME);

        let pv = std::env::join_paths([other.clone(), bin.clone()]).unwrap();
        assert_eq!(
            locate_in(Some(&pv), std::slice::from_ref(&cand)),
            Some(cand.clone())
        );
        std::fs::write(&in_path, b"x").unwrap();
        assert_eq!(
            locate_in(Some(&pv), std::slice::from_ref(&cand)),
            Some(cand.clone())
        );
        assert_eq!(locate_in(Some(&pv), &[]), Some(in_path));
        assert_eq!(locate_in(None, std::slice::from_ref(&cand)), Some(cand));
        assert_eq!(locate_in(None, &[dir.join("tidak-ada")]), None);
        assert_eq!(locate_in(Some(OsStr::new("")), &[other]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_with_missing_cli_is_absent() {
        let s = status_with(
            Path::new("/tidak/ada/tailscale-palsu"),
            Duration::from_secs(1),
        );
        assert_eq!(s.state, TailscaleState::Absent);
        assert!(s.detail.is_some());
        assert_eq!(s.view().state, TailscaleState::Absent);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "tetituts-ws16-ts-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn fake_cli(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("tailscale-palsu");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn status_with_fake_scripts() {
        let dir = temp_dir("fake");

        // (a) mencetak fixture, memeriksa argumen.
        std::fs::write(dir.join("fix.json"), TS_RUNNING_PEER_OFFLINE).unwrap();
        let cli = fake_cli(
            &dir,
            &format!(
                "[ \"$1 $2\" = \"status --json\" ] || exit 2\ncat '{}'",
                dir.join("fix.json").display()
            ),
        );
        let s = status_with(&cli, Duration::from_secs(5));
        assert_eq!(s.state, TailscaleState::Running);
        assert_eq!(s.peers.len(), 3);
        assert_eq!(s.candidates().len(), 2);

        // (b) tidak bisa menghubungi daemon.
        let cli = fake_cli(
            &dir,
            "echo 'failed to connect to local tailscaled' >&2\nexit 1",
        );
        let s = status_with(&cli, Duration::from_secs(5));
        assert_eq!(s.state, TailscaleState::Stopped);
        assert!(s
            .detail
            .unwrap()
            .contains("failed to connect to local tailscaled"));

        // (e) keluaran bukan JSON -> Unknown dengan detail.
        let cli = fake_cli(&dir, "echo halo");
        let s = status_with(&cli, Duration::from_secs(5));
        assert_eq!(s.state, TailscaleState::Unknown);
        assert!(s.detail.is_some());

        // (f) keluaran sangat besar tidak membuat macet dan ditolak.
        let cli = fake_cli(&dir, "head -c 6000000 /dev/zero");
        let s = status_with(&cli, Duration::from_secs(10));
        assert_eq!(s.state, TailscaleState::Unknown);
        assert!(s.detail.unwrap().contains("exceeds"));

        // (c) menggantung: dibunuh sebelum ~3 s, proses tidak tersisa.
        let pidfile = dir.join("pid");
        let cli = fake_cli(
            &dir,
            &format!("echo $$ > '{}'\nexec sleep 10", pidfile.display()),
        );
        let t0 = Instant::now();
        let s = status_with(&cli, Duration::from_millis(500));
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
        assert_eq!(s.state, TailscaleState::Unknown);
        assert!(s.detail.unwrap().contains("timed out"));
        let pid = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .to_string();
        let alive = Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "proses {pid} masih hidup");

        // (d) path tidak ada.
        let s = status_with(&dir.join("hilang"), Duration::from_secs(1));
        assert_eq!(s.state, TailscaleState::Absent);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn status_from_falls_back_when_first_cli_returns_unknown() {
        let dir = temp_dir("fallback");
        let first_dir = dir.join("a");
        let second_dir = dir.join("b");
        std::fs::create_dir_all(&first_dir).unwrap();
        std::fs::create_dir_all(&second_dir).unwrap();
        std::fs::write(dir.join("fix.json"), TS_RUNNING_NO_PEERS).unwrap();
        // Simulasikan Tailscale.app yang gagal masuk mode CLI dan keluar 0 dengan pesan teks.
        let broken = fake_cli(
            &first_dir,
            "echo 'The Tailscale GUI failed to start: Another instance is already running.'",
        );
        let working = fake_cli(
            &second_dir,
            &format!("cat '{}'", dir.join("fix.json").display()),
        );
        let s = status_from(&[broken, working], Duration::from_secs(5));
        assert_eq!(s.state, TailscaleState::Running);
        assert_eq!(s.detail, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_status_with_sets_tailscale_be_cli() {
        let dir = temp_dir("macos-env");
        std::fs::write(dir.join("fix.json"), TS_RUNNING_NO_PEERS).unwrap();
        let cli = fake_cli(
            &dir,
            &format!(
                "[ \"$TAILSCALE_BE_CLI\" = \"1\" ] || {{ echo 'The Tailscale GUI failed to start'; exit 0; }}\ncat '{}'",
                dir.join("fix.json").display()
            ),
        );
        let s = status_with(&cli, Duration::from_secs(5));
        assert_eq!(s.state, TailscaleState::Running);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
