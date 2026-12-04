//! Dokumen tata letak v2. Tipe ditulis WS-00 (S5); `to_geometry` dan
//! `route_views` ditulis WS-13. Modul murni (tanpa fitur `net`).
//!
//! Kontrak: K-6 (bentuk JSON, fixture bersama `fixtures/layout/*.json`), D-11
//! (piksel logis, satu fungsi geometri untuk pratinjau, validasi, dan router).
//!
//! Isi modul:
//! - [`hexid`]: helper serde id hex huruf kecil (DeviceId 64, OfferId 32
//!   karakter), dipakai juga `engine::api` (aturan serialisasi K-5).
//! - [`DeviceRef`], [`LayoutDoc`] (+ [`LayoutDevice`], [`LayoutMonitor`],
//!   [`UnplacedMonitor`]), [`Conflict`], [`RouteView`], [`MonitorRef`],
//!   [`SideName`].
//! - [`LayoutFixture`] (+ [`LayoutExpect`]): format fixture bersama WS-13
//!   dan WS-51.
//!
//! Tafsiran yang dipilih (K-6 tidak merinci): `Conflict` adalah enum bertanda
//! `type` dengan varian awal `overlap`, `monitor_unplaced`, `device_unplaced`,
//! `invalid_rect`; WS-13 menambah di akhir `monitor_resized`,
//! `duplicate_device`, `duplicate_monitor`. `RouteView.from/to`
//! berbentuk larik `[device, id]` persis fixture, jadi pratinjau engine dan
//! `expect.routes` fixture memakai tipe yang sama.

use crate::layout::{Availability, Geometry, LayoutError, Monitor, MonitorId, Rect, Side};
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
                "The ID requires {} hexadecimal characters (received {}).",
                N * 2,
                raw.len()
            ));
        }
        let mut out = [0u8; N];
        for (i, byte) in out.iter_mut().enumerate() {
            match (nibble(raw[2 * i]), nibble(raw[2 * i + 1])) {
                (Some(h), Some(l)) => *byte = (h << 4) | l,
                _ => return Err("The ID must use lowercase hexadecimal characters.".to_string()),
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
                "Layout version {v} is unsupported (supported version: {}).",
                Self::CURRENT
            )))
        }
    }
}

/// Persegi relatif terhadap offset perangkat, piksel logis.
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

/// Metadata sinkronisasi tata letak (aditif pada `LayoutDoc` v2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutSyncMeta {
    pub revision: u64,
    pub updated_at_ms: u64,
    #[serde(with = "hexid::id32")]
    pub origin: DeviceId,
    #[serde(default)]
    pub auto: bool,
}

/// `layout.json` v2. Persegi global monitor = offset perangkat + persegi
/// relatif.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutDoc {
    pub version: LayoutVersion,
    pub devices: Vec<LayoutDevice>,
    #[serde(default, with = "hexid::id32_vec")]
    pub unplaced: Vec<DeviceId>,
    #[serde(default)]
    pub unplaced_monitors: Vec<UnplacedMonitor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<LayoutSyncMeta>,
}

impl LayoutDoc {
    /// Dokumen kosong (tanpa perangkat).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Bangun geometri dari dokumen, menggabungkan monitor yang terdeteksi dan
    /// perangkat yang daring; kembalikan juga konflik. Tidak pernah panik dan
    /// tidak mengubah dokumen: monitor penyebab masalah dikeluarkan dari
    /// penempatan (tetap ada di `Geometry::monitors()` dengan `rect: None`)
    /// dan dilaporkan; sisanya tetap menjadi geometri.
    ///
    /// Aturan (desain WS-13 bagian A):
    /// - `MonitorId.device` = id hex (64 huruf kecil) dari perangkat, termasuk
    ///   perangkat sendiri (`self` di-resolve ke `self_id`); `monitor` = id
    ///   monitor dokumen.
    /// - Persegi global = offset perangkat + persegi relatif dokumen. Bila
    ///   perangkat daring dan monitornya terdeteksi, lebar/tinggi diambil dari
    ///   `detected` (beda dari dokumen -> `MonitorResized`); posisi tetap dari
    ///   dokumen.
    /// - Perangkat sendiri selalu dianggap daring (ia tidak perlu ada di
    ///   `online`). Perangkat lain daring hanya bila ada di `online`.
    /// - PILIHAN: perangkat daring yang TIDAK punya entri `detected` sama sekali
    ///   memakai dokumen sebagai sumber kebenaran: monitor dokumennya daring
    ///   dengan ukuran dokumen, tanpa konflik ukuran. Bila entri `detected`
    ///   ada, monitor dokumen yang tidak ada di dalamnya luring.
    /// - Perangkat luring: posisi dokumen tetap, semua monitornya luring (tanpa
    ///   rute); `detected` untuk perangkat luring diabaikan.
    /// - Monitor terdeteksi yang tidak ada di dokumen (maupun di
    ///   `unplaced_monitors`) mengikuti susunan OS kelompoknya: translasi
    ///   kelompok = (posisi dokumen - posisi OS) dari monitor dokumen pertama
    ///   yang juga terdeteksi, atau offset perangkat bila tidak ada. Bila
    ///   bertabrakan -> `rect: None` + `MonitorUnplaced`.
    /// - Monitor dokumen yang bertabrakan dengan yang sudah diterima lebih dulu
    ///   -> `Overlap { a: yang lebih dulu, b: penyebab }`, penyebab `rect: None`.
    ///   Monitor cermin (perangkat sama, persegi sama persis) bukan tabrakan
    ///   (aturan `Geometry::new`).
    /// - Id monitor kosong atau lebar/tinggi nol -> `InvalidRect`; id monitor
    ///   ganda dalam satu perangkat -> `DuplicateMonitor` (yang kedua dibuang);
    ///   entri perangkat ganda (mis. `self` dan id sendiri) ->
    ///   `DuplicateDevice` (entri kedua dibuang).
    /// - Entri `unplaced_monitors` selalu dilaporkan `MonitorUnplaced` dan tetap
    ///   tanpa persegi (penempatan ulang hanya lewat penyuntingan dokumen).
    /// - Perangkat di `online`, `detected`, atau `unplaced` yang tidak ada di
    ///   `devices` -> `DeviceUnplaced` (urut id).
    ///
    /// Urutan konflik: per perangkat dokumen (urutan dokumen), lalu
    /// `unplaced_monitors`, monitor baru terdeteksi, dan terakhir
    /// `DeviceUnplaced`.
    pub fn to_geometry(
        &self,
        self_id: DeviceId,
        online: &BTreeSet<DeviceId>,
        detected: &BTreeMap<DeviceId, Vec<MonitorInfo>>,
    ) -> (Geometry, Vec<Conflict>) {
        let mut st = Build::new(self_id);
        let is_up = |dev: DeviceId| dev == self_id || online.contains(&dev);

        // Tahap 1: monitor dokumen.
        let mut groups: Vec<Group> = Vec::new();
        for ld in &self.devices {
            let dev = ld.device.resolve(self_id);
            if !st.devices.insert(dev) {
                st.conflicts.push(Conflict::DuplicateDevice {
                    device: st.dref(dev),
                });
                continue;
            }
            let up = is_up(dev);
            let det = if up { detected.get(&dev) } else { None };
            let mut translation: Option<(i64, i64)> = None;
            for lm in &ld.monitors {
                if lm.id.is_empty() {
                    st.conflicts.push(Conflict::InvalidRect {
                        monitor: st.mref(dev, &lm.id),
                    });
                    continue;
                }
                if !st.known.insert((dev, lm.id.clone())) {
                    st.conflicts.push(Conflict::DuplicateMonitor {
                        monitor: st.mref(dev, &lm.id),
                    });
                    continue;
                }
                let seen = det.and_then(|l| l.iter().find(|m| m.id == lm.id));
                let (w, h) = seen.map_or((lm.w, lm.h), |m| (m.w, m.h));
                if seen.is_some() && (w, h) != (lm.w, lm.h) {
                    st.conflicts.push(Conflict::MonitorResized {
                        monitor: st.mref(dev, &lm.id),
                        was: [lm.w, lm.h],
                        now: [w, h],
                    });
                }
                let availability = match (det, seen) {
                    (None, _) if up => Availability::Online,
                    (Some(_), Some(_)) => Availability::Online,
                    _ => Availability::Offline,
                };
                let rect = Rect {
                    x: i64::from(ld.x) + i64::from(lm.x),
                    y: i64::from(ld.y) + i64::from(lm.y),
                    width: i64::from(w),
                    height: i64::from(h),
                };
                if let (Some(m), true, None) = (seen, w > 0 && h > 0, translation) {
                    translation = Some((rect.x - i64::from(m.x), rect.y - i64::from(m.y)));
                }
                st.place(dev, &lm.id, rect, availability, Reject::Document);
            }
            groups.push(Group {
                dev,
                fallback: (i64::from(ld.x), i64::from(ld.y)),
                translation,
                det,
            });
        }

        // Tahap 2: monitor yang sudah ditandai belum ditempatkan oleh dokumen.
        for um in &self.unplaced_monitors {
            let dev = um.device.resolve(self_id);
            if um.id.is_empty() || !st.known.insert((dev, um.id.clone())) {
                continue; // sudah ditempatkan atau ganda: tempat dokumen menang
            }
            let seen = is_up(dev)
                && detected
                    .get(&dev)
                    .is_some_and(|l| l.iter().any(|m| m.id == um.id));
            st.conflicts.push(Conflict::MonitorUnplaced {
                monitor: st.mref(dev, &um.id),
            });
            st.monitors.push(Monitor {
                id: MonitorId {
                    device: hexid::encode(&dev),
                    monitor: um.id.clone(),
                },
                rect: None,
                availability: if seen {
                    Availability::Online
                } else {
                    Availability::Offline
                },
            });
        }

        // Tahap 3: monitor baru terdeteksi pada perangkat dokumen yang daring.
        for g in &groups {
            let Some(det) = g.det else { continue };
            let (tx, ty) = g.translation.unwrap_or(g.fallback);
            for m in det {
                if m.id.is_empty() || !st.known.insert((g.dev, m.id.clone())) {
                    continue;
                }
                let rect = Rect {
                    x: tx + i64::from(m.x),
                    y: ty + i64::from(m.y),
                    width: i64::from(m.w),
                    height: i64::from(m.h),
                };
                st.place(g.dev, &m.id, rect, Availability::Online, Reject::Detected);
            }
        }

        // Tahap 4: perangkat yang belum ditempatkan.
        let candidates: BTreeSet<DeviceId> = online
            .iter()
            .chain(detected.keys())
            .chain(self.unplaced.iter())
            .copied()
            .collect();
        for dev in candidates {
            if !st.devices.contains(&dev) {
                st.conflicts.push(Conflict::DeviceUnplaced {
                    device: st.dref(dev),
                });
            }
        }

        st.finish()
    }
}

/// Alasan penolakan penempatan: menentukan jenis konflik tabrakan.
#[derive(Clone, Copy)]
enum Reject {
    /// Monitor milik dokumen: `Overlap`.
    Document,
    /// Monitor baru terdeteksi: `MonitorUnplaced`.
    Detected,
}

struct Group<'a> {
    dev: DeviceId,
    fallback: (i64, i64),
    translation: Option<(i64, i64)>,
    det: Option<&'a Vec<MonitorInfo>>,
}

struct Build {
    self_id: DeviceId,
    devices: BTreeSet<DeviceId>,
    known: BTreeSet<(DeviceId, String)>,
    monitors: Vec<Monitor>,
    /// Persegi yang sudah diterima, dengan perangkat dan acuannya.
    accepted: Vec<(DeviceId, MonitorRef, Rect)>,
    conflicts: Vec<Conflict>,
}

impl Build {
    fn new(self_id: DeviceId) -> Self {
        Build {
            self_id,
            devices: BTreeSet::new(),
            known: BTreeSet::new(),
            monitors: Vec::new(),
            accepted: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    fn dref(&self, dev: DeviceId) -> DeviceRef {
        if dev == self.self_id {
            DeviceRef::SelfDevice
        } else {
            DeviceRef::Peer(dev)
        }
    }

    fn mref(&self, dev: DeviceId, id: &str) -> MonitorRef {
        MonitorRef(self.dref(dev), id.to_string())
    }

    /// Tambahkan satu monitor; bila persegi tidak sah atau bertabrakan, ia
    /// masuk tanpa persegi dan konflik dicatat.
    fn place(
        &mut self,
        dev: DeviceId,
        id: &str,
        rect: Rect,
        availability: Availability,
        reject: Reject,
    ) {
        let mref = self.mref(dev, id);
        let mut placed = None;
        if rect.width <= 0 || rect.height <= 0 {
            self.conflicts.push(Conflict::InvalidRect {
                monitor: mref.clone(),
            });
        } else if let Some((_, other, _)) = self
            .accepted
            .iter()
            .find(|(d, _, r)| !(*d == dev && *r == rect) && intersects(*r, rect))
        {
            self.conflicts.push(match reject {
                Reject::Document => Conflict::Overlap {
                    a: other.clone(),
                    b: mref.clone(),
                },
                Reject::Detected => Conflict::MonitorUnplaced {
                    monitor: mref.clone(),
                },
            });
        } else {
            self.accepted.push((dev, mref.clone(), rect));
            placed = Some(rect);
        }
        self.monitors.push(Monitor {
            id: MonitorId {
                device: hexid::encode(&dev),
                monitor: id.to_string(),
            },
            rect: placed,
            availability,
        });
    }

    fn finish(mut self) -> (Geometry, Vec<Conflict>) {
        // Pemeriksaan di atas meniru `Geometry::new`, jadi jalur galat tidak
        // seharusnya tercapai; tetap ditangani agar tidak pernah panik:
        // tiap putaran melepas satu persegi atau mengosongkan semuanya.
        loop {
            match Geometry::new(self.monitors.clone()) {
                Ok(g) => return (g, self.conflicts),
                Err(e) => {
                    let id = match e {
                        LayoutError::DuplicateMonitor(id)
                        | LayoutError::InvalidRectangle(id)
                        | LayoutError::Overlap(_, id) => id,
                    };
                    if let Some(m) = self
                        .monitors
                        .iter_mut()
                        .rev()
                        .find(|m| m.id == id && m.rect.is_some())
                    {
                        m.rect = None;
                        if let Ok(dev) = hexid::decode::<32>(&id.device) {
                            self.conflicts.push(Conflict::MonitorUnplaced {
                                monitor: self.mref(dev, &id.monitor),
                            });
                        }
                    } else {
                        self.monitors.clear();
                    }
                }
            }
        }
    }
}

/// Irisan berluas positif (batas kanan/bawah eksklusif; i64 tanpa luapan
/// karena masukan paling besar i32 + u32).
fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// Ubah rute geometri menjadi tampilan rute. Perangkat `self_id` menjadi
/// `DeviceRef::SelfDevice`. Urutan sama dengan `Geometry::routes()` (menurut
/// sumber, sisi, segmen, tujuan) sehingga deterministik. Rute yang id
/// perangkatnya bukan 64 hex (hanya mungkin pada geometri buatan tangan,
/// bukan keluaran `to_geometry`) dilewati.
pub fn route_views(geometry: &Geometry, self_id: DeviceId) -> Vec<RouteView> {
    let to_ref = |m: &MonitorId| -> Option<MonitorRef> {
        let dev = hexid::decode::<32>(&m.device).ok()?;
        let dref = if dev == self_id {
            DeviceRef::SelfDevice
        } else {
            DeviceRef::Peer(dev)
        };
        Some(MonitorRef(dref, m.monitor.clone()))
    };
    geometry
        .routes()
        .iter()
        .filter_map(|edge| {
            let segment = edge.segment();
            Some(RouteView {
                from: to_ref(edge.source())?,
                to: to_ref(edge.destination())?,
                side: edge.side().into(),
                start: segment.start,
                end: segment.end,
            })
        })
        .collect()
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

/// Konflik tata letak. Varian baru hanya ditambahkan di akhir.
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
    /// Ukuran terdeteksi berbeda dari dokumen (ukuran terdeteksi dipakai).
    MonitorResized {
        monitor: MonitorRef,
        was: [u32; 2],
        now: [u32; 2],
    },
    /// Entri perangkat ganda di dokumen (entri kedua dibuang).
    DuplicateDevice { device: DeviceRef },
    /// Id monitor ganda dalam satu perangkat (yang kedua dibuang).
    DuplicateMonitor { monitor: MonitorRef },
}

// ---------------------------------------------------------------- fixture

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
    fn to_geometry_empty_doc_is_safe() {
        let doc = LayoutDoc::empty();
        let (g, conflicts) = doc.to_geometry([1; 32], &BTreeSet::new(), &BTreeMap::new());
        assert!(g.routes().is_empty());
        assert!(g.monitors().is_empty());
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

    // ------------------------------------------------------------ fixture dan rekonsiliasi

    fn sorted_json<T: Serialize>(items: &[T]) -> Vec<String> {
        let mut v: Vec<String> = items
            .iter()
            .map(|i| serde_json::to_string(i).unwrap())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn every_fixture_matches_expected_routes_and_conflicts() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout");
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).expect("fixtures/layout ada") {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let fx: LayoutFixture =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let (g, conflicts) = fx.doc.to_geometry(fx.self_id, &fx.online, &fx.detected);
            let routes = route_views(&g, fx.self_id);
            assert_eq!(
                sorted_json(&routes),
                sorted_json(&fx.expect.routes),
                "rute {}",
                path.display()
            );
            assert_eq!(
                sorted_json(&conflicts),
                sorted_json(&fx.expect.conflicts),
                "konflik {}",
                path.display()
            );
            count += 1;
        }
        assert!(count >= 15, "fixture K-6 lengkap, dapat {count}");
    }

    const SELF: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];
    const C: DeviceId = [3; 32];

    fn lm(id: &str, x: i32, y: i32, w: u32, h: u32) -> LayoutMonitor {
        LayoutMonitor {
            id: id.into(),
            x,
            y,
            w,
            h,
        }
    }

    fn ld(device: DeviceRef, x: i32, y: i32, monitors: Vec<LayoutMonitor>) -> LayoutDevice {
        LayoutDevice {
            device,
            x,
            y,
            monitors,
        }
    }

    fn info(id: &str, x: i32, y: i32, w: u32, h: u32) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary: false,
        }
    }

    fn doc(devices: Vec<LayoutDevice>) -> LayoutDoc {
        LayoutDoc {
            devices,
            ..LayoutDoc::empty()
        }
    }

    fn hexdev(d: DeviceId) -> String {
        hexid::encode(&d)
    }

    fn find<'a>(g: &'a Geometry, dev: DeviceId, mon: &str) -> &'a Monitor {
        g.monitors()
            .iter()
            .find(|m| m.id.device == hexdev(dev) && m.id.monitor == mon)
            .unwrap_or_else(|| panic!("monitor {mon} tidak ada"))
    }

    fn two_devices() -> LayoutDoc {
        doc(vec![
            ld(DeviceRef::SelfDevice, 0, 0, vec![lm("a", 0, 0, 100, 100)]),
            ld(DeviceRef::Peer(B), 100, 0, vec![lm("b", 0, 0, 100, 100)]),
        ])
    }

    #[test]
    fn device_ids_are_hex_and_self_resolves_to_self_id() {
        let online = BTreeSet::from([SELF, B]);
        let (g, c) = two_devices().to_geometry(SELF, &online, &BTreeMap::new());
        assert!(c.is_empty());
        assert_eq!(find(&g, SELF, "a").id.device, "01".repeat(32));
        let routes = route_views(&g, SELF);
        assert_eq!(routes.len(), 2);
        assert_eq!(
            routes[0].from,
            MonitorRef(DeviceRef::SelfDevice, "a".into())
        );
        assert_eq!(routes[1].to, MonitorRef(DeviceRef::SelfDevice, "a".into()));
        assert_eq!(routes, route_views(&g, SELF), "deterministik");
    }

    #[test]
    fn offline_device_keeps_position_without_routes_and_ignores_detected() {
        let online = BTreeSet::from([SELF]);
        // detected untuk B (luring) diabaikan: ukuran dokumen tetap.
        let detected = BTreeMap::from([(B, vec![info("b", 0, 0, 5, 5)])]);
        let (g, c) = two_devices().to_geometry(SELF, &online, &detected);
        assert!(g.routes().is_empty());
        let b = find(&g, B, "b");
        assert_eq!(b.availability, Availability::Offline);
        assert_eq!(b.rect.unwrap().width, 100);
        assert!(c.is_empty());
        assert_eq!(
            find(&g, SELF, "a").availability,
            Availability::Online,
            "perangkat sendiri selalu daring"
        );
    }

    #[test]
    fn online_without_detected_uses_document_as_truth() {
        let online = BTreeSet::from([SELF, B]);
        let (g, c) = two_devices().to_geometry(SELF, &online, &BTreeMap::new());
        assert!(c.is_empty());
        assert_eq!(g.routes().len(), 2);
        assert_eq!(find(&g, B, "b").availability, Availability::Online);
    }

    #[test]
    fn detected_size_wins_and_reports_resize() {
        let online = BTreeSet::from([SELF, B]);
        let detected = BTreeMap::from([(B, vec![info("b", 0, 0, 80, 120)])]);
        let (g, c) = two_devices().to_geometry(SELF, &online, &detected);
        let r = find(&g, B, "b").rect.unwrap();
        assert_eq!((r.width, r.height), (80, 120));
        assert_eq!(
            c,
            vec![Conflict::MonitorResized {
                monitor: MonitorRef(DeviceRef::Peer(B), "b".into()),
                was: [100, 100],
                now: [80, 120],
            }]
        );
    }

    #[test]
    fn missing_monitor_goes_offline_and_new_one_follows_os_arrangement() {
        let online = BTreeSet::from([SELF, B]);
        let detected = BTreeMap::from([
            (
                SELF,
                vec![info("a", 10, 10, 100, 100), info("n", 10, 110, 100, 50)],
            ),
            (B, vec![info("other", 0, 0, 50, 50)]),
        ]);
        let (g, c) = two_devices().to_geometry(SELF, &online, &detected);
        // b hilang -> luring; "n" di bawah a (translasi anchor a = -10,-10).
        assert_eq!(find(&g, B, "b").availability, Availability::Offline);
        assert_eq!(
            find(&g, SELF, "n").rect,
            Some(Rect {
                x: 0,
                y: 100,
                width: 100,
                height: 50
            })
        );
        // "other" milik B tanpa anchor: offset perangkat (100,0) -> bertabrakan dengan b.
        assert_eq!(find(&g, B, "other").rect, None);
        assert_eq!(
            c,
            vec![Conflict::MonitorUnplaced {
                monitor: MonitorRef(DeviceRef::Peer(B), "other".into())
            }]
        );
    }

    #[test]
    fn unplaced_device_is_reported_sorted_and_not_in_geometry() {
        let online = BTreeSet::from([SELF, C, B]);
        let d = doc(vec![ld(
            DeviceRef::SelfDevice,
            0,
            0,
            vec![lm("a", 0, 0, 10, 10)],
        )]);
        let mut d = d;
        d.unplaced = vec![[9; 32]];
        let (g, c) = d.to_geometry(SELF, &online, &BTreeMap::new());
        assert_eq!(g.monitors().len(), 1);
        assert_eq!(
            c,
            vec![
                Conflict::DeviceUnplaced {
                    device: DeviceRef::Peer(B)
                },
                Conflict::DeviceUnplaced {
                    device: DeviceRef::Peer(C)
                },
                Conflict::DeviceUnplaced {
                    device: DeviceRef::Peer([9; 32])
                },
            ]
        );
    }

    #[test]
    fn odd_inputs_never_panic_and_cull_only_the_culprit() {
        let max = lm("m", i32::MAX, i32::MIN, u32::MAX, u32::MAX);
        let d = doc(vec![
            ld(DeviceRef::SelfDevice, i32::MAX, i32::MAX, vec![max.clone()]),
            ld(
                DeviceRef::Peer(SELF),
                0,
                0,
                vec![lm("dup-self", 0, 0, 5, 5)],
            ),
            ld(
                DeviceRef::Peer(B),
                i32::MIN,
                i32::MIN,
                vec![
                    lm("", 0, 0, 5, 5),
                    lm("z", 0, 0, 0, 5),
                    lm("ok", 0, 0, 10, 10),
                    lm("ok", 50, 50, 10, 10),
                    lm("lap", 5, 5, 10, 10),
                    lm("mirror", 0, 0, 10, 10),
                ],
            ),
        ]);
        let online = BTreeSet::from([B]);
        let (g, c) = d.to_geometry(SELF, &online, &BTreeMap::new());
        let kinds: Vec<_> = c
            .iter()
            .map(|c| match c {
                Conflict::DuplicateDevice { .. } => "dd",
                Conflict::InvalidRect { .. } => "inv",
                Conflict::DuplicateMonitor { .. } => "dm",
                Conflict::Overlap { .. } => "ov",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["dd", "inv", "inv", "dm", "ov"]);
        assert!(find(&g, SELF, "m").rect.is_some());
        assert!(find(&g, B, "ok").rect.is_some());
        assert!(
            find(&g, B, "mirror").rect.is_some(),
            "cermin bukan tabrakan"
        );
        assert!(find(&g, B, "lap").rect.is_none());
        // geometri tetap terbentuk dan rute dapat dikonversi
        let _ = route_views(&g, SELF);
    }

    #[test]
    fn pseudo_random_documents_never_panic() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pick = |n: u64, v: u64| (v % n) as usize;
        for _ in 0..1500 {
            let ids = ["", "a", "b", "c"];
            let devs = [
                DeviceRef::SelfDevice,
                DeviceRef::Peer(SELF),
                DeviceRef::Peer(B),
                DeviceRef::Peer(C),
            ];
            let ext = [0i32, 1, 99, 100, -100, 50, i32::MAX, i32::MIN];
            let mut devices = Vec::new();
            for _ in 0..pick(5, next()) {
                let mut ms = Vec::new();
                for _ in 0..pick(4, next()) {
                    ms.push(lm(
                        ids[pick(4, next())],
                        ext[pick(8, next())],
                        ext[pick(8, next())],
                        [0u32, 1, 100, u32::MAX][pick(4, next())],
                        [0u32, 1, 100, u32::MAX][pick(4, next())],
                    ));
                }
                devices.push(ld(
                    devs[pick(4, next())],
                    ext[pick(8, next())],
                    ext[pick(8, next())],
                    ms,
                ));
            }
            let mut d = doc(devices);
            d.unplaced_monitors.push(UnplacedMonitor {
                device: devs[pick(4, next())],
                id: ids[pick(4, next())].into(),
            });
            let mut online = BTreeSet::new();
            let mut detected = BTreeMap::new();
            for dev in [SELF, B, C] {
                if next() % 2 == 0 {
                    online.insert(dev);
                }
                if next() % 2 == 0 {
                    let mut l = Vec::new();
                    for _ in 0..pick(4, next()) {
                        l.push(info(
                            ids[pick(4, next())],
                            ext[pick(8, next())],
                            ext[pick(8, next())],
                            [0u32, 100, u32::MAX][pick(3, next())],
                            [0u32, 100, u32::MAX][pick(3, next())],
                        ));
                    }
                    detected.insert(dev, l);
                }
            }
            let (g, _) = d.to_geometry(SELF, &online, &detected);
            let _ = route_views(&g, SELF);
        }
    }

    #[test]
    fn route_views_skips_non_hex_ids() {
        use crate::layout::{Availability, Monitor, MonitorId};
        let m = |dev: &str, x| Monitor {
            id: MonitorId {
                device: dev.into(),
                monitor: "m".into(),
            },
            rect: Some(Rect {
                x,
                y: 0,
                width: 10,
                height: 10,
            }),
            availability: Availability::Online,
        };
        let g = Geometry::new(vec![m("a", 0), m("b", 10)]).unwrap();
        assert_eq!(g.routes().len(), 2);
        assert!(route_views(&g, SELF).is_empty());
    }

    #[test]
    fn new_conflict_variants_round_trip() {
        for c in [
            Conflict::MonitorResized {
                monitor: MonitorRef(DeviceRef::SelfDevice, "a".into()),
                was: [1, 2],
                now: [3, 4],
            },
            Conflict::DuplicateDevice {
                device: DeviceRef::SelfDevice,
            },
            Conflict::DuplicateMonitor {
                monitor: MonitorRef(DeviceRef::Peer(B), "x".into()),
            },
        ] {
            let v = serde_json::to_value(&c).unwrap();
            assert_eq!(serde_json::from_value::<Conflict>(v).unwrap(), c);
        }
    }
}
