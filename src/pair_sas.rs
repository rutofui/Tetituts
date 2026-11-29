//! KERANGKA pairing kode 6 digit (ALPN `pair/1`, K-2 `PairMsg`, D-08).
//! Tipe pesan dan codec berbatas ditulis WS-00; protokol (commit-reveal, rumus
//! SAS, jendela, kuota percobaan) diisi WS-11 (G-1).
//!
//! Catatan kontrak (K-2, "Pairing"): pesan di `pair/1` datang SEBELUM
//! autentikasi aplikasi, jadi decoder wajib berbatas: total <=
//! [`MAX_PAIR_MSG_BYTES`] (512), `name` <= 63 byte (dicek sebelum `String`
//! dialokasikan, lewat `proto::bounded`), byte sisa ditolak, varian tak dikenal
//! ditolak. Urutan varian = format kawat. Galat selalu `InvalidData`.
#![allow(dead_code)]

use std::io;

use serde::{Deserialize, Serialize};

use crate::proto::{self, bounded, MAX_NAME_BYTES, MAX_PAIR_MSG_BYTES};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairAbortReason {
    Mismatch,
    Timeout,
    UserRejected,
    Busy,
    VersionMismatch,
    Protocol,
}

/// Pesan pairing (ALPN `pair/1`). Rumus dan urutan pesan: D-08 (WS-11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairMsg {
    Commit {
        version: u16,
        /// <= [`MAX_NAME_BYTES`].
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        commit: [u8; 32],
    },
    Nonce {
        version: u16,
        /// <= [`MAX_NAME_BYTES`].
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        nonce: [u8; 32],
    },
    Reveal {
        nonce: [u8; 32],
    },
    Confirm,
    ConfirmAck,
    Abort {
        why: PairAbortReason,
    },
}

/// Encode postcard. Galat bila hasil > [`MAX_PAIR_MSG_BYTES`] atau `name` > 63 byte
/// (pesan yang decoder lawan pasti tolak tidak boleh dikirim).
pub fn encode_pair(msg: &PairMsg) -> io::Result<Vec<u8>> {
    if let PairMsg::Commit { name, .. } | PairMsg::Nonce { name, .. } = msg {
        if name.len() > MAX_NAME_BYTES {
            return Err(proto::invalid("pair name exceeds 63 bytes"));
        }
    }
    let bytes = postcard::to_stdvec(msg).expect("PairMsg serialization is infallible");
    if bytes.len() > MAX_PAIR_MSG_BYTES {
        return Err(proto::invalid("pair message exceeds MAX_PAIR_MSG_BYTES"));
    }
    Ok(bytes)
}

/// Menolak: > [`MAX_PAIR_MSG_BYTES`] (sebelum decode), byte sisa, varian tak
/// dikenal, `name` > 63 byte, data terpotong.
pub fn decode_pair(bytes: &[u8]) -> io::Result<PairMsg> {
    proto::decode_limited(bytes, MAX_PAIR_MSG_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<PairMsg> {
        vec![
            PairMsg::Commit {
                version: 2,
                name: "laptop".into(),
                commit: [7; 32],
            },
            PairMsg::Nonce {
                version: 2,
                name: "x".repeat(63),
                nonce: [9; 32],
            },
            PairMsg::Reveal { nonce: [1; 32] },
            PairMsg::Confirm,
            PairMsg::ConfirmAck,
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            PairMsg::Abort {
                why: PairAbortReason::Timeout,
            },
            PairMsg::Abort {
                why: PairAbortReason::UserRejected,
            },
            PairMsg::Abort {
                why: PairAbortReason::Busy,
            },
            PairMsg::Abort {
                why: PairAbortReason::VersionMismatch,
            },
            PairMsg::Abort {
                why: PairAbortReason::Protocol,
            },
        ]
    }

    #[test]
    fn roundtrip_all() {
        for m in all() {
            let b = encode_pair(&m).unwrap();
            assert!(b.len() <= MAX_PAIR_MSG_BYTES);
            assert_eq!(decode_pair(&b).unwrap(), m);
        }
    }

    #[test]
    fn every_truncation_rejected() {
        for m in all() {
            let b = encode_pair(&m).unwrap();
            for n in 0..b.len() {
                assert!(decode_pair(&b[..n]).is_err(), "{m:?} prefix {n}");
            }
        }
    }

    #[test]
    fn trailing_bytes_rejected() {
        for m in all() {
            let mut b = encode_pair(&m).unwrap();
            b.push(0);
            assert!(decode_pair(&b).is_err());
        }
    }

    #[test]
    fn over_512_rejected() {
        let mut b = encode_pair(&PairMsg::Confirm).unwrap();
        b.resize(MAX_PAIR_MSG_BYTES + 1, 0);
        assert!(decode_pair(&b).is_err());
        // tepat 512 byte tapi bukan pesan valid: tetap ditolak (sisa byte)
        b.truncate(MAX_PAIR_MSG_BYTES);
        assert!(decode_pair(&b).is_err());
        assert!(decode_pair(&vec![0u8; 100_000]).is_err());
    }

    #[test]
    fn name_64_rejected() {
        let m = PairMsg::Commit {
            version: 2,
            name: "a".repeat(64),
            commit: [0; 32],
        };
        assert!(encode_pair(&m).is_err());
        // bytes mentah (encode tanpa pemeriksaan)
        let raw = postcard::to_stdvec(&m).unwrap();
        assert!(decode_pair(&raw).is_err());
        let ok = PairMsg::Commit {
            version: 2,
            name: "a".repeat(63),
            commit: [0; 32],
        };
        assert_eq!(decode_pair(&encode_pair(&ok).unwrap()).unwrap(), ok);
    }

    #[test]
    fn huge_fake_name_len_rejected() {
        // varian Commit (0), version 2, panjang name u32::MAX, lalu sedikit byte
        let mut b = vec![0u8, 2];
        b.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
        b.extend_from_slice(&[b'a'; 100]);
        assert!(decode_pair(&b).is_err());
    }

    #[test]
    fn unknown_variant_rejected() {
        assert!(decode_pair(&[6]).is_err());
        assert!(decode_pair(&[200]).is_err());
        assert!(decode_pair(&[]).is_err());
    }
}
