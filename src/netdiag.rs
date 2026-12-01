//! Diagnostik rute (K-4 `EngineCommand::Diagnose`): urai nama -> sambung TCP -> jabat tangan,
//! dengan klasifikasi galat ([`DiagCode`]) dan saran tindakan berbahasa Indonesia.
//!
//! Alur: [`diagnose`] menghasilkan `Vec<DiagStep>` dengan langkah `resolve`, `tcp`, `tls`
//! (selalu tiga, berurutan). Setelah satu langkah gagal, langkah berikutnya `Skipped`.
//! [`diagnose_detailed`] sama, tetapi menyertakan `DiagCode` per langkah gagal untuk UI.
//!
//! Jabat tangan TLS disediakan pemanggil (engine WS-30) lewat closure; modul ini tidak
//! membuat kredensial. Pemakai UI: kode `Some(..)` hanya pada langkah `Failed`.
//!
//! Catatan perilaku:
//! - Resolver OS dijalankan di thread terpisah dengan batas `DiagOptions::resolve_timeout`;
//!   bila habis, thread dilepas (resolver yang menggantung selesai sendiri nanti).
//! - Langkah `tcp` mencoba paling banyak [`MAX_TCP_ATTEMPTS`] alamat berurutan (sisanya
//!   dilewati dan disebut di detail); galat yang diklasifikasi adalah galat
//!   alamat terakhir yang dicoba, dan saran Tailscale dipakai bila alamat itu Tailscale.
//! - Pada langkah `tls`, galat yang tak dikenali dikelompokkan `HandshakeFailed` (bukan `Other`),
//!   karena galat TLS/rustls dibungkus sebagai `io::ErrorKind::Other`.

use crate::discovery::ManualEndpoint;
use crate::engine::api::{DiagStatus, DiagStep};
use crate::routes::is_tailscale_addr;
use serde::{Deserialize, Serialize};
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Kategori galat untuk UI dan saran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagCode {
    /// Tulisan endpoint tidak sah (format, port).
    InvalidEndpoint,
    /// Nama gagal diurai.
    NameNotResolved,
    /// Nama diurai tetapi tanpa alamat.
    NoAddresses,
    /// Habis waktu (urai nama, sambung, atau jabat tangan).
    Timeout,
    /// Koneksi ditolak: layanan tujuan belum aktif atau port tertutup.
    Refused,
    /// Tidak ada rute/jaringan ke tujuan.
    Unreachable,
    /// Koneksi diputus lawan.
    Reset,
    /// Diblokir kebijakan lokal/firewall.
    PermissionDenied,
    /// Jabat tangan gagal (bukan Tetituts, ALPN, atau TLS).
    HandshakeFailed,
    /// Identitas lawan tidak cocok atau belum dipasangkan.
    UntrustedPeer,
    /// Lainnya.
    Other,
}

/// Langkah tempat galat terjadi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Resolve,
    Tcp,
    Tls,
}

/// Hasil klasifikasi: kode dan saran untuk pengguna akhir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnosis {
    pub code: DiagCode,
    pub advice: String,
}

/// Batas waktu langkah diagnostik.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagOptions {
    pub resolve_timeout: Duration,
    pub connect_timeout: Duration,
}

impl Default for DiagOptions {
    fn default() -> Self {
        Self {
            resolve_timeout: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(3),
        }
    }
}

/// Batas jumlah alamat yang dicoba langkah `tcp` (membatasi waktu terburuk: 4 x `connect_timeout`).
pub const MAX_TCP_ATTEMPTS: usize = 4;

fn code_for(step: Step, err: &io::Error) -> DiagCode {
    use io::ErrorKind as K;
    let kind = err.kind();
    match (step, kind) {
        (_, K::TimedOut | K::WouldBlock) => DiagCode::Timeout,
        (Step::Resolve, K::InvalidInput) => DiagCode::InvalidEndpoint,
        (Step::Resolve, K::AddrNotAvailable) => DiagCode::NoAddresses,
        (Step::Resolve, K::PermissionDenied) => DiagCode::PermissionDenied,
        (Step::Resolve, _) => DiagCode::NameNotResolved,
        (_, K::ConnectionRefused) => DiagCode::Refused,
        (_, K::HostUnreachable | K::NetworkUnreachable | K::NetworkDown | K::AddrNotAvailable) => {
            DiagCode::Unreachable
        }
        (_, K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe) => DiagCode::Reset,
        (Step::Tls, K::PermissionDenied) => DiagCode::UntrustedPeer,
        (_, K::PermissionDenied) => DiagCode::PermissionDenied,
        (Step::Tls, K::UnexpectedEof | K::InvalidData | K::InvalidInput) => {
            DiagCode::HandshakeFailed
        }
        (Step::Tls, _) => DiagCode::HandshakeFailed,
        // Errno mentah tidak dipetakan di sini: nomornya berbeda per OS, sedangkan std sudah
        // memetakan ENETUNREACH/EHOSTUNREACH/ENETDOWN (dan padanan Windows) ke `ErrorKind`.
        (Step::Tcp, _) => DiagCode::Other,
    }
}

fn advice_for(code: DiagCode, tailscale: bool) -> String {
    const TS: &str = "Periksa Tailscale aktif di kedua perangkat, firewall perangkat tujuan, \
        dan izin tailnet (ACL) ke port aplikasi.";
    const LAN: &str = "Pastikan Tetituts berjalan dan mendengarkan di perangkat tujuan, \
        firewall mengizinkan port aplikasi, dan alamat serta port benar; coba IP langsung.";
    let tail = if tailscale { TS } else { LAN };
    match code {
        DiagCode::InvalidEndpoint => {
            "Alamat tidak sah. Tulis IP atau nama host, dengan port bila perlu (mis. 192.168.1.10:24832)."
                .to_string()
        }
        DiagCode::NameNotResolved => {
            "Nama tidak dapat diurai. Periksa ejaan, pastikan MagicDNS aktif bila memakai nama \
             Tailscale, atau gunakan alamat IP."
                .to_string()
        }
        DiagCode::NoAddresses => {
            "Nama diurai tetapi tidak memiliki alamat. Periksa catatan DNS atau gunakan alamat IP."
                .to_string()
        }
        DiagCode::Timeout => format!("Koneksi habis waktu; tujuan tidak menjawab. {tail}"),
        DiagCode::Refused => format!(
            "Tujuan menolak koneksi: layanan Tetituts belum aktif atau port tertutup. {tail}"
        ),
        DiagCode::Unreachable => format!("Tidak ada rute ke tujuan. {tail}"),
        DiagCode::Reset => format!("Koneksi diputus oleh tujuan. {tail}"),
        DiagCode::PermissionDenied => {
            "Koneksi diblokir kebijakan lokal atau firewall. Periksa izin jaringan aplikasi dan \
             firewall perangkat ini."
                .to_string()
        }
        DiagCode::HandshakeFailed => {
            "Jabat tangan aman gagal. Pastikan tujuan menjalankan Tetituts versi yang cocok di \
             port ini (bukan layanan lain)."
                .to_string()
        }
        DiagCode::UntrustedPeer => {
            "Identitas perangkat tujuan tidak cocok atau belum dipasangkan. Pasangkan perangkat \
             lebih dulu atau pasangkan ulang bila identitasnya berubah."
                .to_string()
        }
        DiagCode::Other => format!("Galat tak dikenal. {tail}"),
    }
}

/// Mengklasifikasi galat I/O pada `step`; `addr` (bila ada) memilih saran Tailscale vs LAN.
pub fn classify(step: Step, err: &io::Error, addr: Option<IpAddr>) -> Diagnosis {
    let code = code_for(step, err);
    let tailscale = addr.is_some_and(is_tailscale_addr);
    Diagnosis {
        code,
        advice: advice_for(code, tailscale),
    }
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn step(
    name: &str,
    status: DiagStatus,
    detail: String,
    start: Instant,
    code: Option<DiagCode>,
) -> (DiagStep, Option<DiagCode>) {
    (
        DiagStep {
            name: name.to_string(),
            status,
            detail,
            elapsed_ms: elapsed_ms(start),
        },
        code,
    )
}

fn skipped(name: &str, why: &str) -> (DiagStep, Option<DiagCode>) {
    step(
        name,
        DiagStatus::Skipped,
        why.to_string(),
        Instant::now(),
        None,
    )
}

fn failed(
    name: &str,
    summary: &str,
    d: &Diagnosis,
    start: Instant,
) -> (DiagStep, Option<DiagCode>) {
    step(
        name,
        DiagStatus::Failed,
        format!("{summary}. {}", d.advice),
        start,
        Some(d.code),
    )
}

type TcpOutcome = (
    Vec<String>,
    Option<(TcpStream, SocketAddr)>,
    Option<(io::Error, SocketAddr)>,
);

/// Mencoba sambung ke paling banyak [`MAX_TCP_ATTEMPTS`] alamat pertama; berhenti di sukses
/// pertama. Bila ada alamat dilewati, `log` memuat catatannya.
fn tcp_attempts(
    addrs: &[SocketAddr],
    connect: &mut dyn FnMut(&SocketAddr) -> io::Result<TcpStream>,
) -> TcpOutcome {
    let mut log = Vec::new();
    let mut last_err = None;
    for addr in addrs.iter().take(MAX_TCP_ATTEMPTS) {
        match connect(addr) {
            Ok(s) => {
                log.push(format!("{addr}: tersambung"));
                return (log, Some((s, *addr)), last_err);
            }
            Err(e) => {
                log.push(format!("{addr}: gagal ({e})"));
                last_err = Some((e, *addr));
            }
        }
    }
    if addrs.len() > MAX_TCP_ATTEMPTS {
        log.push(format!(
            "{} alamat lainnya dilewati (batas {MAX_TCP_ATTEMPTS} percobaan)",
            addrs.len() - MAX_TCP_ATTEMPTS
        ));
    }
    (log, None, last_err)
}

fn resolve_with_timeout(
    endpoint: &str,
    default_port: u16,
    timeout: Duration,
) -> io::Result<Vec<SocketAddr>> {
    let parsed = ManualEndpoint::parse(endpoint, default_port)?;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("netdiag-resolve".into())
        .spawn(move || {
            let _ = tx.send(parsed.resolve());
        })?;
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "resolver tidak menjawab",
        )),
    }
}

/// Seperti [`diagnose`], tetapi menyertakan `DiagCode` untuk langkah yang gagal.
pub fn diagnose_detailed(
    endpoint: &str,
    default_port: u16,
    opts: &DiagOptions,
    handshake: &mut dyn FnMut(TcpStream, SocketAddr) -> io::Result<()>,
) -> Vec<(DiagStep, Option<DiagCode>)> {
    let mut out = Vec::with_capacity(3);

    // resolve
    let t = Instant::now();
    let addrs = match resolve_with_timeout(endpoint, default_port, opts.resolve_timeout) {
        Ok(a) => {
            let list = a
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            out.push(step(
                "resolve",
                DiagStatus::Ok,
                format!("Alamat: {list}"),
                t,
                None,
            ));
            a
        }
        Err(e) => {
            let d = classify(Step::Resolve, &e, None);
            out.push(failed(
                "resolve",
                &format!("Gagal mengurai alamat ({e})"),
                &d,
                t,
            ));
            out.push(skipped("tcp", "Dilewati: urai nama gagal"));
            out.push(skipped("tls", "Dilewati: urai nama gagal"));
            return out;
        }
    };

    // tcp
    let t = Instant::now();
    let (log, connected, last_err) = tcp_attempts(&addrs, &mut |a| {
        TcpStream::connect_timeout(a, opts.connect_timeout)
    });
    let Some((stream, addr)) = connected else {
        let (e, a) = last_err.unwrap_or_else(|| {
            (
                io::Error::new(io::ErrorKind::AddrNotAvailable, "tanpa alamat"),
                SocketAddr::from(([0, 0, 0, 0], 0)),
            )
        });
        let d = classify(Step::Tcp, &e, Some(a.ip()));
        out.push(failed(
            "tcp",
            &format!("Gagal tersambung: {}", log.join("; ")),
            &d,
            t,
        ));
        out.push(skipped("tls", "Dilewati: sambungan TCP gagal"));
        return out;
    };
    out.push(step("tcp", DiagStatus::Ok, log.join("; "), t, None));

    // tls
    let t = Instant::now();
    match handshake(stream, addr) {
        Ok(()) => out.push(step(
            "tls",
            DiagStatus::Ok,
            format!("Jabat tangan berhasil dengan {addr}"),
            t,
            None,
        )),
        Err(e) => {
            let d = classify(Step::Tls, &e, Some(addr.ip()));
            out.push(failed("tls", &format!("Jabat tangan gagal ({e})"), &d, t));
        }
    }
    out
}

/// Menjalankan diagnostik; hasilnya selalu tiga langkah: `resolve`, `tcp`, `tls`.
pub fn diagnose(
    endpoint: &str,
    default_port: u16,
    opts: &DiagOptions,
    handshake: &mut dyn FnMut(TcpStream, SocketAddr) -> io::Result<()>,
) -> Vec<DiagStep> {
    diagnose_detailed(endpoint, default_port, opts, handshake)
        .into_iter()
        .map(|(s, _)| s)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind as K;
    use std::net::TcpListener;

    const LAN: &str = "192.168.1.10";

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn cls(step: Step, kind: K, addr: &str) -> Diagnosis {
        classify(step, &io::Error::from(kind), Some(ip(addr)))
    }

    #[test]
    fn classify_codes_per_kind() {
        let cases = [
            (Step::Tcp, K::TimedOut, DiagCode::Timeout),
            (Step::Tls, K::WouldBlock, DiagCode::Timeout),
            (Step::Resolve, K::TimedOut, DiagCode::Timeout),
            (Step::Tcp, K::ConnectionRefused, DiagCode::Refused),
            (Step::Tcp, K::HostUnreachable, DiagCode::Unreachable),
            (Step::Tcp, K::NetworkUnreachable, DiagCode::Unreachable),
            (Step::Tcp, K::AddrNotAvailable, DiagCode::Unreachable),
            (Step::Tcp, K::ConnectionReset, DiagCode::Reset),
            (Step::Tls, K::ConnectionAborted, DiagCode::Reset),
            (Step::Tcp, K::PermissionDenied, DiagCode::PermissionDenied),
            (Step::Tls, K::PermissionDenied, DiagCode::UntrustedPeer),
            (Step::Resolve, K::InvalidInput, DiagCode::InvalidEndpoint),
            (Step::Resolve, K::NotFound, DiagCode::NameNotResolved),
            (Step::Resolve, K::Other, DiagCode::NameNotResolved),
            (Step::Resolve, K::AddrNotAvailable, DiagCode::NoAddresses),
            (Step::Tls, K::InvalidData, DiagCode::HandshakeFailed),
            (Step::Tls, K::UnexpectedEof, DiagCode::HandshakeFailed),
            (Step::Tcp, K::Other, DiagCode::Other),
        ];
        for (step, kind, want) in cases {
            for addr in [LAN, "100.64.0.1"] {
                assert_eq!(cls(step, kind, addr).code, want, "{step:?} {kind:?}");
            }
        }
    }

    #[test]
    fn tailscale_advice_only_for_tailscale_addrs() {
        for kind in [
            K::TimedOut,
            K::ConnectionRefused,
            K::HostUnreachable,
            K::ConnectionReset,
        ] {
            for a in ["100.64.0.1", "fd7a:115c:a1e0::1"] {
                let d = cls(Step::Tcp, kind, a);
                assert!(d.advice.contains("Tailscale"), "{kind:?} {a}: {}", d.advice);
                assert!(d.advice.contains("tailnet"));
            }
            let d = cls(Step::Tcp, kind, LAN);
            assert!(!d.advice.contains("Tailscale"), "{kind:?}: {}", d.advice);
            assert!(d.advice.contains("Tetituts berjalan"));
        }
        let d = classify(Step::Tcp, &io::Error::from(K::TimedOut), None);
        assert!(!d.advice.contains("Tailscale"));
    }

    #[test]
    fn name_advice_mentions_spelling_magicdns_ip() {
        let d = classify(Step::Resolve, &io::Error::from(K::NotFound), None);
        assert!(
            d.advice.contains("ejaan") && d.advice.contains("MagicDNS") && d.advice.contains("IP")
        );
    }

    fn fast() -> DiagOptions {
        DiagOptions {
            resolve_timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(4),
        }
    }

    fn names(steps: &[(DiagStep, Option<DiagCode>)]) -> Vec<(&str, DiagStatus)> {
        steps
            .iter()
            .map(|(s, _)| (s.name.as_str(), s.status))
            .collect()
    }

    fn no_handshake() -> impl FnMut(TcpStream, SocketAddr) -> io::Result<()> {
        |_, _| panic!("handshake tidak boleh dipanggil")
    }

    #[test]
    fn invalid_endpoint_skips_rest() {
        let r = diagnose_detailed("bad host!", 7000, &fast(), &mut no_handshake());
        assert_eq!(
            names(&r),
            [
                ("resolve", DiagStatus::Failed),
                ("tcp", DiagStatus::Skipped),
                ("tls", DiagStatus::Skipped)
            ]
        );
        assert_eq!(r[0].1, Some(DiagCode::InvalidEndpoint));
        assert_eq!(r[1].1, None);
    }

    #[test]
    fn closed_port_is_refused() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let r = diagnose_detailed(
            &format!("127.0.0.1:{port}"),
            1,
            &fast(),
            &mut no_handshake(),
        );
        assert_eq!(
            names(&r),
            [
                ("resolve", DiagStatus::Ok),
                ("tcp", DiagStatus::Failed),
                ("tls", DiagStatus::Skipped)
            ]
        );
        assert_eq!(r[1].1, Some(DiagCode::Refused));
        assert!(r[1].0.detail.contains(&format!("127.0.0.1:{port}")));
    }

    fn listener() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        (l, p)
    }

    #[test]
    fn all_steps_ok() {
        let (_l, port) = listener();
        let mut called = 0;
        let mut h = |_s: TcpStream, a: SocketAddr| {
            called += 1;
            assert_eq!(a.port(), port);
            Ok(())
        };
        let steps = diagnose("127.0.0.1", port, &fast(), &mut h);
        assert_eq!(called, 1);
        assert_eq!(steps.len(), 3);
        assert!(
            steps.iter().all(|s| s.status == DiagStatus::Ok),
            "{steps:?}"
        );
        assert!(steps[0].detail.contains("127.0.0.1"));
    }

    #[test]
    fn handshake_errors_are_classified() {
        for (kind, want) in [
            (K::InvalidData, DiagCode::HandshakeFailed),
            (K::PermissionDenied, DiagCode::UntrustedPeer),
        ] {
            let (_l, port) = listener();
            let mut h = |_: TcpStream, _: SocketAddr| Err(io::Error::new(kind, "x"));
            let r = diagnose_detailed(&format!("127.0.0.1:{port}"), 1, &fast(), &mut h);
            assert_eq!(r[1].0.status, DiagStatus::Ok);
            assert_eq!(r[2].0.status, DiagStatus::Failed);
            assert_eq!(r[2].1, Some(want));
            assert!(!r[2].0.detail.is_empty());
        }
    }

    #[test]
    fn tcp_attempts_capped_at_four() {
        let addrs: Vec<SocketAddr> = (1..=7u8)
            .map(|i| SocketAddr::from(([192, 0, 2, i], 24832)))
            .collect();
        let mut tried = Vec::new();
        let (log, connected, last) = tcp_attempts(&addrs, &mut |a| {
            tried.push(*a);
            Err(io::Error::from(K::TimedOut))
        });
        assert_eq!(MAX_TCP_ATTEMPTS, 4);
        assert_eq!(tried, addrs[..4]);
        assert!(connected.is_none());
        assert_eq!(last.unwrap().1, addrs[3]);
        assert_eq!(log.len(), 5);
        assert!(log[4].contains("3 alamat lainnya dilewati"), "{log:?}");
        // Tepat 4 alamat: tidak ada catatan dilewati.
        let (log, _, _) = tcp_attempts(&addrs[..4], &mut |_| Err(io::Error::from(K::TimedOut)));
        assert_eq!(log.len(), 4);
    }

    #[test]
    fn raw_errno_not_misclassified() {
        // Errno yang di OS lain berarti galat jaringan tetapi di OS ini bukan -> Other.
        // macOS: 100 EPROTO, 101 ETIME, 113 di luar rentang (Linux: EHOSTUNREACH/ENETUNREACH 101/113).
        // Linux: 50 EBADE, 51 EBADRQC, 65 ENOPKG (macOS: ENETDOWN/ENETUNREACH/EHOSTUNREACH).
        #[cfg(target_os = "macos")]
        let errnos = [100, 101, 113];
        #[cfg(target_os = "linux")]
        let errnos = [50, 51, 65];
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let errnos = [i32::MAX];
        for n in errnos {
            let e = io::Error::from_raw_os_error(n);
            assert_eq!(code_for(Step::Tcp, &e), DiagCode::Other, "errno {n}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn os_errno_unreachable_macos() {
        for n in [50, 51, 65] {
            let e = io::Error::from_raw_os_error(n);
            assert_eq!(code_for(Step::Tcp, &e), DiagCode::Unreachable, "errno {n}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn os_errno_unreachable_linux() {
        for n in [100, 101, 113] {
            let e = io::Error::from_raw_os_error(n);
            assert_eq!(code_for(Step::Tcp, &e), DiagCode::Unreachable, "errno {n}");
        }
    }

    #[test]
    fn unresolvable_name_fails_at_resolve() {
        let opts = DiagOptions {
            resolve_timeout: Duration::from_secs(2),
            connect_timeout: Duration::from_secs(1),
        };
        let r = diagnose_detailed(
            "tetituts-tidak-ada.invalid",
            7000,
            &opts,
            &mut no_handshake(),
        );
        assert_eq!(r[0].0.status, DiagStatus::Failed);
        assert!(matches!(
            r[0].1,
            Some(DiagCode::NameNotResolved | DiagCode::Timeout)
        ));
        assert_eq!(r[1].0.status, DiagStatus::Skipped);
        assert_eq!(r[2].0.status, DiagStatus::Skipped);
    }
}
