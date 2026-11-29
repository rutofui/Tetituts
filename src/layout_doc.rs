//! Dokumen tata letak v2 (K-6). Tipe ditulis WS-00 (S5); isi `to_geometry`
//! ditulis WS-13 (G-1). Modul murni (tanpa fitur `net`).
//!
//! Pemilik berikutnya: WS-13 (`LayoutDoc::to_geometry`, konflik). Kontrak:
//! K-6 (bentuk JSON, fixture bersama `fixtures/layout/*.json`), D-11 (piksel
//! logis, satu fungsi geometri untuk pratinjau, validasi, dan router).
//!
//! Isi modul:
//! - [`hexid`]: helper serde id hex huruf kecil (DeviceId 64, OfferId 32
//!   karakter), dipakai juga `engine::api` (aturan serialisasi K-5).
//! - [`DeviceRef`], [`LayoutDoc`] (+ [`LayoutDevice`], [`LayoutMonitor`],
//!   [`UnplacedMonitor`]), [`Conflict`], [`RouteView`], [`MonitorRef`],
//!   [`SideName`].
//! - [`LayoutFixture`] (+ [`LayoutExpect`]): format fixture K-6 bersama WS-13
//!   dan WS-51.
//!
//! Tafsiran yang dipilih (K-6 tidak merinci): `Conflict` adalah enum bertanda
//! `type` dengan varian awal `overlap`, `monitor_unplaced`, `device_unplaced`,
//! `invalid_rect`; WS-13 boleh menambah varian di akhir. `RouteView.from/to`
//! berbentuk larik `[device, id]` persis fixture K-6, jadi pratinjau engine dan
//! `expect.routes` fixture memakai tipe yang sama.
#![allow(dead_code)]

use crate::layout::{Geometry, Side};
use crate::proto::{DeviceId, MonitorInfo};
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------- helper hex

/// Helper serde id hex huruf kecil, tanpa dependensi baru. Penerima menolak
/// huruf besar dan panjang yang salah.
pub mod hexid {
    use super::*;

    pub fn encode(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            out.push(DIGITS[(b >> 4) as usize] as char);
            out.push(DIGITS[(b & 0xf) as usize] as char);
        }
        out
    }

    fn nibble(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        }
    }

    /// `N` byte dari `2N` digit hex huruf kecil.
    pub fn decode<const N: usize>(s: &str) -> Result<[u8; N], String> {
        let raw = s.as_bytes();
        if raw.len() != N * 2 {
            return Err(format!(
                "id harus {} karakter hex, dapat {}",
                N * 2,
                raw.len()
            ));
        }
        let mut out = [0u8; N];
        for (i, byte) in out.iter_mut().enumerate() {
            match (nibble(raw[2 * i]), nibble(raw[2 * i + 1])) {
                (Some(h), Some(l)) => *byte = (h << 4) | l,
                _ => return Err("id harus hex huruf kecil".to_string()),
            }
        }
        Ok(out)
    }

    fn de_one<'de, D: Deserializer<'de>, const N: usize>(d: D) -> Result<[u8; N], D::Error> {
        let s = String::deserialize(d)?;
        decode::<N>(&s).map_err(de::Error::custom)
    }

    macro_rules! id_module {
        ($name:ident, $n:expr) => {
            pub mod $name {
                use super::*;
                pub fn serialize<S: Serializer>(v: &[u8; $n], s: S) -> Result<S::Ok, S::Error> {
                    s.serialize_str(&encode(v))
                }
                pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; $n], D::Error> {
                    de_one::<D, $n>(d)
                }
            }
        };
    }
    id_module!(id32, 32);
    id_module!(id16, 16);

    /// `Option<DeviceId>` (null bila kosong).
    pub mod id32_opt {
        use super::*;
        pub fn serialize<S: Serializer>(v: &Option<[u8; 32]>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(id) => s.serialize_some(&encode(id)),
                None => s.serialize_none(),
            }
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
            match Option::<String>::deserialize(d)? {
                Some(s) => decode::<32>(&s).map(Some).map_err(de::Error::custom),
                None => Ok(None),
            }
        }
    }

    /// `Vec<DeviceId>`.
    pub mod id32_vec {
        use super::*;
        pub fn serialize<S: Serializer>(v: &[[u8; 32]], s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(v.iter().map(|id| encode(id)))
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<[u8; 32]>, D::Error> {
            Vec::<String>::deserialize(d)?
                .iter()
                .map(|s| decode::<32>(s).map_err(de::Error::custom))
                .collect()
        }
    }

    /// `BTreeSet<DeviceId>` sebagai larik berurutan.
    pub mod id32_set {
        use super::*;
        pub fn serialize<S: Serializer>(v: &BTreeSet<[u8; 32]>, s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(v.iter().map(|id| encode(id)))
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<BTreeSet<[u8; 32]>, D::Error> {
            Vec::<String>::deserialize(d)?
                .iter()
                .map(|s| decode::<32>(s).map_err(de::Error::custom))
                .collect()
        }
    }

    /// `BTreeMap<DeviceId, V>` dengan kunci hex.
    pub mod id32_map {
        use super::*;
        pub fn serialize<S: Serializer, V: Serialize>(
            v: &BTreeMap<[u8; 32], V>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            s.collect_map(v.iter().map(|(k, val)| (encode(k), val)))
        }
        pub fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
            d: D,
        ) -> Result<BTreeMap<[u8; 32], V>, D::Error> {
            BTreeMap::<String, V>::deserialize(d)?
                .into_iter()
                .map(|(k, val)| {
                    decode::<32>(&k)
                        .map(|id| (id, val))
                        .map_err(de::Error::custom)
                })
                .collect()
        }
    }
}

// ---------------------------------------------------------------- DeviceRef

/// `"self"` atau 64 hex huruf kecil.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DeviceRef {
    SelfDevice,
    Peer(DeviceId),
}

impl DeviceRef {
    /// `DeviceId` sebenarnya; `SelfDevice` diganti `self_id`.
    pub fn resolve(self, self_id: DeviceId) -> DeviceId {
        match self {
            DeviceRef::SelfDevice => self_id,
            DeviceRef::Peer(id) => id,
        }
    }
}

impl Serialize for DeviceRef {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            DeviceRef::SelfDevice => s.serialize_str("self"),
            DeviceRef::Peer(id) => s.serialize_str(&hexid::encode(id)),
        }
    }
}

impl<'de> Deserialize<'de> for DeviceRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == "self" {
            return Ok(DeviceRef::SelfDevice);
        }
        hexid::decode::<32>(&s)
            .map(DeviceRef::Peer)
            .map_err(de::Error::custom)
    }
}

// ---------------------------------------------------------------- dokumen

/// Penanda `version` dokumen: selalu 2; angka lain ditolak saat membaca.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutVersion;

impl LayoutVersion {
    pub const CURRENT: u32 = 2;
}

impl Serialize for LayoutVersion {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(Self::CURRENT)
    }
}

impl<'de> Deserialize<'de> for LayoutVersion {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = u32::deserialize(d)?;
        if v == Self::CURRENT {
            Ok(LayoutVersion)
        } else {
            Err(de::Error::custom(format!(
                "version tata letak {v} tidak didukung (hanya {})",
                Self::CURRENT
            )))
        }
    }
}

/// Persegi relatif terhadap offset perangkat, piksel logis (D-11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutMonitor {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutDevice {
    pub device: DeviceRef,
    pub x: i32,
    pub y: i32,
    pub monitors: Vec<LayoutMonitor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnplacedMonitor {
    pub device: DeviceRef,
    pub id: String,
}

/// `layout.json` v2 (K-6). Persegi global monitor = offset perangkat + persegi
/// relatif.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutDoc {
    pub version: LayoutVersion,
    pub devices: Vec<LayoutDevice>,
    #[serde(default, with = "hexid::id32_vec")]
    pub unplaced: Vec<DeviceId>,
    #[serde(default)]
    pub unplaced_monitors: Vec<UnplacedMonitor>,
}

impl LayoutDoc {
    /// Dokumen kosong (tanpa perangkat).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Bangun geometri dari dokumen, menggabungkan monitor yang terdeteksi dan
    /// perangkat yang daring; kembalikan juga konflik.
    ///
    /// KERANGKA: badan diisi WS-13 (G-1). Untuk sekarang mengembalikan geometri
    /// kosong tanpa konflik (aman, tidak panik).
    pub fn to_geometry(
        &self,
        self_id: DeviceId,
        online: &BTreeSet<DeviceId>,
        detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
    ) -> (Geometry, Vec<Conflict>) {
        let _ = (self_id, online, detected);
        let geometry = Geometry::new(Vec::new()).expect("geometri kosong selalu sah");
        (geometry, Vec::new())
    }
}

// ---------------------------------------------------------------- tampilan rute dan konflik

/// `[device, id]` (larik dua elemen di JSON, K-6).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorRef(pub DeviceRef, pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideName {
    Left,
    Right,
    Top,
    Bottom,
}

impl From<Side> for SideName {
    fn from(s: Side) -> Self {
        match s {
            Side::Left => SideName::Left,
            Side::Right => SideName::Right,
            Side::Top => SideName::Top,
            Side::Bottom => SideName::Bottom,
        }
    }
}

/// Satu rute berarah. `start`/`end`: interval `[start, end)` sepanjang tepi,
/// koordinat logis global (selaras `layout::Segment`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteView {
    pub from: MonitorRef,
    pub to: MonitorRef,
    pub side: SideName,
    pub start: i64,
    pub end: i64,
}

/// Konflik tata letak (K-6). Varian baru hanya ditambahkan di akhir.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Conflict {
    /// Dua monitor tumpang tindih.
    Overlap { a: MonitorRef, b: MonitorRef },
    /// Monitor belum/tidak dapat ditempatkan (rutenya tidak aktif).
    MonitorUnplaced { monitor: MonitorRef },
    /// Perangkat belum ditempatkan.
    DeviceUnplaced { device: DeviceRef },
    /// Persegi tidak sah (lebar/tinggi nol, melimpah).
    InvalidRect { monitor: MonitorRef },
}

// ---------------------------------------------------------------- fixture K-6

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutExpect {
    pub routes: Vec<RouteView>,
    pub conflicts: Vec<Conflict>,
}

/// Fixture bersama `fixtures/layout/*.json` (dibaca tes Rust WS-13 dan tes JS
/// WS-51). `detected` berkunci hex id perangkat (termasuk perangkat sendiri).
/// Urutan `expect.routes` tidak bermakna: pembanding mengurutkan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutFixture {
    pub name: String,
    #[serde(with = "hexid::id32")]
    pub self_id: DeviceId,
    pub doc: LayoutDoc,
    #[serde(with = "hexid::id32_map")]
    pub detected: BTreeMap<DeviceId, Vec<MonitorInfo>>,
    #[serde(with = "hexid::id32_set")]
    pub online: BTreeSet<DeviceId>,
    pub expect: LayoutExpect,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const PEER: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn sample() -> String {
        format!(
            r#"{{ "version": 2,
  "devices": [
    {{ "device": "self", "x": 0, "y": 0,
       "monitors": [ {{ "id": "A", "x": 0, "y": 0, "w": 1728, "h": 1117 }} ] }},
    {{ "device": "{PEER}", "x": 1728, "y": 0,
       "monitors": [ {{ "id": "B", "x": 0, "y": 0, "w": 1920, "h": 1080 }} ] }}
  ],
  "unplaced": [ "{PEER}" ],
  "unplaced_monitors": [ {{ "device": "self", "id": "C" }} ] }}"#
        )
    }

    #[test]
    fn parses_k6_example() {
        let doc: LayoutDoc = serde_json::from_str(&sample()).unwrap();
        assert_eq!(doc.devices.len(), 2);
        assert_eq!(doc.devices[0].device, DeviceRef::SelfDevice);
        assert_eq!(doc.devices[1].device, DeviceRef::Peer([0x22; 32]));
        assert_eq!(doc.devices[1].x, 1728);
        assert_eq!(doc.unplaced, vec![[0x22; 32]]);
        assert_eq!(doc.unplaced_monitors[0].id, "C");
    }

    #[test]
    fn serialize_round_trip_and_shape() {
        let doc: LayoutDoc = serde_json::from_str(&sample()).unwrap();
        let v = serde_json::to_value(&doc).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["devices"][0]["device"], "self");
        assert_eq!(v["devices"][1]["device"], PEER);
        assert_eq!(v["unplaced"][0], PEER);
        let back: LayoutDoc = serde_json::from_value(v).unwrap();
        assert_eq!(back, doc);
    }

    #[test]
    fn rejects_other_versions() {
        for v in [0, 1, 3, 99] {
            let json = format!(r#"{{ "version": {v}, "devices": [] }}"#);
            let err = serde_json::from_str::<LayoutDoc>(&json).unwrap_err();
            assert!(err.to_string().contains("version"), "{err}");
        }
        // v1 lama (`topology`) bukan dokumen v2.
        assert!(serde_json::from_str::<LayoutDoc>(r#"{"topology":[],"x":0,"y":0}"#).is_err());
        assert!(serde_json::from_str::<LayoutDoc>(r#"{"devices":[]}"#).is_err());
    }

    #[test]
    fn rejects_bad_ids() {
        let upper = PEER.replace('2', "A");
        for bad in [upper.as_str(), "abcd", "SELF", &PEER[..63]] {
            let json = format!(r#"{{ "version": 2, "devices": [], "unplaced": ["{bad}"] }}"#);
            assert!(serde_json::from_str::<LayoutDoc>(&json).is_err(), "{bad}");
        }
    }

    #[test]
    fn missing_optional_lists_default_to_empty() {
        let doc: LayoutDoc = serde_json::from_str(r#"{ "version": 2, "devices": [] }"#).unwrap();
        assert_eq!(doc, LayoutDoc::empty());
    }

    #[test]
    fn to_geometry_skeleton_is_safe() {
        let doc = LayoutDoc::empty();
        let (g, conflicts) = doc.to_geometry([1; 32], &BTreeSet::new(), &BTreeMap::new());
        assert!(g.routes().is_empty());
        assert!(conflicts.is_empty());
    }

    #[test]
    fn conflict_and_route_shapes() {
        let route = RouteView {
            from: MonitorRef(DeviceRef::SelfDevice, "A".into()),
            to: MonitorRef(DeviceRef::Peer([0x22; 32]), "B".into()),
            side: SideName::Right,
            start: 0,
            end: 1080,
        };
        let v = serde_json::to_value(&route).unwrap();
        assert_eq!(v["from"][0], "self");
        assert_eq!(v["from"][1], "A");
        assert_eq!(v["side"], "right");
        let c = Conflict::MonitorUnplaced {
            monitor: route.from.clone(),
        };
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["type"], "monitor_unplaced");
        assert_eq!(serde_json::from_value::<Conflict>(v).unwrap(), c);
    }

    #[test]
    fn hex_helpers_are_strict() {
        assert_eq!(hexid::encode(&[0x0a, 0xff]), "0aff");
        assert_eq!(hexid::decode::<2>("0aff"), Ok([0x0a, 0xff]));
        assert!(hexid::decode::<2>("0AFF").is_err());
        assert!(hexid::decode::<2>("0af").is_err());
        assert!(hexid::decode::<2>("0agf").is_err());
    }

    #[test]
    fn all_shared_fixtures_parse() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout");
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).expect("fixtures/layout ada") {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let fx: LayoutFixture =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(!fx.name.is_empty());
            // bolak-balik stabil
            let back: LayoutFixture =
                serde_json::from_str(&serde_json::to_string(&fx).unwrap()).unwrap();
            assert_eq!(back, fx, "{}", path.display());
            count += 1;
        }
        assert!(count >= 1, "minimal satu fixture K-6");
    }
}
