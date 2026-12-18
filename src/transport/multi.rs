//! Transport multi-peer: `accept_any`, `connect_trusted`, `connect_pairing`.
//!
//! Aturan D-07 dan tempat penegakannya:
//! 1. Hanya peer di `TrustStore` hidup yang diterima di ALPN control/data;
//!    sertifikat tak dikenal atau store kosong -> alert `unknown_ca`. Ditegakkan
//!    di dalam jabat tangan oleh `verify::TrustClientVerifier` (dan
//!    `TrustedServerVerifier` di sisi pendial), lalu diperiksa ULANG pasca-jabat-tangan
//!    di sini (`accept_any`, `connect_trusted`).
//! 2. Resumption mati di kedua sisi (`verify::server_config`/`client_config`),
//!    sehingga pencabutan berlaku pada koneksi berikutnya.
//! 3. Pin DER persis terhadap store SAAT INI, dibaca per jabat tangan.
//! 4. ALPN `pair/1` dan `pair/2` menerima sertifikat tak dikenal hanya saat `PairAcceptGate`
//!    terbuka (dibaca per jabat tangan oleh `verify::PairClientVerifier`, dicek
//!    ulang di sini), satu sertifikat, <= `MAX_CERTIFICATE_BYTES`. ALPN absen
//!    ditolak eksplisit oleh `accept_any` (rustls sendiri tidak menolaknya);
//!    ALPN tak dikenal ditolak rustls (`no_application_protocol`).
//!
//! Server yang menolak menutup lewat `Io::close_gracefully` agar alert TLS
//! tidak hilang karena RST TCP. Di TLS 1.3 klien menganggap jabat tangan selesai
//! sebelum server memverifikasi sertifikat klien: penolakan tiba pada bacaan
//! pertama sesudahnya (lihat `docs/kontrak/rustls-d07.md`, "Keterbatasan");
//! `is_unknown_ca` mengenali alert itu.

use super::verify::{
    client_config, server_config, PairAcceptGate, PairClientVerifier, PairServerVerifier,
    TrustClientVerifier, TrustedServerVerifier,
};
use super::{handshake_io, Channel, Connection, Io, Result, Stream};
use crate::identity::{Identity, SERVER_NAME};
use crate::pairing::MAX_CERTIFICATE_BYTES;
use crate::proto::{DeviceId, ALPN_CONTROL, ALPN_DATA, ALPN_PAIR, ALPN_PAIR_V2};
use crate::trust::TrustStore;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::server::Acceptor;
use rustls::{AlertDescription, ClientConnection};
use std::io;
use std::sync::Arc;
use std::time::Duration;

/// Rekaman TLS alert fatal `no_application_protocol` (120) dalam teks polos.
/// rustls tidak menolak ClientHello tanpa ekstensi ALPN dan tidak punya penulis
/// alert tanpa jalur galat, jadi ditulis langsung (docs/kontrak/rustls-d07.md).
const ALERT_NO_APPLICATION_PROTOCOL: [u8; 7] = [21, 3, 3, 0, 2, 2, 120];

/// Hasil `accept_any`.
pub enum Accepted {
    /// Peer di store (kanal Control atau Data).
    Trusted { conn: Connection, peer: DeviceId },
    /// Pemrakarsa pairing (kanal Pair), sertifikat BELUM tepercaya.
    Pairing {
        conn: Connection,
        peer_cert: CertificateDer<'static>,
    },
}

fn denied(message: &'static str) -> Box<dyn std::error::Error + Send + Sync> {
    io::Error::new(io::ErrorKind::PermissionDenied, message).into()
}

enum Peer {
    Trusted(DeviceId),
    Pairing(CertificateDer<'static>),
}

fn pick(offered: &[Vec<u8>]) -> (Channel, &'static [u8]) {
    for alpn in offered {
        match alpn.as_slice() {
            ALPN_CONTROL => return (Channel::Control, ALPN_CONTROL),
            ALPN_DATA => return (Channel::Data, ALPN_DATA),
            ALPN_PAIR_V2 => return (Channel::Pair, ALPN_PAIR_V2),
            ALPN_PAIR => return (Channel::Pair, ALPN_PAIR),
            _ => {}
        }
    }
    // Tak dikenal: konfigurasi control; rustls menolak `no_application_protocol`.
    (Channel::Control, ALPN_CONTROL)
}

/// Terima satu koneksi masuk dan pilih kebijakan menurut ALPN. Aman dipanggil
/// serentak dari banyak thread; tidak ada keadaan global.
pub fn accept_any(
    stream: impl Into<Stream>,
    local: &Identity,
    trust: &TrustStore,
    pairing: &PairAcceptGate,
    timeout: Duration,
) -> Result<Accepted> {
    // Tenggat penyiapan absolut dimulai di sini.
    let mut io = Io::new(stream.into(), timeout)?;
    match negotiate(&mut io, local, trust, pairing) {
        Ok((tls, channel, peer)) => {
            let conn = Connection::from_parts(tls, io, channel);
            Ok(match peer {
                Peer::Trusted(peer) => Accepted::Trusted { conn, peer },
                Peer::Pairing(peer_cert) => Accepted::Pairing { conn, peer_cert },
            })
        }
        Err(error) => {
            io.close_gracefully();
            Err(error)
        }
    }
}

fn negotiate(
    io: &mut Io,
    local: &Identity,
    trust: &TrustStore,
    pairing: &PairAcceptGate,
) -> Result<(rustls::Connection, Channel, Peer)> {
    let mut acceptor = Acceptor::default();
    let accepted = loop {
        if acceptor.read_tls(io)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed").into());
        }
        match acceptor.accept() {
            Ok(Some(accepted)) => break accepted,
            Ok(None) => {}
            Err((error, mut alert)) => {
                let _ = alert.write_all(io);
                return Err(error.into());
            }
        }
    };
    let offered: Option<Vec<Vec<u8>>> = accepted
        .client_hello()
        .alpn()
        .map(|list| list.map(<[u8]>::to_vec).collect());
    let Some(offered) = offered else {
        use io::Write;
        let _ = io.write_all(&ALERT_NO_APPLICATION_PROTOCOL);
        return Err(rustls::Error::NoApplicationProtocol.into());
    };
    let (expected, protocol) = pick(&offered);
    let (cert, key) = (local.certificate().clone(), local.private_key());
    let config = match expected {
        Channel::Pair => {
            let verifier = Arc::new(PairClientVerifier::new(
                pairing.clone(),
                local.certificate().clone(),
            ));
            server_config(cert, key, verifier, protocol)?
        }
        Channel::Control | Channel::Data => {
            let verifier = Arc::new(TrustClientVerifier::new(
                trust.clone(),
                local.certificate().clone(),
            ));
            server_config(cert, key, verifier, protocol)?
        }
    };
    let connection = match accepted.into_connection(config) {
        Ok(connection) => connection,
        Err((error, mut alert)) => {
            let _ = alert.write_all(io);
            return Err(error.into());
        }
    };
    let mut tls: rustls::Connection = connection.into();
    handshake_io(&mut tls, io)?;

    // Pengaman berlapis pasca-jabat-tangan.
    let channel = Channel::from_protocol(tls.alpn_protocol())?;
    if channel != expected || tls.alpn_protocol() != Some(protocol) {
        return Err(denied("negotiated ALPN differs from the selected policy"));
    }
    let chain = tls
        .peer_certificates()
        .ok_or_else(|| denied("missing peer certificate"))?;
    let first = chain
        .first()
        .ok_or_else(|| denied("missing peer certificate"))?;
    if first.as_ref() == local.certificate().as_ref() {
        return Err(denied("peer presented the local certificate"));
    }
    let peer = match channel {
        Channel::Pair => {
            if !pairing.is_open() {
                return Err(denied("pairing window closed"));
            }
            if chain.len() != 1 || first.len() > MAX_CERTIFICATE_BYTES {
                return Err(denied("pairing certificate not acceptable"));
            }
            Peer::Pairing(first.clone().into_owned())
        }
        Channel::Control | Channel::Data => {
            let id = trust
                .trusted_cert(first.as_ref())
                .ok_or_else(|| denied("peer is not trusted"))?;
            Peer::Trusted(id)
        }
    };
    Ok((tls, channel, peer))
}

/// Dial peer tepercaya di kanal `channel` (Control atau Data). Sertifikat server
/// harus persis entri store untuk `peer` saat ini. Catatan TLS 1.3: jika server
/// menolak sertifikat KITA, galat baru muncul pada bacaan pertama (`is_unknown_ca`).
pub fn connect_trusted(
    stream: impl Into<Stream>,
    local: &Identity,
    trust: &TrustStore,
    peer: DeviceId,
    channel: Channel,
    timeout: Duration,
) -> Result<Connection> {
    if channel == Channel::Pair {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pair channel needs connect_pairing",
        )
        .into());
    }
    let verifier = Arc::new(TrustedServerVerifier::new(trust.clone(), peer));
    let config = client_config(
        local.certificate().clone(),
        local.private_key(),
        verifier,
        channel.protocol(),
    )?;
    let tls = ClientConnection::new(config, ServerName::try_from(SERVER_NAME)?)?;
    let mut tls: rustls::Connection = tls.into();
    let mut io = Io::new(stream.into(), timeout)?;
    handshake_io(&mut tls, &mut io)?;
    if Channel::from_protocol(tls.alpn_protocol())? != channel {
        return Err(denied("negotiated ALPN differs from the requested channel"));
    }
    let seen = tls
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or_else(|| denied("missing peer certificate"))?;
    if trust.trusted_cert(seen.as_ref()) != Some(peer) {
        return Err(denied("server is not the expected peer"));
    }
    Ok(Connection::from_parts(tls, io, channel))
}

/// Pemrakarsa pairing: tawarkan `pair/2` dan `pair/1` dalam satu jabat tangan
/// sehingga server lama tetap bisa memilih `pair/1` tanpa percobaan kedua.
/// Mengembalikan koneksi kanal `Pair` dan sertifikat lawan.
pub fn connect_pairing(
    stream: impl Into<Stream>,
    local: &Identity,
    timeout: Duration,
) -> Result<(Connection, CertificateDer<'static>)> {
    let verifier = Arc::new(PairServerVerifier::new(local.certificate().clone()));
    let mut config = client_config(
        local.certificate().clone(),
        local.private_key(),
        verifier,
        ALPN_PAIR_V2,
    )?;
    Arc::make_mut(&mut config)
        .alpn_protocols
        .push(ALPN_PAIR.to_vec());
    let tls = ClientConnection::new(config, ServerName::try_from(SERVER_NAME)?)?;
    let mut tls: rustls::Connection = tls.into();
    let mut io = Io::new(stream.into(), timeout)?;
    handshake_io(&mut tls, &mut io)?;
    if Channel::from_protocol(tls.alpn_protocol())? != Channel::Pair {
        return Err(denied("negotiated ALPN is not a pairing protocol"));
    }
    let chain = tls
        .peer_certificates()
        .ok_or_else(|| denied("missing peer certificate"))?;
    let [cert] = chain else {
        return Err(denied("pairing expects exactly one server certificate"));
    };
    if cert.len() > MAX_CERTIFICATE_BYTES || cert.as_ref() == local.certificate().as_ref() {
        return Err(denied("server certificate not acceptable"));
    }
    let cert = cert.clone().into_owned();
    Ok((Connection::from_parts(tls, io, Channel::Pair), cert))
}

/// Galat rustls pertama dalam rantai galat (menembus `io::Error::get_ref` dan `source`).
fn find_rustls<'a>(err: &'a (dyn std::error::Error + 'static)) -> Option<&'a rustls::Error> {
    let mut current = Some(err);
    while let Some(error) = current {
        if let Some(found) = error.downcast_ref::<rustls::Error>() {
            return Some(found);
        }
        if let Some(inner) = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
        {
            if let Some(found) = find_rustls(inner) {
                return Some(found);
            }
        }
        current = error.source();
    }
    None
}

/// True bila rantai galat memuat alert `unknown_ca` yang DITERIMA dari peer
/// (peer menolak sertifikat kita). Di TLS 1.3 alert ini tiba pada bacaan pertama
/// setelah jabat tangan (klien menganggap jabat tangan selesai lebih dulu).
pub fn is_unknown_ca(err: &(dyn std::error::Error + 'static)) -> bool {
    matches!(
        find_rustls(err),
        Some(rustls::Error::AlertReceived(AlertDescription::UnknownCA))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Perms;
    use crate::trust::TrustedPeer;
    use rustls::client::ResolvesClientCert;
    use rustls::sign::CertifiedKey;
    use rustls::{ClientConfig, SignatureScheme};
    use std::collections::BTreeSet;
    use std::io::Read;
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::mpsc::{channel, Receiver};
    use std::thread;
    use std::time::Instant;

    const T: Duration = Duration::from_secs(5);
    const PAIR_EXPORTER: &[u8] = b"EXPORTER-Tetituts-Pair-v1";

    type BoxErr = Box<dyn std::error::Error + Send + Sync>;

    fn peer_of(id: &Identity) -> TrustedPeer {
        TrustedPeer::new(id.certificate().clone(), "peer", Perms::default()).unwrap()
    }

    /// Server loopback: `n` koneksi, masing-masing ditangani thread pekerja
    /// sendiri yang memanggil `accept_any`; hasil dikirim ke saluran.
    fn serve(
        s: &Arc<Identity>,
        store: &TrustStore,
        window: &PairAcceptGate,
        n: usize,
    ) -> (SocketAddr, Receiver<Result<Accepted>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = channel();
        let (s, store, window) = (s.clone(), store.clone(), window.clone());
        thread::spawn(move || {
            for _ in 0..n {
                let (socket, _) = listener.accept().unwrap();
                let (s, store, window, tx) = (s.clone(), store.clone(), window.clone(), tx.clone());
                thread::spawn(move || {
                    let _ = tx.send(accept_any(socket, &s, &store, &window, T));
                });
            }
        });
        (addr, rx)
    }

    fn dial(addr: SocketAddr) -> TcpStream {
        TcpStream::connect_timeout(&addr, T).unwrap()
    }

    fn next(rx: &Receiver<Result<Accepted>>) -> Result<Accepted> {
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn err_of(r: Result<Accepted>) -> BoxErr {
        match r {
            Ok(_) => panic!("koneksi seharusnya ditolak"),
            Err(e) => e,
        }
    }

    /// Galat pertama yang dilihat klien: galat connect, atau galat bacaan pertama.
    fn client_rejection(r: Result<Connection>) -> BoxErr {
        match r {
            Err(e) => e,
            Ok(mut conn) => match conn.read_frame() {
                Err(e) => e.into(),
                Ok(_) => panic!("klien seharusnya ditolak"),
            },
        }
    }

    fn server_rustls(e: &BoxErr) -> Option<&rustls::Error> {
        find_rustls(&**e)
    }

    fn unknown_issuer() -> rustls::Error {
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)
    }

    struct World {
        s: Arc<Identity>,
        a: Identity,
        server_store: TrustStore,
        client_store: TrustStore,
    }

    fn world() -> World {
        let s = Arc::new(Identity::generate().unwrap());
        let a = Identity::generate().unwrap();
        let server_store = TrustStore::new();
        server_store.insert(peer_of(&a));
        let client_store = TrustStore::new();
        client_store.insert(peer_of(&s));
        World {
            s,
            a,
            server_store,
            client_store,
        }
    }

    #[test]
    fn dua_klien_tepercaya_pada_satu_listener() {
        let w = world();
        let b = Identity::generate().unwrap();
        w.server_store.insert(peer_of(&b));
        let (addr, rx) = serve(&w.s, &w.server_store, &PairAcceptGate::default(), 2);
        let sid = w.s.fingerprint();
        let mut clients = Vec::new();
        for (id, tag) in [(w.a, b'A'), (b, b'B')] {
            let store = w.client_store.clone();
            clients.push(thread::spawn(move || {
                let mut c =
                    connect_trusted(dial(addr), &id, &store, sid, Channel::Control, T).unwrap();
                c.write_frame(&[tag; 4]).unwrap();
                (id.fingerprint(), c.read_frame().unwrap())
            }));
        }
        let mut peers = BTreeSet::new();
        for _ in 0..2 {
            let Ok(Accepted::Trusted { mut conn, peer }) = next(&rx) else {
                panic!("diharapkan Trusted");
            };
            assert_eq!(conn.channel(), Channel::Control);
            let frame = conn.read_frame().unwrap();
            conn.write_frame(&frame).unwrap();
            peers.insert(peer);
        }
        let mut got = BTreeSet::new();
        for c in clients {
            let (id, echoed) = c.join().unwrap();
            assert!(echoed == [b'A'; 4] || echoed == [b'B'; 4]);
            got.insert(id);
        }
        assert_eq!(peers, got);
        assert_eq!(peers.len(), 2);
    }

    fn rejects_unknown(window_open: bool) {
        let w = world();
        let stranger = Identity::generate().unwrap();
        let window = PairAcceptGate::default();
        if window_open {
            window.open();
        }
        let sid = w.s.fingerprint();
        let rounds = 20;
        let (addr, rx) = serve(&w.s, &w.server_store, &window, rounds * 2);
        for _ in 0..rounds {
            for channel in [Channel::Control, Channel::Data] {
                if channel == Channel::Control {
                    let r =
                        connect_trusted(dial(addr), &stranger, &w.client_store, sid, channel, T);
                    let e = client_rejection(r);
                    assert!(is_unknown_ca(&*e), "{channel:?}: {e}");
                } else {
                    // Kanal data belum terikat: alert dibaca lewat klien mentah.
                    let verifier =
                        Arc::new(TrustedServerVerifier::new(w.client_store.clone(), sid));
                    let cfg = client_config(
                        stranger.certificate().clone(),
                        stranger.private_key(),
                        verifier,
                        ALPN_DATA,
                    )
                    .unwrap();
                    let e = raw_client(cfg, addr).expect("klien harus ditolak");
                    assert!(is_unknown_ca(&e), "{channel:?}: {e}");
                }
                let server = err_of(next(&rx));
                assert_eq!(server_rustls(&server), Some(&unknown_issuer()));
            }
        }
    }

    #[test]
    fn klien_tak_dikenal_menerima_unknown_ca_lewat_tcp() {
        rejects_unknown(false);
    }

    #[test]
    fn jendela_pair_terbuka_tidak_membuka_control_dan_data() {
        rejects_unknown(true);
    }

    #[test]
    fn store_kosong_unknown_ca() {
        let w = world();
        let (addr, rx) = serve(&w.s, &TrustStore::new(), &PairAcceptGate::default(), 1);
        let r = connect_trusted(
            dial(addr),
            &w.a,
            &w.client_store,
            w.s.fingerprint(),
            Channel::Control,
            T,
        );
        assert!(is_unknown_ca(&*client_rejection(r)));
        assert_eq!(server_rustls(&err_of(next(&rx))), Some(&unknown_issuer()));
    }

    #[test]
    fn peer_dicabut_di_antara_dua_koneksi_ditolak() {
        let w = world();
        let sid = w.s.fingerprint();
        let (addr, rx) = serve(&w.s, &w.server_store, &PairAcceptGate::default(), 2);
        let first =
            connect_trusted(dial(addr), &w.a, &w.client_store, sid, Channel::Control, T).unwrap();
        assert!(matches!(next(&rx), Ok(Accepted::Trusted { .. })));
        w.server_store.remove(&w.a.fingerprint());
        let r = connect_trusted(dial(addr), &w.a, &w.client_store, sid, Channel::Control, T);
        assert!(is_unknown_ca(&*client_rejection(r)));
        assert!(next(&rx).is_err());
        drop(first);
    }

    #[test]
    fn pair_tertutup_ditolak_terbuka_diterima() {
        let w = world();
        let c = Identity::generate().unwrap();
        let window = PairAcceptGate::default();
        let (addr, rx) = serve(&w.s, &TrustStore::new(), &window, 2);

        let r = connect_pairing(dial(addr), &c, T).map(|(conn, _)| conn);
        assert!(is_unknown_ca(&*client_rejection(r)));
        assert_eq!(server_rustls(&err_of(next(&rx))), Some(&unknown_issuer()));

        window.open();
        let (conn_c, server_cert) = connect_pairing(dial(addr), &c, T).unwrap();
        let Ok(Accepted::Pairing {
            conn: conn_s,
            peer_cert,
        }) = next(&rx)
        else {
            panic!("diharapkan Pairing");
        };
        assert_eq!(peer_cert.as_ref(), c.certificate().as_ref());
        assert_eq!(server_cert.as_ref(), w.s.certificate().as_ref());
        assert_eq!(conn_c.channel(), Channel::Pair);
        assert_eq!(conn_s.channel(), Channel::Pair);
        assert!(conn_c.pairing_v2() && conn_s.pairing_v2());
        let ex_c = conn_c.exporter(PAIR_EXPORTER, &[]).unwrap();
        assert_eq!(ex_c, conn_s.exporter(PAIR_EXPORTER, &[]).unwrap());
        assert_ne!(ex_c, [0; 32]);
    }

    #[test]
    fn legacy_client_still_pairs_using_v1() {
        let w = world();
        let window = PairAcceptGate::default();
        window.open();
        let (addr, rx) = serve(&w.s, &TrustStore::new(), &window, 1);
        let cfg = raw_config(vec![ALPN_PAIR.to_vec()], &w.a);
        let client =
            ClientConnection::new(cfg, ServerName::try_from(SERVER_NAME).unwrap()).unwrap();
        let mut tls = client.into();
        let mut io = Io::new(dial(addr).into(), T).unwrap();
        handshake_io(&mut tls, &mut io).unwrap();
        assert_eq!(tls.alpn_protocol(), Some(ALPN_PAIR));
        let Ok(Accepted::Pairing { conn, .. }) = next(&rx) else {
            panic!("expected a pairing connection");
        };
        assert!(!conn.pairing_v2());
    }

    #[test]
    fn legacy_server_can_select_v1_without_a_second_connection() {
        let w = world();
        let window = PairAcceptGate::default();
        window.open();
        let verifier = Arc::new(PairClientVerifier::new(window, w.s.certificate().clone()));
        let cfg = server_config(
            w.s.certificate().clone(),
            w.s.private_key(),
            verifier,
            ALPN_PAIR,
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut io = Io::new(socket.into(), T).unwrap();
            let mut tls = rustls::ServerConnection::new(cfg).unwrap().into();
            handshake_io(&mut tls, &mut io).unwrap();
            assert_eq!(tls.alpn_protocol(), Some(ALPN_PAIR));
        });
        let (conn, cert) = connect_pairing(dial(addr), &w.a, T).unwrap();
        assert_eq!(&cert, w.s.certificate());
        assert!(!conn.pairing_v2());
        server.join().unwrap();
    }

    fn raw_config(alpn: Vec<Vec<u8>>, own: &Identity) -> Arc<ClientConfig> {
        let verifier = Arc::new(PairServerVerifier::new(own.certificate().clone()));
        let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(vec![own.certificate().clone()], own.private_key())
            .unwrap();
        cfg.alpn_protocols = alpn;
        Arc::new(cfg)
    }

    /// Jalankan jabat tangan klien mentah lalu satu putaran I/O lagi (alert TLS 1.3
    /// tiba sesudah jabat tangan klien selesai). Mengembalikan galat pertama.
    fn raw_client(cfg: Arc<ClientConfig>, addr: SocketAddr) -> Option<io::Error> {
        let mut tcp = dial(addr);
        tcp.set_read_timeout(Some(T)).unwrap();
        let mut tls =
            ClientConnection::new(cfg, ServerName::try_from(SERVER_NAME).unwrap()).unwrap();
        while tls.is_handshaking() {
            if let Err(e) = tls.complete_io(&mut tcp) {
                return Some(e);
            }
        }
        tls.complete_io(&mut tcp).err()
    }

    #[test]
    fn tanpa_alpn_dan_alpn_tak_dikenal_ditolak() {
        let w = world();
        let window = PairAcceptGate::default();
        window.open();
        let (addr, rx) = serve(&w.s, &w.server_store, &window, 2);
        let e = raw_client(raw_config(vec![], &w.a), addr).expect("klien harus ditolak");
        assert_eq!(
            find_rustls(&e),
            Some(&rustls::Error::AlertReceived(
                AlertDescription::NoApplicationProtocol
            ))
        );
        assert_eq!(
            server_rustls(&err_of(next(&rx))),
            Some(&rustls::Error::NoApplicationProtocol)
        );
        let e = raw_client(raw_config(vec![b"tetituts/lain/9".to_vec()], &w.a), addr);
        assert!(e.is_some());
        assert_eq!(
            server_rustls(&err_of(next(&rx))),
            Some(&rustls::Error::NoApplicationProtocol)
        );
    }

    #[test]
    fn bukan_tls_ditolak_tanpa_panic() {
        use std::io::Write;
        let w = world();
        let (addr, rx) = serve(&w.s, &w.server_store, &PairAcceptGate::default(), 2);
        let mut tcp = dial(addr);
        tcp.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let _ = err_of(next(&rx));
        let mut seen = Vec::new();
        tcp.set_read_timeout(Some(T)).unwrap();
        let _ = tcp.read_to_end(&mut seen);
        // Tertutup sebelum ClientHello selesai: galat, bukan panic.
        drop(dial(addr));
        let _ = err_of(next(&rx));
    }

    #[test]
    fn connect_trusted_ke_server_yang_bukan_peer_diharapkan_ditolak() {
        let w = world();
        let other = Identity::generate().unwrap();
        w.client_store.insert(peer_of(&other));
        let (addr, rx) = serve(&w.s, &w.server_store, &PairAcceptGate::default(), 1);
        let r = connect_trusted(
            dial(addr),
            &w.a,
            &w.client_store,
            other.fingerprint(),
            Channel::Control,
            T,
        );
        let e = match r {
            Err(e) => e,
            Ok(_) => panic!("seharusnya ditolak"),
        };
        assert_eq!(server_rustls(&e), Some(&unknown_issuer()));
        assert!(next(&rx).is_err());
        // Kanal pair tidak boleh lewat connect_trusted (galat sebelum jaringan).
        let (addr, _rx) = serve(&w.s, &w.server_store, &PairAcceptGate::default(), 1);
        let r = connect_trusted(dial(addr), &w.a, &w.client_store, [0; 32], Channel::Pair, T);
        assert!(r.is_err());
    }

    #[derive(Debug)]
    struct Forged(Arc<CertifiedKey>);
    impl ResolvesClientCert for Forged {
        fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
        fn has_certs(&self) -> bool {
            true
        }
    }

    #[test]
    fn tanda_tangan_palsu_lewat_tcp_ditolak() {
        let w = world();
        let b = Identity::generate().unwrap();
        let key_b = rustls::crypto::ring::sign::any_supported_type(&b.private_key()).unwrap();
        let forged = Arc::new(CertifiedKey::new(vec![w.a.certificate().clone()], key_b));
        let verifier = Arc::new(TrustedServerVerifier::new(
            w.client_store.clone(),
            w.s.fingerprint(),
        ));
        let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_cert_resolver(Arc::new(Forged(forged)));
        cfg.alpn_protocols = vec![ALPN_CONTROL.to_vec()];
        let (addr, rx) = serve(&w.s, &w.server_store, &PairAcceptGate::default(), 1);
        let e = raw_client(Arc::new(cfg), addr).expect("klien harus melihat penolakan");
        assert!(matches!(
            find_rustls(&e),
            Some(rustls::Error::AlertReceived(_))
        ));
        assert!(next(&rx).is_err());
    }

    #[test]
    fn klien_diam_membuat_accept_any_timed_out() {
        let w = world();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _idle = dial(addr);
        let (socket, _) = listener.accept().unwrap();
        let started = Instant::now();
        let r = accept_any(
            socket,
            &w.s,
            &w.server_store,
            &PairAcceptGate::default(),
            Duration::from_millis(400),
        );
        let waited = started.elapsed();
        let e = err_of(r);
        let kind = e.downcast_ref::<io::Error>().map(io::Error::kind);
        assert_eq!(kind, Some(io::ErrorKind::TimedOut), "{e}");
        assert!(waited >= Duration::from_millis(300), "{waited:?}");
        assert!(waited < Duration::from_secs(3), "{waited:?}");
    }

    #[test]
    fn is_unknown_ca_mengenali_rantai_galat() {
        let inner = rustls::Error::AlertReceived(AlertDescription::UnknownCA);
        let wrapped = io::Error::new(io::ErrorKind::InvalidData, inner);
        assert!(is_unknown_ca(&wrapped));
        let boxed: BoxErr = wrapped.into();
        assert!(is_unknown_ca(&*boxed));
        let other = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::AlertReceived(AlertDescription::BadCertificate),
        );
        assert!(!is_unknown_ca(&other));
        assert!(!is_unknown_ca(&io::Error::other("x")));
    }
}
