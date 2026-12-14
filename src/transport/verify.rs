//! Verifier dan konfigurasi rustls untuk koneksi tepercaya dan pemasangan.
//!
//! Semua verifier bersifat kustom (tidak pernah membangun `WebPkiClientVerifier`,
//! F-12) dan membaca keadaan HIDUP (`TrustStore`, `PairAcceptGate`) pada setiap
//! jabat tangan, sehingga pencabutan dan penutupan jendela berlaku seketika untuk
//! koneksi berikutnya. Resumption dimatikan di kedua sisi oleh pembangun konfigurasi.
//! API dan keterbatasan: `docs/kontrak/rustls-d07.md`.

use super::Result;
use crate::pairing::MAX_CERTIFICATE_BYTES;
use crate::proto::DeviceId;
use crate::trust::TrustStore;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig,
    SignatureScheme,
};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

// Contract D-07 pins `ring` as the core crypto provider; rustls 0.23.48 deprecated
// `ring::default_provider` in favor of post-quantum aws-lc-rs.
#[allow(deprecated)]
fn algorithms() -> WebPkiSupportedAlgorithms {
    rustls::crypto::ring::default_provider().signature_verification_algorithms
}

fn unknown_issuer() -> Error {
    Error::InvalidCertificate(CertificateError::UnknownIssuer)
}

fn bad_encoding() -> Error {
    Error::InvalidCertificate(CertificateError::BadEncoding)
}

/// Gerbang penerimaan sertifikat tak dikenal di ALPN `pair/1` (lapisan transport).
/// Klon berbagi keadaan yang sama; dibaca verifier PER JABAT TANGAN (menutup race
/// antara ClientHello dan Certificate).
///
/// BUKAN `PairingWindow` milik WS-11 (60 s, 3 percobaan): gerbang ini hanya
/// bendera transport. Engine WAJIB menyinkronkannya dengan status jendela
/// buka dengan `open_until(tenggat jendela)` saat jendela dibuka, dan
/// `close()` saat jendela kedaluwarsa, percobaan habis, atau pemasangan sukses.
/// `open_until` menutup sendiri saat tenggat lewat sebagai jaring pengaman.
#[derive(Clone, Debug, Default)]
pub struct PairAcceptGate {
    state: Arc<Mutex<GateState>>,
}

#[derive(Clone, Copy, Debug, Default)]
enum GateState {
    #[default]
    Closed,
    Open,
    Until(Instant),
}

impl PairAcceptGate {
    fn set(&self, state: GateState) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// Buka tanpa tenggat; pemanggil wajib `close()`. Utamakan `open_until`.
    pub fn open(&self) {
        self.set(GateState::Open);
    }

    /// Buka sampai `deadline` (eksklusif); setelahnya `is_open()` = false.
    pub fn open_until(&self, deadline: Instant) {
        self.set(GateState::Until(deadline));
    }

    pub fn close(&self) {
        self.set(GateState::Closed);
    }

    pub fn is_open(&self) -> bool {
        match *self.state.lock().unwrap_or_else(PoisonError::into_inner) {
            GateState::Closed => false,
            GateState::Open => true,
            GateState::Until(deadline) => Instant::now() < deadline,
        }
    }
}

/// Verifier klien untuk ALPN control/data: DER sertifikat klien harus persis entri
/// store hidup. Store kosong atau sertifikat tak dikenal -> `UnknownIssuer`
/// (alert `unknown_ca`).
pub(crate) struct TrustClientVerifier {
    trust: TrustStore,
    own: CertificateDer<'static>,
    algs: WebPkiSupportedAlgorithms,
}

impl TrustClientVerifier {
    pub(crate) fn new(trust: TrustStore, own: CertificateDer<'static>) -> Self {
        Self {
            trust,
            own,
            algs: algorithms(),
        }
    }
}

impl fmt::Debug for TrustClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TrustClientVerifier")
    }
}

impl ClientCertVerifier for TrustClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, Error> {
        if !intermediates.is_empty() || end_entity.as_ref() == self.own.as_ref() {
            return Err(unknown_issuer());
        }
        match self.trust.trusted_cert(end_entity.as_ref()) {
            Some(_) => Ok(ClientCertVerified::assertion()),
            None => Err(unknown_issuer()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// Verifier klien untuk ALPN pair: sertifikat tak dikenal diterima hanya saat
/// jendela terbuka; satu sertifikat, <= `MAX_CERTIFICATE_BYTES`, bukan sertifikat sendiri.
pub(crate) struct PairClientVerifier {
    window: PairAcceptGate,
    own: CertificateDer<'static>,
    algs: WebPkiSupportedAlgorithms,
}

impl PairClientVerifier {
    pub(crate) fn new(window: PairAcceptGate, own: CertificateDer<'static>) -> Self {
        Self {
            window,
            own,
            algs: algorithms(),
        }
    }
}

impl fmt::Debug for PairClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairClientVerifier")
    }
}

impl ClientCertVerifier for PairClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, Error> {
        if !self.window.is_open() {
            return Err(unknown_issuer());
        }
        if !intermediates.is_empty() || end_entity.len() > MAX_CERTIFICATE_BYTES {
            return Err(bad_encoding());
        }
        if end_entity.as_ref() == self.own.as_ref() {
            return Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// Verifier server untuk pendial kendali/data: sertifikat server harus PERSIS DER
/// entri store untuk `peer` SAAT INI. `server_name` diabaikan.
pub(crate) struct TrustedServerVerifier {
    trust: TrustStore,
    peer: DeviceId,
    algs: WebPkiSupportedAlgorithms,
}

impl TrustedServerVerifier {
    pub(crate) fn new(trust: TrustStore, peer: DeviceId) -> Self {
        Self {
            trust,
            peer,
            algs: algorithms(),
        }
    }
}

impl fmt::Debug for TrustedServerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TrustedServerVerifier")
    }
}

impl ServerCertVerifier for TrustedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        if !intermediates.is_empty() {
            return Err(unknown_issuer());
        }
        match self.trust.get(&self.peer) {
            Some(p) if p.cert.as_ref() == end_entity.as_ref() => {
                Ok(ServerCertVerified::assertion())
            }
            _ => Err(unknown_issuer()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// Verifier server untuk pemrakarsa pair: menerima satu sertifikat tak dikenal
/// (<= `MAX_CERTIFICATE_BYTES`, bukan sertifikat sendiri); tanda tangan tetap diverifikasi.
pub(crate) struct PairServerVerifier {
    own: CertificateDer<'static>,
    algs: WebPkiSupportedAlgorithms,
}

impl PairServerVerifier {
    pub(crate) fn new(own: CertificateDer<'static>) -> Self {
        Self {
            own,
            algs: algorithms(),
        }
    }
}

impl fmt::Debug for PairServerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairServerVerifier")
    }
}

impl ServerCertVerifier for PairServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        if !intermediates.is_empty() || end_entity.len() > MAX_CERTIFICATE_BYTES {
            return Err(bad_encoding());
        }
        if end_entity.as_ref() == self.own.as_ref() {
            return Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// Konfigurasi server: TLS 1.3 saja, satu ALPN, resumption mati.
pub(crate) fn server_config(
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    verifier: Arc<dyn ClientCertVerifier>,
    alpn: &[u8],
) -> Result<Arc<ServerConfig>> {
    let mut cfg = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert], key)?;
    cfg.alpn_protocols = vec![alpn.to_vec()];
    cfg.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    cfg.send_tls13_tickets = 0;
    Ok(Arc::new(cfg))
}

/// Konfigurasi klien: TLS 1.3 saja, satu ALPN, resumption mati.
pub(crate) fn client_config(
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    verifier: Arc<dyn ServerCertVerifier>,
    alpn: &[u8],
) -> Result<Arc<ClientConfig>> {
    let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![cert], key)?;
    cfg.alpn_protocols = vec![alpn.to_vec()];
    cfg.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Identity, SERVER_NAME};
    use crate::proto::{Perms, ALPN_CONTROL, ALPN_DATA, ALPN_PAIR};
    use crate::trust::TrustedPeer;
    use rustls::client::ResolvesClientCert;
    use rustls::sign::CertifiedKey;
    use rustls::{AlertDescription, ClientConnection, Connection, HandshakeKind, ServerConnection};

    struct Out {
        client: Connection,
        server: Connection,
        cerr: Option<Error>,
        serr: Option<Error>,
    }

    impl Out {
        fn established(&self) -> bool {
            self.cerr.is_none()
                && self.serr.is_none()
                && !self.client.is_handshaking()
                && !self.server.is_handshaking()
        }
    }

    /// Memindahkan semua byte tertunda `from` -> `to`; true bila ada kemajuan.
    fn transfer(from: &mut Connection, to: &mut Connection, to_err: &mut Option<Error>) -> bool {
        let mut buf = Vec::new();
        while from.wants_write() {
            from.write_tls(&mut buf).unwrap();
        }
        if buf.is_empty() {
            return false;
        }
        if to_err.is_none() {
            let mut rest = &buf[..];
            while !rest.is_empty() {
                to.read_tls(&mut rest).unwrap();
                if let Err(e) = to.process_new_packets() {
                    *to_err = Some(e);
                    break;
                }
            }
        }
        true
    }

    fn handshake(cc: &Arc<ClientConfig>, sc: &Arc<ServerConfig>) -> Out {
        let mut client: Connection =
            ClientConnection::new(cc.clone(), ServerName::try_from(SERVER_NAME).unwrap())
                .unwrap()
                .into();
        let mut server: Connection = ServerConnection::new(sc.clone()).unwrap().into();
        let (mut cerr, mut serr) = (None, None);
        for _ in 0..100 {
            let a = transfer(&mut client, &mut server, &mut serr);
            let b = transfer(&mut server, &mut client, &mut cerr);
            if !a && !b {
                break;
            }
        }
        Out {
            client,
            server,
            cerr,
            serr,
        }
    }

    fn peer_of(id: &Identity) -> TrustedPeer {
        TrustedPeer::new(id.certificate().clone(), "peer", Perms::default()).unwrap()
    }

    fn id_of(id: &Identity) -> DeviceId {
        id.fingerprint()
    }

    fn trust_server(server: &Identity, store: &TrustStore, alpn: &[u8]) -> Arc<ServerConfig> {
        let v = Arc::new(TrustClientVerifier::new(
            store.clone(),
            server.certificate().clone(),
        ));
        server_config(server.certificate().clone(), server.private_key(), v, alpn).unwrap()
    }

    fn trust_client(
        client: &Identity,
        store: &TrustStore,
        expected: DeviceId,
        alpn: &[u8],
    ) -> Arc<ClientConfig> {
        let v = Arc::new(TrustedServerVerifier::new(store.clone(), expected));
        client_config(client.certificate().clone(), client.private_key(), v, alpn).unwrap()
    }

    fn pair_server(server: &Identity, window: &PairAcceptGate) -> Arc<ServerConfig> {
        let v = Arc::new(PairClientVerifier::new(
            window.clone(),
            server.certificate().clone(),
        ));
        server_config(
            server.certificate().clone(),
            server.private_key(),
            v,
            ALPN_PAIR,
        )
        .unwrap()
    }

    fn pair_client(client: &Identity) -> Arc<ClientConfig> {
        let v = Arc::new(PairServerVerifier::new(client.certificate().clone()));
        client_config(
            client.certificate().clone(),
            client.private_key(),
            v,
            ALPN_PAIR,
        )
        .unwrap()
    }

    /// Store yang saling mengenal: server mengenal klien, klien mengenal server.
    fn world() -> (Identity, Identity, TrustStore, TrustStore) {
        let s = Identity::generate().unwrap();
        let a = Identity::generate().unwrap();
        let server_store = TrustStore::new();
        server_store.insert(peer_of(&a));
        let client_store = TrustStore::new();
        client_store.insert(peer_of(&s));
        (s, a, server_store, client_store)
    }

    #[test]
    fn pairing_window_dibagi_antar_klon() {
        let w = PairAcceptGate::default();
        let w2 = w.clone();
        assert!(!w.is_open());
        w2.open();
        assert!(w.is_open());
        w.close();
        assert!(!w2.is_open());
    }

    #[test]
    fn pair_accept_gate_menutup_sendiri_saat_tenggat_lewat() {
        use std::time::Duration;
        let w = PairAcceptGate::default();
        w.open_until(Instant::now() + Duration::from_secs(60));
        assert!(w.is_open());
        w.open_until(Instant::now() - Duration::from_millis(1));
        assert!(!w.clone().is_open());
        w.open_until(Instant::now() + Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(80));
        assert!(!w.is_open());
        w.open();
        assert!(w.is_open());
        w.close();
        assert!(!w.is_open());
    }

    #[test]
    fn klien_tepercaya_diterima_di_control_dan_data() {
        let (s, a, ss, cs) = world();
        for alpn in [ALPN_CONTROL, ALPN_DATA] {
            let out = handshake(
                &trust_client(&a, &cs, id_of(&s), alpn),
                &trust_server(&s, &ss, alpn),
            );
            assert!(out.established(), "{:?} {:?}", out.cerr, out.serr);
            assert_eq!(out.server.alpn_protocol(), Some(alpn));
            assert_eq!(out.client.alpn_protocol(), Some(alpn));
            let seen = out.server.peer_certificates().unwrap();
            assert_eq!(seen[0].as_ref(), a.certificate().as_ref());
            let seen = out.client.peer_certificates().unwrap();
            assert_eq!(seen[0].as_ref(), s.certificate().as_ref());
        }
    }

    fn assert_unknown_ca(out: &Out) {
        assert_eq!(out.serr, Some(unknown_issuer()));
        assert_eq!(
            out.cerr,
            Some(Error::AlertReceived(AlertDescription::UnknownCA))
        );
    }

    #[test]
    fn klien_tak_dikenal_ditolak_unknown_ca() {
        let (s, _a, ss, cs) = world();
        let stranger = Identity::generate().unwrap();
        for alpn in [ALPN_CONTROL, ALPN_DATA] {
            let out = handshake(
                &trust_client(&stranger, &cs, id_of(&s), alpn),
                &trust_server(&s, &ss, alpn),
            );
            assert_unknown_ca(&out);
        }
    }

    #[test]
    fn store_kosong_ditolak_unknown_ca() {
        let (s, a, _ss, cs) = world();
        let empty = TrustStore::new();
        let out = handshake(
            &trust_client(&a, &cs, id_of(&s), ALPN_CONTROL),
            &trust_server(&s, &empty, ALPN_CONTROL),
        );
        assert_unknown_ca(&out);
    }

    #[test]
    fn pencabutan_di_antara_dua_jabat_tangan_berlaku_seketika() {
        let (s, a, ss, cs) = world();
        let cc = trust_client(&a, &cs, id_of(&s), ALPN_CONTROL);
        let sc = trust_server(&s, &ss, ALPN_CONTROL);
        assert!(handshake(&cc, &sc).established());
        assert!(ss.remove(&id_of(&a)).is_some());
        assert_unknown_ca(&handshake(&cc, &sc));
        ss.insert(peer_of(&a));
        assert!(handshake(&cc, &sc).established());
    }

    #[test]
    fn resumption_mati_jabat_tangan_selalu_full_di_kedua_ujung() {
        let (s, a, ss, cs) = world();
        let cc = trust_client(&a, &cs, id_of(&s), ALPN_CONTROL);
        let sc = trust_server(&s, &ss, ALPN_CONTROL);
        for _ in 0..3 {
            let out = handshake(&cc, &sc);
            assert!(out.established());
            assert_eq!(out.client.handshake_kind(), Some(HandshakeKind::Full));
            assert_eq!(out.server.handshake_kind(), Some(HandshakeKind::Full));
        }
    }

    #[test]
    fn pair_mengikuti_jendela() {
        let s = Identity::generate().unwrap();
        let c = Identity::generate().unwrap();
        let w = PairAcceptGate::default();
        let sc = pair_server(&s, &w);
        let cc = pair_client(&c);

        let out = handshake(&cc, &sc);
        assert_unknown_ca(&out);

        w.open();
        let out = handshake(&cc, &sc);
        assert!(out.established(), "{:?} {:?}", out.cerr, out.serr);
        assert_eq!(out.server.alpn_protocol(), Some(ALPN_PAIR));
        assert_eq!(
            out.server.peer_certificates().unwrap()[0].as_ref(),
            c.certificate().as_ref()
        );
        assert_eq!(
            out.client.peer_certificates().unwrap()[0].as_ref(),
            s.certificate().as_ref()
        );

        w.close();
        assert_unknown_ca(&handshake(&cc, &sc));
    }

    #[test]
    fn pair_menolak_rantai_dua_sertifikat() {
        let s = Identity::generate().unwrap();
        let c = Identity::generate().unwrap();
        let extra = Identity::generate().unwrap();
        let w = PairAcceptGate::default();
        w.open();
        let sc = pair_server(&s, &w);
        let v = Arc::new(PairServerVerifier::new(c.certificate().clone()));
        let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .dangerous()
            .with_custom_certificate_verifier(v)
            .with_client_auth_cert(
                vec![c.certificate().clone(), extra.certificate().clone()],
                c.private_key(),
            )
            .unwrap();
        cfg.alpn_protocols = vec![ALPN_PAIR.to_vec()];
        let out = handshake(&Arc::new(cfg), &sc);
        assert_eq!(out.serr, Some(bad_encoding()));
        assert_eq!(
            out.cerr,
            Some(Error::AlertReceived(AlertDescription::BadCertificate))
        );
    }

    #[test]
    fn pair_menolak_sertifikat_sendiri_dan_terlalu_besar() {
        let s = Identity::generate().unwrap();
        let w = PairAcceptGate::default();
        w.open();
        // Klien menyajikan sertifikat milik server sendiri.
        let sc = pair_server(&s, &w);
        let v = Arc::new(PairServerVerifier::new(
            Identity::generate().unwrap().certificate().clone(),
        ));
        let cc = client_config(s.certificate().clone(), s.private_key(), v, ALPN_PAIR).unwrap();
        let out = handshake(&cc, &sc);
        assert_eq!(
            out.serr,
            Some(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure
            ))
        );

        // Verifier langsung: terlalu besar -> BadEncoding; sendiri -> ditolak.
        let pv = PairClientVerifier::new(w.clone(), s.certificate().clone());
        let big = CertificateDer::from(vec![0u8; MAX_CERTIFICATE_BYTES + 1]);
        assert_eq!(
            pv.verify_client_cert(&big, &[], UnixTime::now()).err(),
            Some(bad_encoding())
        );
        let sv = PairServerVerifier::new(s.certificate().clone());
        let name = ServerName::try_from(SERVER_NAME).unwrap();
        assert_eq!(
            sv.verify_server_cert(&big, &[], &name, &[], UnixTime::now())
                .err(),
            Some(bad_encoding())
        );
        assert!(sv
            .verify_server_cert(s.certificate(), &[], &name, &[], UnixTime::now())
            .is_err());
        w.close();
        assert_eq!(
            pv.verify_client_cert(s.certificate(), &[], UnixTime::now())
                .err(),
            Some(unknown_issuer())
        );
    }

    #[test]
    fn trust_menolak_rantai_dan_sertifikat_sendiri() {
        let (s, a, ss, _cs) = world();
        ss.insert(peer_of(&s));
        let v = TrustClientVerifier::new(ss.clone(), s.certificate().clone());
        let now = UnixTime::now();
        assert!(v.verify_client_cert(a.certificate(), &[], now).is_ok());
        assert_eq!(
            v.verify_client_cert(a.certificate(), &[s.certificate().clone()], now)
                .err(),
            Some(unknown_issuer())
        );
        // Sertifikat sendiri ditolak walau (keliru) ada di store.
        assert_eq!(
            v.verify_client_cert(s.certificate(), &[], now).err(),
            Some(unknown_issuer())
        );
    }

    #[derive(Debug)]
    struct Forged(Arc<CertifiedKey>);
    impl ResolvesClientCert for Forged {
        fn resolve(
            &self,
            _hints: &[&[u8]],
            _schemes: &[SignatureScheme],
        ) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
        fn has_certs(&self) -> bool {
            true
        }
    }

    #[test]
    fn tanda_tangan_palsu_ditolak() {
        let (s, a, ss, cs) = world();
        let b = Identity::generate().unwrap();
        // Sertifikat A (tepercaya) dengan kunci B.
        let key_b = rustls::crypto::ring::sign::any_supported_type(&b.private_key()).unwrap();
        let forged = Arc::new(CertifiedKey::new(vec![a.certificate().clone()], key_b));
        let v = Arc::new(TrustedServerVerifier::new(cs.clone(), id_of(&s)));
        let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .dangerous()
            .with_custom_certificate_verifier(v)
            .with_client_cert_resolver(Arc::new(Forged(forged)));
        cfg.alpn_protocols = vec![ALPN_CONTROL.to_vec()];
        let out = handshake(&Arc::new(cfg), &trust_server(&s, &ss, ALPN_CONTROL));
        assert!(!out.established());
        assert!(
            matches!(
                out.serr,
                Some(Error::InvalidCertificate(_))
                    | Some(Error::PeerMisbehaved(_))
                    | Some(Error::General(_))
            ),
            "{:?}",
            out.serr
        );
        assert!(
            matches!(out.cerr, Some(Error::AlertReceived(_))),
            "{:?}",
            out.cerr
        );
    }

    #[test]
    fn server_bukan_peer_yang_diharapkan_ditolak() {
        let (s, a, ss, cs) = world();
        // Server lain, juga ada di store klien sebagai peer lain.
        let other = Identity::generate().unwrap();
        cs.insert(peer_of(&other));
        ss.insert(peer_of(&a));
        let sc_other = trust_server(&other, &ss, ALPN_CONTROL);
        // Klien mengharapkan `s`, tetapi yang dijawab `other`.
        let out = handshake(&trust_client(&a, &cs, id_of(&s), ALPN_CONTROL), &sc_other);
        assert_eq!(out.cerr, Some(unknown_issuer()));
        assert!(!out.established());
        // Mengharapkan `other` -> lolos.
        let out = handshake(
            &trust_client(&a, &cs, id_of(&other), ALPN_CONTROL),
            &sc_other,
        );
        assert!(out.established(), "{:?} {:?}", out.cerr, out.serr);
        // Peer yang diharapkan dicabut dari store klien -> ditolak.
        cs.remove(&id_of(&other));
        let out = handshake(
            &trust_client(&a, &cs, id_of(&other), ALPN_CONTROL),
            &sc_other,
        );
        assert_eq!(out.cerr, Some(unknown_issuer()));
    }

    #[test]
    fn server_dengan_sertifikat_berbeda_untuk_id_sama_ditolak() {
        let (s, a, ss, cs) = world();
        let impostor = Identity::generate().unwrap();
        let sc = trust_server(&impostor, &ss, ALPN_CONTROL);
        let out = handshake(&trust_client(&a, &cs, id_of(&s), ALPN_CONTROL), &sc);
        assert_eq!(out.cerr, Some(unknown_issuer()));
    }
}
