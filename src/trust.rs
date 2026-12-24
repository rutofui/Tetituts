//! Multi-peer trust store (K-7 `peers.json` via `engine::api::Store`).
//!
//! The public signatures form part of the transport contract. The verifier
//! reads the live store at each handshake so revocations apply on the next
//! connection. Copy-on-write keeps `snapshot()` inexpensive and stable across
//! later updates. `TrustedPeer` has the same JSON shape as `PeerRecord`.

use crate::engine::api::{PeerOptions, PeerRecord};
use crate::pairing::{fingerprint, MAX_CERTIFICATE_BYTES};
use crate::proto::{DeviceId, Perms};
use rustls::pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Trusted peer whose `id` always equals `pairing::fingerprint(cert)`, the SHA-256 of the DER
/// bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "PeerRecord", try_from = "PeerRecord")]
pub struct TrustedPeer {
    pub id: DeviceId,
    pub cert: CertificateDer<'static>,
    pub name: String,
    pub perms: Perms,
    pub options: PeerOptions,
    pub awaiting_peer_os: bool,
    pub addresses: Vec<String>,
    /// Pairing awaits confirmation. Control and data channels still accept `pending` peers.
    pub pending: bool,
    /// Seconds since the Unix epoch.
    pub added_at: u64,
}

fn bad_data(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn check_cert_len(len: usize, kind: io::ErrorKind) -> io::Result<()> {
    if len == 0 || len > MAX_CERTIFICATE_BYTES {
        return Err(io::Error::new(
            kind,
            format!("ukuran sertifikat {len} di luar 1..={MAX_CERTIFICATE_BYTES}"),
        ));
    }
    Ok(())
}

impl TrustedPeer {
    /// Create a peer from DER and derive `id` from the certificate fingerprint. Enable
    /// `auto_connect`, disable `swap_ctrl_cmd`, leave addresses empty and clear `pending` by
    /// default.
    pub fn new(
        cert: CertificateDer<'static>,
        name: impl Into<String>,
        perms: Perms,
    ) -> io::Result<Self> {
        check_cert_len(cert.len(), io::ErrorKind::InvalidInput)?;
        let added_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ok(Self {
            id: fingerprint(&cert),
            cert,
            name: name.into(),
            perms,
            options: PeerOptions {
                auto_connect: true,
                swap_ctrl_cmd: false,
                files: Default::default(),
            },
            awaiting_peer_os: false,
            addresses: Vec::new(),
            pending: false,
            added_at,
        })
    }

    /// Read a `peers.json` entry. Return `InvalidData` for malformed Base64, certificate sizes
    /// outside `1..=MAX_CERTIFICATE_BYTES` or a fingerprint that differs from `id`.
    pub fn from_record(record: &PeerRecord) -> io::Result<Self> {
        if record.cert_b64.len() > MAX_CERTIFICATE_BYTES.div_ceil(3) * 4 {
            return Err(bad_data("ukuran base64 sertifikat melebihi batas"));
        }
        let der = b64_decode(&record.cert_b64)?;
        check_cert_len(der.len(), io::ErrorKind::InvalidData)?;
        let cert = CertificateDer::from(der);
        if fingerprint(&cert) != record.id {
            return Err(bad_data(
                "The peer ID does not match the certificate fingerprint",
            ));
        }
        // Before release-to-send was added, a saved edge_send explicitly
        // requested immediate contact. Preserve that choice on upgrade.
        let mut files = record.files;
        files.on_contact = files.edge_send && !record.release_at_edge;
        files.edge_send |= record.release_at_edge;
        Ok(Self {
            id: record.id,
            cert,
            name: record.name.clone(),
            perms: record.perms,
            options: PeerOptions {
                auto_connect: record.auto_connect,
                swap_ctrl_cmd: record.swap_ctrl_cmd,
                // Older versions could retain options after pairing without
                // file access. Discard those options before any later grant.
                files: files.for_permissions(record.perms),
            },
            awaiting_peer_os: record.awaiting_peer_os,
            addresses: record.addresses.clone(),
            pending: record.pending,
            added_at: record.added_at,
        })
    }

    /// Convert to a `peers.json` entry with standard padded Base64 in `cert_b64`.
    pub fn to_record(&self) -> PeerRecord {
        let mut files = self.options.files;
        let release_at_edge = files.edge_send && !files.on_contact;
        files.edge_send &= files.on_contact;
        files.on_contact = false;
        PeerRecord {
            id: self.id,
            name: self.name.clone(),
            cert_b64: b64_encode(self.cert.as_ref()),
            perms: self.perms,
            addresses: self.addresses.clone(),
            auto_connect: self.options.auto_connect,
            swap_ctrl_cmd: self.options.swap_ctrl_cmd,
            awaiting_peer_os: self.awaiting_peer_os,
            files,
            release_at_edge,
            pending: self.pending,
            added_at: self.added_at,
        }
    }
}

impl From<TrustedPeer> for PeerRecord {
    fn from(p: TrustedPeer) -> Self {
        p.to_record()
    }
}

impl TryFrom<PeerRecord> for TrustedPeer {
    type Error = io::Error;
    fn try_from(r: PeerRecord) -> io::Result<Self> {
        TrustedPeer::from_record(&r)
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard padded Base64 (RFC 4648 section 4).
fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Require a multiple of four characters from the standard alphabet, at most two trailing padding
/// characters and zero unused bits for canonical encoding.
fn b64_decode(text: &str) -> io::Result<Vec<u8>> {
    let src = text.as_bytes();
    if !src.len().is_multiple_of(4) {
        return Err(bad_data("The base64 length is not a multiple of 4"));
    }
    let mut out = Vec::with_capacity(src.len() / 4 * 3);
    let quads = src.len() / 4;
    for (qi, q) in src.chunks(4).enumerate() {
        let last = qi + 1 == quads;
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return Err(bad_data("Invalid base64 padding"));
        }
        let mut n: u32 = 0;
        for &c in &q[..4 - pad] {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(bad_data("Invalid base64 character")),
            };
            n = (n << 6) | u32::from(v);
        }
        n <<= 6 * pad as u32;
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        let keep = 3 - pad;
        if bytes[keep..].iter().any(|&b| b != 0) {
            return Err(bad_data("The remaining base64 bits are not zero"));
        }
        out.extend_from_slice(&bytes[..keep]);
    }
    Ok(out)
}

/// Immutable copy-on-write snapshot, cheap to clone and share across threads.
pub type TrustSnapshot = Arc<BTreeMap<DeviceId, TrustedPeer>>;

/// Shared handle to the live store. Clones see the same contents.
#[derive(Clone, Default)]
pub struct TrustStore {
    inner: Arc<RwLock<TrustSnapshot>>,
}

impl TrustStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load `peers.json` entries. Reject corrupt entries and duplicate IDs with `InvalidData`.
    pub fn from_records(records: &[PeerRecord]) -> io::Result<Self> {
        let mut map = BTreeMap::new();
        for r in records {
            let peer = TrustedPeer::from_record(r)?;
            if map.insert(peer.id, peer).is_some() {
                return Err(bad_data("id peer ganda di peers.json"));
            }
        }
        Ok(Self {
            inner: Arc::new(RwLock::new(Arc::new(map))),
        })
    }

    /// Entries for persistence in ID order.
    pub fn to_records(&self) -> Vec<PeerRecord> {
        self.snapshot()
            .values()
            .map(TrustedPeer::to_record)
            .collect()
    }

    /// Snapshot unaffected by later store changes.
    pub fn snapshot(&self) -> TrustSnapshot {
        Arc::clone(&self.inner.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn get(&self, id: &DeviceId) -> Option<TrustedPeer> {
        self.snapshot().get(id).cloned()
    }

    pub fn contains(&self, id: &DeviceId) -> bool {
        self.snapshot().contains_key(id)
    }

    /// Match DER against the current store, including `pending` entries. Return `Some(id)` only
    /// for a byte-for-byte match.
    pub fn trusted_cert(&self, der: &[u8]) -> Option<DeviceId> {
        if der.is_empty() || der.len() > MAX_CERTIFICATE_BYTES {
            return None;
        }
        let id = fingerprint(&CertificateDer::from(der));
        let snap = self.snapshot();
        let peer = snap.get(&id)?;
        (peer.cert.as_ref() == der).then_some(id)
    }

    /// Insert or replace an entry and return the previous entry with the same ID.
    pub fn insert(&self, peer: TrustedPeer) -> Option<TrustedPeer> {
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        Arc::make_mut(&mut guard).insert(peer.id, peer)
    }

    /// Revoke a peer immediately for subsequent handshakes.
    pub fn remove(&self, id: &DeviceId) -> Option<TrustedPeer> {
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if !guard.contains_key(id) {
            return None;
        }
        Arc::make_mut(&mut guard).remove(id)
    }

    /// Update one entry atomically or return `NotFound`. If `f` changes `id` or `cert`, discard
    /// the entire update and return `InvalidInput`. The write lock is held while `f` runs. Calling
    /// this store again from `f` would deadlock.
    pub fn update(&self, id: &DeviceId, f: impl FnOnce(&mut TrustedPeer)) -> io::Result<()> {
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        let mut peer = guard
            .get(id)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Peer not found"))?;
        f(&mut peer);
        if peer.id != *id || peer.cert != guard[id].cert {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "An update cannot change the ID or certificate",
            ));
        }
        Arc::make_mut(&mut guard).insert(*id, peer);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.snapshot().len()
    }

    pub fn is_empty(&self) -> bool {
        self.snapshot().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
    use std::thread;

    fn cert() -> CertificateDer<'static> {
        Identity::generate().unwrap().certificate().clone()
    }

    fn peer(name: &str) -> TrustedPeer {
        TrustedPeer::new(
            cert(),
            name,
            Perms {
                control: true,
                ..Perms::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn new_defaults_dan_validasi() {
        let p = peer("a");
        assert_eq!(p.id, fingerprint(&p.cert));
        assert!(p.options.auto_connect && !p.options.swap_ctrl_cmd);
        assert!(p.addresses.is_empty() && !p.pending && p.added_at > 0);
        for bad in [vec![], vec![0u8; MAX_CERTIFICATE_BYTES + 1]] {
            let e = TrustedPeer::new(CertificateDer::from(bad), "x", Perms::default()).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        }
        assert!(TrustedPeer::new(
            CertificateDer::from(vec![1u8; MAX_CERTIFICATE_BYTES]),
            "x",
            Perms::default()
        )
        .is_ok());
    }

    #[test]
    fn release_at_edge_survives_restart_and_cannot_send_on_contact_after_rollback() {
        let mut p = peer("laptop");
        p.perms.files_send = true;
        p.options.files.edge_send = true;
        for on_contact in [false, true] {
            p.options.files.on_contact = on_contact;
            let json = serde_json::to_value(p.to_record()).unwrap();
            let old_send = json["files"]["edge_send"].as_bool().unwrap_or(false);
            assert_eq!(old_send, on_contact);
            assert!(json["files"].get("on_contact").is_none());
            let record = serde_json::from_value(json).unwrap();
            assert_eq!(
                TrustedPeer::from_record(&record).unwrap().options,
                p.options
            );
        }
    }

    #[test]
    fn loading_an_old_record_drops_file_options_without_corresponding_grants() {
        let mut record = peer("laptop").to_record();
        record.files.accept_direct = true;
        record.files.allow_drop = true;
        record.files.edge_send = true;
        record.perms.files_send = true;
        let p = TrustedPeer::from_record(&record).unwrap();
        assert!(p.options.files.edge_send && p.options.files.on_contact);
        assert!(!p.options.files.accept_direct && !p.options.files.allow_drop);
        record.perms.files_send = false;
        let p = TrustedPeer::from_record(&record).unwrap();
        assert_eq!(p.options.files, Default::default());
    }

    #[test]
    fn roundtrip_record_dan_json() {
        let mut p = peer("laptop");
        p.pending = true;
        p.addresses = vec!["10.0.0.2:4000".into()];
        p.options.swap_ctrl_cmd = true;
        let rec = p.to_record();
        assert_eq!(TrustedPeer::from_record(&rec).unwrap(), p);
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(json, serde_json::to_string(&rec).unwrap());
        let back: TrustedPeer = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        let bad = json.replacen(&hex_of(&p.id), &hex_of(&[7u8; 32]), 1);
        assert!(serde_json::from_str::<TrustedPeer>(&bad).is_err());
    }

    fn hex_of(id: &DeviceId) -> String {
        id.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn base64_vektor_rfc4648() {
        let v = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (raw, enc) in v {
            assert_eq!(b64_encode(raw.as_bytes()), enc);
            assert_eq!(b64_decode(enc).unwrap(), raw.as_bytes());
        }
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(b64_decode(&b64_encode(&all)).unwrap(), all);
        assert_eq!(b64_encode(&[0xfb, 0xff]), "+/8=");
    }

    #[test]
    fn base64_rusak_ditolak() {
        for bad in [
            "Zg=", "Zg", "Zg===", "Zm9v!", "Zm 9v", "Zm9v\n", "Zg==Zm9v", "=Zm9", "Z===", "Zh==",
            "Zm9=", "Zm-v", "Zm_v", "Zm9vYg=a", "====",
        ] {
            let e = b64_decode(bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{bad:?}");
        }
    }

    #[test]
    fn record_rusak_ditolak() {
        let p = peer("a");
        let mut r = p.to_record();
        r.id[0] ^= 1;
        assert_eq!(
            TrustedPeer::from_record(&r).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut r = p.to_record();
        r.cert_b64 = "@@@@".into();
        assert_eq!(
            TrustedPeer::from_record(&r).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut r = p.to_record();
        r.cert_b64 = String::new();
        assert_eq!(
            TrustedPeer::from_record(&r).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let big = vec![9u8; MAX_CERTIFICATE_BYTES + 1];
        let mut r = p.to_record();
        r.id = fingerprint(&CertificateDer::from(big.clone()));
        r.cert_b64 = b64_encode(&big);
        assert_eq!(
            TrustedPeer::from_record(&r).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn id_ganda_ditolak_dan_urut_id() {
        let (a, b, c) = (peer("a"), peer("b"), peer("c"));
        let recs = vec![a.to_record(), b.to_record()];
        let mut dup = recs.clone();
        dup.push(a.to_record());
        assert_eq!(
            TrustStore::from_records(&dup).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        let store =
            TrustStore::from_records(&[c.to_record(), b.to_record(), a.to_record()]).unwrap();
        let ids: Vec<_> = store.to_records().iter().map(|r| r.id).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert_eq!(store.len(), 3);
        assert!(TrustStore::new().is_empty());
        assert_eq!(TrustStore::from_records(&recs).unwrap().len(), 2);
    }

    #[test]
    fn pencabutan_terlihat_lewat_klon() {
        let store = TrustStore::new();
        let other = store.clone();
        let p = peer("a");
        assert!(store.insert(p.clone()).is_none());
        assert!(other.contains(&p.id));
        assert_eq!(other.trusted_cert(p.cert.as_ref()), Some(p.id));
        assert_eq!(store.remove(&p.id), Some(p.clone()));
        assert!(!other.contains(&p.id));
        assert_eq!(other.trusted_cert(p.cert.as_ref()), None);
        assert!(other.remove(&p.id).is_none());
        assert!(other.get(&p.id).is_none());
    }

    #[test]
    fn insert_mengganti_dan_mengembalikan_lama() {
        let store = TrustStore::new();
        let mut p = peer("lama");
        store.insert(p.clone());
        p.name = "baru".into();
        assert_eq!(store.insert(p.clone()).unwrap().name, "lama");
        assert_eq!(store.get(&p.id).unwrap().name, "baru");
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn snapshot_terisolasi() {
        let store = TrustStore::new();
        let p = peer("a");
        store.insert(p.clone());
        let snap = store.snapshot();
        store.remove(&p.id);
        store.insert(peer("b"));
        assert_eq!(snap.len(), 1);
        assert!(snap.contains_key(&p.id));
        assert!(!store.contains(&p.id));
    }

    #[test]
    fn update_tidak_bisa_ganti_cert_atau_id() {
        let store = TrustStore::new();
        let p = peer("a");
        store.insert(p.clone());
        store
            .update(&p.id, |x| {
                x.name = "z".into();
                x.pending = true;
                x.perms.broadcast = true;
            })
            .unwrap();
        let cur = store.get(&p.id).unwrap();
        assert_eq!(cur.name, "z");
        assert!(cur.pending && cur.perms.broadcast);

        let e = store.update(&p.id, |x| x.cert = cert()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let e = store
            .update(&p.id, |x| {
                x.id = [1; 32];
                x.name = "y".into();
            })
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(store.get(&p.id).unwrap(), cur);
        assert_eq!(store.len(), 1);
        let e = store.update(&[9; 32], |_| {}).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn trusted_cert_pin_persis_termasuk_pending() {
        let store = TrustStore::new();
        let mut p = peer("a");
        p.pending = true;
        store.insert(p.clone());
        let der = p.cert.as_ref().to_vec();
        assert_eq!(store.trusted_cert(&der), Some(p.id));
        for i in 0..der.len() {
            let mut d = der.clone();
            d[i] ^= 1;
            assert_eq!(store.trusted_cert(&d), None);
        }
        assert_eq!(store.trusted_cert(&der[..der.len() - 1]), None);
        let mut longer = der.clone();
        longer.push(0);
        assert_eq!(store.trusted_cert(&longer), None);
        assert_eq!(store.trusted_cert(&[]), None);
        assert_eq!(store.trusted_cert(&cert()), None);
    }

    #[test]
    fn kunci_teracuni_dipulihkan() {
        let store = TrustStore::new();
        let s2 = store.clone();
        let _ = thread::spawn(move || {
            let _g = s2.inner.write().unwrap();
            panic!("racun");
        })
        .join();
        assert!(store.inner.is_poisoned());
        let p = peer("a");
        store.insert(p.clone());
        assert!(store.contains(&p.id));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn akses_serentak() {
        let store = TrustStore::new();
        let peers: Vec<_> = (0..4).map(|i| peer(&format!("p{i}"))).collect();
        let mut handles = Vec::new();
        for _ in 0..3 {
            let s = store.clone();
            let ps = peers.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..300 {
                    let snap = s.snapshot();
                    for p in &ps {
                        // Readers always see a complete entry with the correct pin.
                        if let Some(e) = snap.get(&p.id) {
                            assert_eq!(e.cert, p.cert);
                        }
                        if let Some(id) = s.trusted_cert(p.cert.as_ref()) {
                            assert_eq!(id, p.id);
                        }
                    }
                }
            }));
        }
        let w = store.clone();
        let ps = peers.clone();
        handles.push(thread::spawn(move || {
            for round in 0..300 {
                for p in &ps {
                    if round % 2 == 0 {
                        w.insert(p.clone());
                    } else {
                        w.remove(&p.id);
                    }
                }
                let _ = w.update(&ps[0].id, |x| x.pending = !x.pending);
            }
        }));
        for h in handles {
            h.join().unwrap();
        }
        assert!(store.len() <= 4);
    }
}
