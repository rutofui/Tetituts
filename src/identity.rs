//! Long-lived device identity. The owner stores its serialized record in an OS credential store.

use crate::pairing::{fingerprint, MAX_CERTIFICATE_BYTES};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::io;
use zeroize::Zeroizing;

pub const SERVER_NAME: &str = "tetituts.local";
const RECORD_VERSION: u8 = 1;
const MAX_KEY_BYTES: usize = 4 * 1024;

pub struct Identity {
    certificate: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
}

impl Identity {
    pub fn generate() -> Result<Self, rcgen::Error> {
        let generated = rcgen::generate_simple_self_signed(vec![SERVER_NAME.to_owned()])?;
        Ok(Self {
            certificate: generated.cert.der().clone(),
            key: generated.signing_key.serialize_der().into(),
        })
    }

    pub fn certificate(&self) -> &CertificateDer<'static> {
        &self.certificate
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        fingerprint(&self.certificate)
    }

    /// Kunci privat untuk konfigurasi TLS transport multi-peer. Hanya di
    /// dalam crate; tidak pernah ditulis ke luar selain lewat `credential_record`.
    pub(crate) fn private_key(&self) -> rustls::pki_types::PrivateKeyDer<'static> {
        self.key.clone_key().into()
    }

    /// This record contains the private key and must stay in the credential store.
    pub fn credential_record(&self) -> Zeroizing<Vec<u8>> {
        let key = self.key.secret_pkcs8_der();
        let mut record = Zeroizing::new(Vec::with_capacity(3 + self.certificate.len() + key.len()));
        record.push(RECORD_VERSION);
        record.extend_from_slice(&(self.certificate.len() as u16).to_be_bytes());
        record.extend_from_slice(&self.certificate);
        record.extend_from_slice(key);
        record
    }

    pub fn from_credential_record(record: &[u8]) -> io::Result<Self> {
        let [RECORD_VERSION, high, low, body @ ..] = record else {
            return Err(invalid_identity());
        };
        let cert_length = usize::from(u16::from_be_bytes([*high, *low]));
        let (certificate, key) = body
            .split_at_checked(cert_length)
            .ok_or_else(invalid_identity)?;
        if !(1..=MAX_CERTIFICATE_BYTES).contains(&certificate.len())
            || !(1..=MAX_KEY_BYTES).contains(&key.len())
        {
            return Err(invalid_identity());
        }
        let identity = Self {
            certificate: certificate.to_vec().into(),
            key: key.to_vec().into(),
        };
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(identity.certificate.clone())
            .map_err(|_| invalid_identity())?;
        crate::transport::tls_client_builder()
            .map_err(|_| invalid_identity())?
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![identity.certificate.clone()],
                identity.key.clone_key().into(),
            )
            .map_err(|_| invalid_identity())?;
        Ok(identity)
    }
}

fn invalid_identity() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid Tetituts credential record or certificate",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_roundtrip_rejects_truncated_records() {
        let identity = Identity::generate().unwrap();
        let record = identity.credential_record();
        let loaded = Identity::from_credential_record(&record).unwrap();
        assert_eq!(identity.fingerprint(), loaded.fingerprint());
        assert!(Identity::from_credential_record(&record[..3]).is_err());
        assert!(Identity::from_credential_record(&record[..record.len() - 1]).is_err());
    }
}
