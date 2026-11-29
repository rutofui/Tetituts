//! Argumen id hex untuk perintah K-5 (review WS-02 n-1).
//!
//! `peer` = `DeviceId` (64 karakter hex huruf kecil), `offer` = `OfferId` (32 karakter).
//! Diurai dengan `tetituts::layout_doc::hexid::decode`, aturan yang sama dengan
//! `BroadcastMember.peer` (`hexid::id32`), sehingga id rusak ditolak di batas IPC
//! (bukan `belum_tersedia`) dan skema `peer`/`offer` seragam di semua perintah.

use serde::{de, Deserialize, Deserializer};
use tetituts::layout_doc::hexid;
use tetituts::proto::{DeviceId, OfferId};

/// Id hex `N` byte dari argumen JSON string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HexId<const N: usize>(pub [u8; N]);

/// Argumen `peer` (K-5).
pub type PeerArg = HexId<32>;
/// Argumen `offer` (K-5).
pub type OfferArg = HexId<16>;

impl<'de, const N: usize> Deserialize<'de> for HexId<N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        hexid::decode::<N>(&s).map(HexId).map_err(de::Error::custom)
    }
}

impl PeerArg {
    #[allow(dead_code)]
    pub fn device_id(self) -> DeviceId {
        self.0
    }
}

impl OfferArg {
    #[allow(dead_code)]
    pub fn offer_id(self) -> OfferId {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_lowercase_hex_of_exact_length() {
        let p: PeerArg = serde_json::from_value(json!("ab".repeat(32))).unwrap();
        assert_eq!(p.device_id(), [0xab; 32]);
        let o: OfferArg = serde_json::from_value(json!("0f".repeat(16))).unwrap();
        assert_eq!(o.offer_id(), [0x0f; 16]);
    }

    #[test]
    fn rejects_bad_ids() {
        for bad in [
            json!("aa"),
            json!("AB".repeat(32)),
            json!("zz".repeat(32)),
            json!("ab".repeat(33)),
            json!(""),
            json!(7),
            json!(null),
        ] {
            assert!(
                serde_json::from_value::<PeerArg>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        assert!(serde_json::from_value::<OfferArg>(json!("ab".repeat(32))).is_err());
    }
}
