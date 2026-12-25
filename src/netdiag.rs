//! Diagnostik rute (K-4 `EngineCommand::Diagnose`): urai nama -> sambung TCP -> jabat tangan,
//! dengan klasifikasi galat ([`DiagCode`]) dan saran tindakan.
//!
//! Alur: [`diagnose`] menghasilkan `Vec<DiagStep>` dengan langkah `resolve`, `tcp`, `tls`
//! (selalu tiga, berurutan). Setelah satu langkah gagal, langkah berikutnya `Skipped`.
//! Langkah gagal memuat kode, pesan dan saran, beserta `detail` lengkap untuk UI lama.
//!
//! Jabat tangan TLS disediakan pemanggil (engine) lewat closure; modul ini tidak
//! membuat kredensial. Pemakai UI: kode `Some(..)` hanya pada langkah `Failed`.
//!
//! Catatan perilaku:
//! - Resolver OS dijalankan di thread terpisah dengan batas `DiagOptions::resolve_timeout`;
//!   bila habis, thread dilepas (resolver yang menggantung selesai sendiri nanti).
//! - Langkah `tcp` mencoba paling banyak [`MAX_TCP_ATTEMPTS`] alamat berbeda (sisanya
//!   dilewati dan disebut di detail); galat yang diklasifikasi adalah galat
//!   alamat terakhir yang dicoba, dan saran Tailscale dipakai bila alamat itu Tailscale.
//! - Pada langkah `tls`, galat yang tak dikenali dikelompokkan `HandshakeFailed` (bukan `Other`),
//!   karena galat TLS/rustls dibungkus sebagai `io::ErrorKind::Other`.

use crate::discovery::ManualEndpoint;
pub use crate::engine::api::DiagCode;
use crate::engine::api::{DiagStatus, DiagStep};
use crate::routes::is_tailscale_addr;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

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

/// Use the same DNS candidates for the connection check and the real dial.
/// Preserve the preferred address and reserve a fallback for the other family.
pub(crate) fn tcp_candidates(addrs: impl Iterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut result = Vec::with_capacity(MAX_TCP_ATTEMPTS);
    for addr in addrs {
        if result.contains(&addr) {
            continue;
        }
        if result.len() < MAX_TCP_ATTEMPTS {
            result.push(addr);
        } else if result.iter().all(|a| a.is_ipv4() != addr.is_ipv4()) {
            result[MAX_TCP_ATTEMPTS - 1] = addr;
            break;
        }
        if result.len() == MAX_TCP_ATTEMPTS
            && result.iter().any(|a| a.is_ipv4() != result[0].is_ipv4())
        {
            break;
        }
    }
    result
}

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

fn advice_for(step: Step, code: DiagCode, tailscale: bool) -> String {
    const TS: &str = "Make sure Tailscale is running on both computers and check the destination \
        firewall and tailnet ACL for the app's port.";
    const LAN: &str = "Make sure Tetituts is running and listening on the other computer, \
        the firewall allows the app's port, and the address and port are correct. Try using the IP address directly.";
    let tail = if tailscale { TS } else { LAN };
    match code {
        DiagCode::InvalidEndpoint => {
            "Invalid address. Enter an IP address or hostname, with a port if needed (for example, 192.168.1.10:24832)."
                .to_string()
        }
        DiagCode::NameNotResolved => {
            "The name could not be resolved. Check the spelling, make sure MagicDNS is \
             enabled for Tailscale names, or use the IP address."
                .to_string()
        }
        DiagCode::NoAddresses => {
            "The name resolved to no addresses. Check the DNS records or use the IP address."
                .to_string()
        }
        DiagCode::Timeout if step == Step::Tcp && !tailscale => {
            "The connection timed out. Check that Tetituts is running and accepting incoming \
             connections at this address. On the receiving computer, check the firewall for \
             the app’s TCP port and active network profile. If both computers are on the same \
             Wi-Fi, check whether it isolates them from each other."
                .to_string()
        }
        DiagCode::Timeout => format!("The connection timed out. The destination did not respond. {tail}"),
        DiagCode::Refused => format!(
            "The destination refused the connection. Tetituts may be stopped or the port may be closed. {tail}"
        ),
        DiagCode::Unreachable => format!("There is no route to the destination. {tail}"),
        DiagCode::Reset => format!("The destination reset the connection. {tail}"),
        DiagCode::PermissionDenied => {
            "A local policy or firewall blocked the connection. Check the app's network \
             permissions and the firewall on this computer."
                .to_string()
        }
        DiagCode::HandshakeFailed => {
            "The secure handshake failed. Make sure a compatible version of Tetituts is \
             listening on this port."
                .to_string()
        }
        DiagCode::UntrustedPeer => {
            "The other computer's identity is unrecognized. Pair it, or pair it again \
             if its identity changed."
                .to_string()
        }
        DiagCode::Other => format!("Unknown error. {tail}"),
    }
}

/// Mengklasifikasi galat I/O pada `step`; `addr` (bila ada) memilih saran Tailscale vs LAN.
pub fn classify(step: Step, err: &io::Error, addr: Option<IpAddr>) -> Diagnosis {
    let code = code_for(step, err);
    let tailscale = addr.is_some_and(is_tailscale_addr);
    Diagnosis {
        code,
        advice: advice_for(step, code, tailscale),
    }
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn skipped(name: &str, why: &str) -> DiagStep {
    DiagStep::new(name, DiagStatus::Skipped, why, 0)
}

impl Diagnosis {
    /// Satu sumber untuk bidang terstruktur dan teks gabungan yang dibaca klien lama.
    pub fn into_step(self, name: &str, message: String, elapsed_ms: u64) -> DiagStep {
        DiagStep {
            name: name.to_owned(),
            status: DiagStatus::Failed,
            detail: format!("{message}. {}", self.advice),
            elapsed_ms,
            code: Some(self.code),
            message: Some(message),
            advice: Some(self.advice),
        }
    }
}

type TcpOutcome = (
    Vec<String>,
    Option<(TcpStream, SocketAddr)>,
    Option<(io::Error, SocketAddr)>,
);

/// Mencoba sambung ke paling banyak [`MAX_TCP_ATTEMPTS`] alamat berbeda; berhenti di sukses
/// pertama. Bila ada alamat dilewati, `log` memuat catatannya.
fn tcp_attempts(
    addrs: &[SocketAddr],
    connect: &mut dyn FnMut(&SocketAddr) -> io::Result<TcpStream>,
) -> TcpOutcome {
    let mut log = Vec::new();
    let mut last_err = None;
    let candidates = tcp_candidates(addrs.iter().copied());
    for addr in &candidates {
        match connect(addr) {
            Ok(s) => {
                log.push(format!("{addr}: connected"));
                return (log, Some((s, *addr)), last_err);
            }
            Err(e) => {
                log.push(format!("{addr}: failed ({e})"));
                last_err = Some((e, *addr));
            }
        }
    }
    if addrs.len() > candidates.len() {
        log.push(format!(
            "{} additional addresses skipped (maximum {MAX_TCP_ATTEMPTS} attempts)",
            addrs.len() - candidates.len()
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
            "The resolver did not respond",
        )),
    }
}

/// Menjalankan diagnostik dengan tiga langkah berurutan, `resolve`, `tcp` dan `tls`.
pub fn diagnose(
    endpoint: &str,
    default_port: u16,
    opts: &DiagOptions,
    handshake: &mut dyn FnMut(TcpStream, SocketAddr) -> io::Result<()>,
) -> Vec<DiagStep> {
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
            out.push(DiagStep::new(
                "resolve",
                DiagStatus::Ok,
                format!("Addresses: {list}"),
                elapsed_ms(t),
            ));
            a
        }
        Err(e) => {
            let d = classify(Step::Resolve, &e, None);
            out.push(d.into_step(
                "resolve",
                format!("Could not resolve the address ({e})"),
                elapsed_ms(t),
            ));
            out.push(skipped("tcp", "Skipped because address lookup failed"));
            out.push(skipped("tls", "Skipped because address lookup failed"));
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
                io::Error::new(io::ErrorKind::AddrNotAvailable, "no addresses"),
                SocketAddr::from(([0, 0, 0, 0], 0)),
            )
        });
        let d = classify(Step::Tcp, &e, Some(a.ip()));
        out.push(d.into_step(
            "tcp",
            format!("Could not connect: {}", log.join("; ")),
            elapsed_ms(t),
        ));
        out.push(skipped("tls", "Skipped because the TCP connection failed"));
        return out;
    };
    out.push(DiagStep::new(
        "tcp",
        DiagStatus::Ok,
        log.join("; "),
        elapsed_ms(t),
    ));

    // tls
    let t = Instant::now();
    match handshake(stream, addr) {
        Ok(()) => out.push(DiagStep::new(
            "tls",
            DiagStatus::Ok,
            format!("Secure handshake completed with {addr}"),
            elapsed_ms(t),
        )),
        Err(e) => {
            let d = classify(Step::Tls, &e, Some(addr.ip()));
            out.push(d.into_step(
                "tls",
                format!("Secure handshake failed ({e})"),
                elapsed_ms(t),
            ));
        }
    }
    out
}

/// Bentuk lama untuk pemanggil yang membaca kode terpisah dari langkah.
pub fn diagnose_detailed(
    endpoint: &str,
    default_port: u16,
    opts: &DiagOptions,
    handshake: &mut dyn FnMut(TcpStream, SocketAddr) -> io::Result<()>,
) -> Vec<(DiagStep, Option<DiagCode>)> {
    diagnose(endpoint, default_port, opts, handshake)
        .into_iter()
        .map(|step| {
            let code = step.code;
            (step, code)
        })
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
            assert!(d.advice.contains("Tetituts is running"));
        }
        let d = classify(Step::Tcp, &io::Error::from(K::TimedOut), None);
        assert!(!d.advice.contains("Tailscale"));
    }

    #[test]
    fn tcp_timeout_checks_the_receivers_firewall_instead_of_suggesting_the_same_ip() {
        let d = cls(Step::Tcp, K::TimedOut, LAN);
        assert!(d.advice.contains("TCP port") && d.advice.contains("network profile"));
        assert!(!d.advice.contains("IP address directly"));
        assert!(!cls(Step::Tls, K::TimedOut, LAN)
            .advice
            .contains("network profile"));
    }

    #[test]
    fn name_advice_mentions_spelling_magicdns_ip() {
        let d = classify(Step::Resolve, &io::Error::from(K::NotFound), None);
        assert!(
            d.advice.contains("spelling")
                && d.advice.contains("MagicDNS")
                && d.advice.contains("IP")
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
        let (failure, code) = &r[0];
        assert_eq!(*code, Some(DiagCode::InvalidEndpoint));
        assert_eq!(failure.code, *code);
        let message = failure.message.as_deref().unwrap();
        let advice = failure.advice.as_deref().unwrap();
        assert_eq!(failure.detail, format!("{message}. {advice}"));
        for (skipped, code) in &r[1..] {
            assert_eq!(*code, None);
            assert!(
                skipped.code.is_none() && skipped.message.is_none() && skipped.advice.is_none()
            );
        }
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
        assert!(steps
            .iter()
            .all(|s| s.code.is_none() && s.message.is_none() && s.advice.is_none()));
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
    fn duplicate_dns_records_cannot_crowd_out_the_other_address_family() {
        let ipv6 = |n: u16| SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, n], 24832));
        let ipv4 = SocketAddr::from(([127, 0, 0, 1], 24832));
        let records = [ipv6(1), ipv6(1), ipv6(2), ipv6(3), ipv6(4), ipv4];
        let expected = [ipv6(1), ipv6(2), ipv6(3), ipv4];
        assert_eq!(tcp_candidates(records.into_iter()), expected);
        let mut tried = Vec::new();
        let (log, _, last) = tcp_attempts(&records, &mut |addr| {
            tried.push(*addr);
            Err(io::Error::from(K::TimedOut))
        });
        assert_eq!(tried, expected);
        assert_eq!(last.unwrap().1, ipv4);
        assert!(log
            .last()
            .unwrap()
            .contains("2 additional addresses skipped"));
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
        assert!(log[4].contains("3 additional addresses skipped"), "{log:?}");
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
