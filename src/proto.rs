//! Pesan protokol kendali v2, tag kawat K-1, dan tipe kontrak murni bersama
//! (konfigurasi rute/lease, fokus). Modul murni (tanpa fitur `net`).
//!
//! Format kawat koneksi kendali: `[u32 panjang BE][u8 tag][isi]`, panjang ≤ 64 KiB.
//! Tag 1–5 = frame lease (`control_session`), 6 = `Msg` (satu [`Message`]
//! ter-encode postcard, ≤ 16 KiB), 7 = `Part` (potongan pesan logis besar).
//!
//! Nama dan tipe bidang publik tidak berubah tanpa prosedur perubahan
//! kontrak. Batas bidang (`MAX_*` di bawah) ditegakkan decoder SEBELUM memori
//! dipesan (lihat "Batas sebelum alokasi" di K-2).
//!
//! Nama publik tag K-1: [`FrameTag`] (tag frame 1-7) dan [`InputKind`] (jenis muatan
//! input 0-6); dua ruang angka berbeda. `RouteClass`, `RouteKind`, `Limits`,
//! `LeaseTiming` dan `LEASE_*_DEFAULT` juga tipe kontrak beku di sini (dipakai
//! `RouteBook` WS-16), begitu pula `FocusView`/`FocusTarget` (dipakai `Router`
//! WS-13). `engine::api` me-re-export semuanya dengan nama lama.
//!
//! Modul `crate::layout_doc::hexid` (`id32`, `id32_opt`, `id32_vec`, `id32_set`,
//! `id32_map`) yang dipakai `#[serde(with = ...)]` di sini adalah bagian kontrak
//! beku K-5/K-6 (tidak dipindah).

use serde::{Deserialize, Serialize};
use std::io;
use std::time::Duration;

// ---------------------------------------------------------------- konstanta

pub const PROTO_VERSION: u16 = 2;
pub const ALPN_CONTROL: &[u8] = b"tetituts/control/2";
pub const ALPN_DATA: &[u8] = b"tetituts/data/1";
pub const ALPN_PAIR: &[u8] = b"tetituts/pair/1";
/// Pairing dengan dukungan usulan izin saat pengguna membandingkan kode.
pub const ALPN_PAIR_V2: &[u8] = b"tetituts/pair/2";
/// Pesan logis terakit (lewat `Part`).
pub const MAX_MSG_BYTES: usize = 2 * 1024 * 1024;
/// Potongan `Part` pada rute cepat; rute lambat memakai [`MAX_PART_BYTES_SLOW`].
pub const MAX_PART_BYTES: usize = 16 * 1024;
pub const MAX_PART_BYTES_SLOW: usize = 2 * 1024;
/// Satu `Message` dalam frame tag 6.
pub const MAX_INLINE_MSG_BYTES: usize = 16 * 1024;
/// Pesan pairing sebelum autentikasi, untuk kedua versi ALPN.
pub const MAX_PAIR_MSG_BYTES: usize = 512;
/// Frame koneksi kendali (`src/transport.rs`).
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
/// Aliran `Part` serentak per koneksi.
pub const MAX_PART_STREAMS: usize = 4;

// Batas bidang (byte UTF-8 untuk string, jumlah elemen untuk koleksi).
pub const MAX_NAME_BYTES: usize = 63;
pub const MAX_LABEL_BYTES: usize = 63;
pub const MAX_MONITOR_ID_BYTES: usize = 64;
pub const MAX_MONITORS: usize = 32;
pub const MAX_ROSTER: usize = 64;
pub const MAX_LAYOUT_DEVICES: usize = MAX_ROSTER;
pub const MAX_LAYOUT_UNPLACED_MONITORS: usize = MAX_LAYOUT_DEVICES * MAX_MONITORS;
pub const MAX_IDENTIFY_LABELS: usize = MAX_MONITORS;
/// Teks clipboard (sama dengan `clipboard::MAX_TEXT_BYTES`).
pub const MAX_CLIP_TEXT_BYTES: usize = 1024 * 1024;
/// Entri tawaran / hasil transfer (sama dengan `transfer_manifest::MAX_ENTRIES`).
pub const MAX_TRANSFER_ENTRIES: usize = 10_000;
/// Path relatif satu entri (sama dengan `transfer_manifest::MAX_PATH_BYTES`).
pub const MAX_ENTRY_PATH_BYTES: usize = 4_096;
/// Nama baru satu entri (sama dengan `transfer_manifest::MAX_COMPONENT_BYTES`).
pub const MAX_RENAMED_BYTES: usize = 255;

// ---------------------------------------------------------------- identitas

/// SHA-256 sertifikat perangkat.
pub type DeviceId = [u8; 32];
pub type OfferId = [u8; 16];

// ---------------------------------------------------------------- kemampuan

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct Caps: u32 {
        const CONTROL_TARGET   = 1 << 0;
        const CONTROL_SOURCE   = 1 << 1;
        const POINTER_ABSOLUTE = 1 << 2;
        const CLIP_TEXT        = 1 << 3;
        const CLIP_FILES       = 1 << 4;
        const FILE_RECEIVE     = 1 << 5;
        const FILE_SEND        = 1 << 6;
        const BROADCAST_TARGET = 1 << 7;
        const DRAG_SOURCE      = 1 << 8;
        const DRAG_TARGET      = 1 << 9;
        const LAYOUT_SYNC      = 1 << 10;
        const CLIP_PREPARE_PROGRESS = 1 << 11;
        /// Mode pointer bersama: satu kursor terlihat di seluruh perangkat.
        const SHARED_POINTER   = 1 << 12;
        /// Clipboard tanpa hub: menerima pengumuman teks dan kiriman eksplisit dari
        /// peer berizin mana pun, bukan hanya dari pengendali.
        const CLIP_MESH        = 1 << 13;
        const PEER_METADATA    = 1 << 14;
        /// Application-rendered file cursor over an open destination folder.
        const FOLDER_DRAG      = 1 << 15;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Macos,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    High,
    Normal,
}

// ---------------------------------------------------------------- bidang bersama

/// `x, y, w, h`: satu ruang logis yang konsisten antarmonitor satu perangkat,
/// tanpa tumpang tindih.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    /// ≤ [`MAX_MONITOR_ID_BYTES`].
    #[serde(deserialize_with = "bounded::monitor_id")]
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub scale_milli: u32,
    pub primary: bool,
}

/// Yang SAYA izinkan untuk peer ini. Penegakan selalu lokal; di kawat hanya
/// informasi untuk UI lawan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Perms {
    pub control: bool,
    pub broadcast: bool,
    pub clip_read: bool,
    pub clip_write: bool,
    pub files_send: bool,
    pub files_receive: bool,
}

/// Perangkat asal; metadata tampilan, BUKAN dasar otorisasi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub id: DeviceId,
    /// ≤ [`MAX_NAME_BYTES`].
    #[serde(deserialize_with = "bounded::name")]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub id: DeviceId,
    /// ≤ [`MAX_NAME_BYTES`].
    #[serde(deserialize_with = "bounded::name")]
    pub name: String,
    pub files_receive: bool,
    /// ≤ [`MAX_LABEL_BYTES`], nama folder saja.
    #[serde(deserialize_with = "bounded::label")]
    pub receive_label: String,
}

// ---------------------------------------------------------------- alasan

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByeReason {
    VersionMismatch,
    Duplicate,
    Revoked,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeasePurpose {
    Focus,
    Broadcast {
        monitor: u16,
    },
    /// Pointer bersama: "masukan saya diteruskan ke kamu, si pemegang pointer".
    /// Tanpa penempatan masuk. Hanya dikirim ke peer `Caps::SHARED_POINTER`.
    Follow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    NoPermission,
    Busy,
    Locked,
    TakenOver,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Released,
    Takeover,
    Locked,
    Sleep,
    MonitorsChanged,
    Revoked,
    Expired,
    Error,
}

/// `0` = tidak diketahui tanpa membaca isi.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Text { bytes: u32 },
    Files { count: u32, total: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipPayload {
    /// ≤ [`MAX_CLIP_TEXT_BYTES`].
    Text(#[serde(deserialize_with = "bounded::clip_text")] String),
    Files {
        offer: OfferId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Drop,
    Clipboard,
    Drag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKindWire {
    File,
    Directory,
}

/// Bentuk kawat `transfer_manifest::ManifestEntry` (divalidasi ulang penerima
/// dengan `transfer_manifest::validate`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryWire {
    /// Path relatif ber-`/`, ≤ [`MAX_ENTRY_PATH_BYTES`].
    #[serde(deserialize_with = "bounded::entry_path")]
    pub path: String,
    pub kind: EntryKindWire,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    Declined,
    NoPermission,
    Busy,
    NoSpace,
    InvalidManifest,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelReason {
    User,
    PeerGone,
    Revoked,
    Timeout,
    VerifyFailed,
    Error,
}

/// Bentuk kawat `layout_doc::LayoutMonitor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutMonitorWire {
    #[serde(deserialize_with = "bounded::monitor_id")]
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Bentuk kawat `layout_doc::LayoutDevice`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutDeviceWire {
    pub device: DeviceId,
    pub x: i32,
    pub y: i32,
    #[serde(deserialize_with = "bounded::monitors")]
    pub monitors: Vec<LayoutMonitorWire>,
}

/// Bentuk kawat `layout_doc::UnplacedMonitor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnplacedMonitorWire {
    pub device: DeviceId,
    #[serde(deserialize_with = "bounded::monitor_id")]
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryOutcome {
    /// `renamed` ≤ [`MAX_RENAMED_BYTES`].
    Published {
        #[serde(deserialize_with = "bounded::renamed")]
        renamed: Option<String>,
    },
    Skipped,
    Failed,
}

// ---------------------------------------------------------------- pesan

/// Coordinates are fractions of one destination monitor (0..=65535).
/// No remote filesystem path or command crosses the link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderGesture {
    Enter {
        #[serde(deserialize_with = "bounded::monitor_id")]
        monitor: String,
        count: u16,
        x: u16,
        y: u16,
    },
    Move {
        x: u16,
        y: u16,
    },
    Release {
        x: u16,
        y: u16,
    },
    Cancel,
    Placed,
    Rejected,
}

/// Urutan varian adalah bagian dari format kawat (indeks varian postcard);
/// varian baru hanya boleh ditambahkan di akhir.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    /// Pesan pertama dari kedua sisi; versi berbeda → `Bye { VersionMismatch }`.
    Hello {
        version: u16,
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        os: Os,
        caps: Caps,
        controller: bool,
        /// ≤ [`MAX_MONITORS`].
        #[serde(deserialize_with = "bounded::monitors")]
        monitors: Vec<MonitorInfo>,
        perms: Perms,
        #[serde(deserialize_with = "bounded::label")]
        receive_label: String,
    },
    MonitorsChanged {
        #[serde(deserialize_with = "bounded::monitors")]
        monitors: Vec<MonitorInfo>,
    },
    PermsChanged {
        perms: Perms,
    },
    /// Hub → tujuan. ≤ [`MAX_ROSTER`].
    Roster {
        #[serde(deserialize_with = "bounded::roster")]
        peers: Vec<RosterEntry>,
    },
    Ping {
        n: u32,
    },
    Pong {
        n: u32,
    },
    Bye {
        why: ByeReason,
    },

    LeaseRequest {
        purpose: LeasePurpose,
    },
    LeaseDenied {
        why: DenyReason,
    },
    LeaseEnded {
        id: [u8; 16],
        why: EndReason,
    },
    /// `labels`: (indeks monitor, nomor tampil), ≤ [`MAX_IDENTIFY_LABELS`].
    Identify {
        secs: u8,
        #[serde(deserialize_with = "bounded::identify_labels")]
        labels: Vec<(u16, u16)>,
    },

    ClipAnnounce {
        version: u64,
        kind: ClipKind,
    },
    ClipFetch {
        version: u64,
    },
    ClipData {
        version: u64,
        #[serde(deserialize_with = "bounded::clip_text")]
        text: String,
    },
    /// `version` diberi pengirim, monoton per sesi kendali. `explicit`: kirim
    /// eksplisit dari hub; hanya pengendali yang boleh.
    ClipOffer {
        version: u64,
        origin: Origin,
        explicit: bool,
        payload: ClipPayload,
    },
    ClipResult {
        version: u64,
        applied: bool,
    },

    /// Hub meminta sumber menyiapkan berkas clipboard.
    TransferRequest {
        offer: OfferId,
        version: u64,
        destination: DeviceId,
    },
    /// `entries` dan `hashes` ≤ [`MAX_TRANSFER_ENTRIES`].
    TransferOffer {
        offer: OfferId,
        origin: Origin,
        destination: DeviceId,
        purpose: Purpose,
        #[serde(deserialize_with = "bounded::entries")]
        entries: Vec<EntryWire>,
        #[serde(deserialize_with = "bounded::hashes")]
        hashes: Vec<[u8; 32]>,
    },
    /// `resume` = `Receiver::position()`; `None` = semua byte terverifikasi.
    TransferAnswer {
        offer: OfferId,
        accept: bool,
        resume: Option<(u32, u64)>,
        why: Option<RejectReason>,
    },
    TransferCancel {
        offer: OfferId,
        why: CancelReason,
    },
    /// Seluruh isi terverifikasi di staging.
    TransferVerified {
        offer: OfferId,
    },
    /// (indeks entri tingkat atas di manifest, hasil), ≤ [`MAX_TRANSFER_ENTRIES`].
    ///
    /// `renamed` bersifat informatif. Kasus terburuk (10.000 × 255 B) melebihi
    /// [`MAX_MSG_BYTES`], jadi pengirim WAJIB menyusun pesan ini lewat
    /// [`transfer_done_bounded`] (membuang `renamed` dari entri paling belakang
    /// sampai muat); penerima tidak boleh mengandalkan `renamed` selalu ada.
    TransferDone {
        offer: OfferId,
        #[serde(deserialize_with = "bounded::outcomes")]
        entries: Vec<(u32, EntryOutcome)>,
    },

    DragBegin {
        offer: OfferId,
    },
    DragEnd {
        offer: OfferId,
        dropped: bool,
    },
    /// Sinkronisasi tata letak antarsesi kendali (`Caps::LAYOUT_SYNC`).
    LayoutSync {
        revision: u64,
        updated_at_ms: u64,
        origin: DeviceId,
        auto: bool,
        #[serde(deserialize_with = "bounded::layout_devices")]
        devices: Vec<LayoutDeviceWire>,
        #[serde(deserialize_with = "bounded::layout_devices")]
        unplaced: Vec<DeviceId>,
        #[serde(deserialize_with = "bounded::layout_unplaced_monitors")]
        unplaced_monitors: Vec<UnplacedMonitorWire>,
    },
    ClipPrepareProgress {
        offer: OfferId,
        entries_seen: u32,
        bytes_hashed: u64,
    },
    /// Pointer bersama (`Caps::SHARED_POINTER`): keyakinan pengirim tentang
    /// siapa pemegang pointer. `epoch` lebih tinggi menang.
    Holder {
        holder: Option<DeviceId>,
        epoch: u64,
    },
    /// Display-only updates. Send only after negotiating PEER_METADATA.
    PeerMetadata {
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        #[serde(deserialize_with = "bounded::label")]
        receive_label: String,
    },
    FolderDrag {
        offer: OfferId,
        event: FolderGesture,
    },
}

impl Message {
    /// Tinggi: `LeaseRequest`, `LeaseDenied`, `LeaseEnded`, `Ping`, `Pong`, `Bye`,
    /// `Holder`.
    /// Lainnya Normal.
    pub fn priority(&self) -> Priority {
        match self {
            Message::LeaseRequest { .. }
            | Message::LeaseDenied { .. }
            | Message::LeaseEnded { .. }
            | Message::Ping { .. }
            | Message::Pong { .. }
            | Message::Bye { .. }
            | Message::Holder { .. } => Priority::High,
            _ => Priority::Normal,
        }
    }

    /// Hanya pesan ini yang boleh datang lewat `Part` (tag 7).
    pub fn allowed_in_part(&self) -> bool {
        matches!(
            self,
            Message::ClipData { .. }
                | Message::ClipOffer { .. }
                | Message::TransferOffer { .. }
                | Message::TransferDone { .. }
                | Message::Roster { .. }
                | Message::LayoutSync { .. }
        )
    }

    /// Memeriksa SEMUA batas bidang yang ditegakkan decoder (`bounded::*`:
    /// panjang string dalam byte, jumlah elemen koleksi, termasuk bidang
    /// bersarang seperti `MonitorInfo::id`, `Origin::name`, `EntryWire::path`
    /// dan `EntryOutcome::Published::renamed`). Pesan yang lolos `validate`
    /// tidak akan ditolak decoder penerima karena batas bidang (K-D2, M-5).
    /// Ukuran total (`MAX_INLINE_MSG_BYTES`/`MAX_MSG_BYTES`) diperiksa
    /// terpisah oleh [`encode_msg_frame`] dan [`PartWriter`].
    ///
    /// Galat: `ErrorKind::InvalidInput` (kesalahan pengirim, bukan data masuk).
    /// [`encode_msg_frame`] dan [`PartWriter::with_chunk`] memanggilnya;
    /// [`encode`] generik TIDAK (infallible, dipakai juga untuk uji/pesan
    /// sengaja berlebih). Mux juga memvalidasi sebelum memilih frame.
    pub fn validate(&self) -> io::Result<()> {
        match self {
            Message::Hello {
                name,
                monitors,
                receive_label,
                ..
            } => {
                check_str("Hello.name", name, MAX_NAME_BYTES)?;
                check_monitors("Hello.monitors", monitors)?;
                check_str("Hello.receive_label", receive_label, MAX_LABEL_BYTES)
            }
            Message::FolderDrag { event, .. } => match event {
                FolderGesture::Enter { monitor, .. } => {
                    check_str("FolderDrag.monitor", monitor, MAX_MONITOR_ID_BYTES)
                }
                _ => Ok(()),
            },
            Message::PeerMetadata {
                name,
                receive_label,
            } => {
                check_str("PeerMetadata.name", name, MAX_NAME_BYTES)?;
                check_str("PeerMetadata.receive_label", receive_label, MAX_LABEL_BYTES)
            }
            Message::MonitorsChanged { monitors } => {
                check_monitors("MonitorsChanged.monitors", monitors)
            }
            Message::Roster { peers } => {
                check_len("Roster.peers", peers.len(), MAX_ROSTER)?;
                for p in peers {
                    check_str("Roster.peers.name", &p.name, MAX_NAME_BYTES)?;
                    check_str(
                        "Roster.peers.receive_label",
                        &p.receive_label,
                        MAX_LABEL_BYTES,
                    )?;
                }
                Ok(())
            }
            Message::Identify { labels, .. } => {
                check_len("Identify.labels", labels.len(), MAX_IDENTIFY_LABELS)
            }
            Message::ClipData { text, .. } => check_str("ClipData.text", text, MAX_CLIP_TEXT_BYTES),
            Message::ClipOffer {
                origin, payload, ..
            } => {
                check_str("ClipOffer.origin.name", &origin.name, MAX_NAME_BYTES)?;
                match payload {
                    ClipPayload::Text(t) => {
                        check_str("ClipOffer.payload.text", t, MAX_CLIP_TEXT_BYTES)
                    }
                    ClipPayload::Files { .. } => Ok(()),
                }
            }
            Message::TransferOffer {
                origin,
                entries,
                hashes,
                ..
            } => {
                check_str("TransferOffer.origin.name", &origin.name, MAX_NAME_BYTES)?;
                check_len("TransferOffer.entries", entries.len(), MAX_TRANSFER_ENTRIES)?;
                check_len("TransferOffer.hashes", hashes.len(), MAX_TRANSFER_ENTRIES)?;
                for e in entries {
                    check_str("TransferOffer.entries.path", &e.path, MAX_ENTRY_PATH_BYTES)?;
                }
                Ok(())
            }
            Message::TransferDone { entries, .. } => {
                check_len("TransferDone.entries", entries.len(), MAX_TRANSFER_ENTRIES)?;
                for (_, o) in entries {
                    if let EntryOutcome::Published {
                        renamed: Some(r), ..
                    } = o
                    {
                        check_str("TransferDone.entries.renamed", r, MAX_RENAMED_BYTES)?;
                    }
                }
                Ok(())
            }
            Message::LayoutSync {
                devices,
                unplaced,
                unplaced_monitors,
                ..
            } => {
                check_len("LayoutSync.devices", devices.len(), MAX_LAYOUT_DEVICES)?;
                for d in devices {
                    check_len(
                        "LayoutSync.devices.monitors",
                        d.monitors.len(),
                        MAX_MONITORS,
                    )?;
                    for m in &d.monitors {
                        check_str("LayoutMonitorWire.id", &m.id, MAX_MONITOR_ID_BYTES)?;
                    }
                }
                check_len("LayoutSync.unplaced", unplaced.len(), MAX_LAYOUT_DEVICES)?;
                check_len(
                    "LayoutSync.unplaced_monitors",
                    unplaced_monitors.len(),
                    MAX_LAYOUT_UNPLACED_MONITORS,
                )?;
                for um in unplaced_monitors {
                    check_str("UnplacedMonitorWire.id", &um.id, MAX_MONITOR_ID_BYTES)?;
                }
                Ok(())
            }
            // Tanpa bidang berbatas (daftar eksplisit: varian baru memaksa
            // keputusan di sini).
            Message::PermsChanged { .. }
            | Message::Ping { .. }
            | Message::Pong { .. }
            | Message::Bye { .. }
            | Message::LeaseRequest { .. }
            | Message::LeaseDenied { .. }
            | Message::LeaseEnded { .. }
            | Message::ClipAnnounce { .. }
            | Message::ClipFetch { .. }
            | Message::ClipResult { .. }
            | Message::TransferRequest { .. }
            | Message::TransferAnswer { .. }
            | Message::TransferCancel { .. }
            | Message::TransferVerified { .. }
            | Message::DragBegin { .. }
            | Message::ClipPrepareProgress { .. }
            | Message::Holder { .. }
            | Message::DragEnd { .. } => Ok(()),
        }
    }
}

fn over(field: &str, got: usize, max: usize, unit: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{field}: {got} {unit} exceeds limit {max}"),
    )
}

fn check_str(field: &str, s: &str, max: usize) -> io::Result<()> {
    if s.len() > max {
        return Err(over(field, s.len(), max, "bytes"));
    }
    Ok(())
}

fn check_len(field: &str, n: usize, max: usize) -> io::Result<()> {
    if n > max {
        return Err(over(field, n, max, "elements"));
    }
    Ok(())
}

fn check_monitors(field: &str, monitors: &[MonitorInfo]) -> io::Result<()> {
    check_len(field, monitors.len(), MAX_MONITORS)?;
    for m in monitors {
        check_str("MonitorInfo.id", &m.id, MAX_MONITOR_ID_BYTES)?;
    }
    Ok(())
}

fn varint_len(mut v: u64) -> usize {
    let mut n = 1;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

/// Susun `TransferDone` yang PASTI muat di [`MAX_MSG_BYTES`] (K-D1). Bentuk K-2
/// tidak berubah; `renamed` bersifat informatif. Bila hasil encode melebihi
/// batas, `renamed` entri PALING BELAKANG dibuang (jadi `None`) satu per satu
/// sampai muat; entri awal mempertahankan `renamed`. Pesan yang sudah muat tidak
/// diubah sama sekali. Biaya O(n): ukuran dihitung per entri, tanpa encode ulang.
///
/// Pengirim `TransferDone` WAJIB memakai helper ini; penerima tidak boleh
/// mengandalkan `renamed` selalu ada. Jumlah entri > [`MAX_TRANSFER_ENTRIES`]
/// bukan urusan helper ini (ditolak [`Message::validate`]).
pub fn transfer_done_bounded(offer: OfferId, mut entries: Vec<(u32, EntryOutcome)>) -> Message {
    // Kerangka tanpa entri; prefiks jumlah 0 (1 byte) diganti varint jumlah asli.
    let empty = Message::TransferDone {
        offer,
        entries: Vec::new(),
    };
    let base = encode(&empty).len() - 1 + varint_len(entries.len() as u64);
    let mut total = base;
    for e in &entries {
        total += postcard::to_stdvec(e)
            .expect("entry serialization is infallible")
            .len();
    }
    if total > MAX_MSG_BYTES {
        for (_, outcome) in entries.iter_mut().rev() {
            if let EntryOutcome::Published { renamed } = outcome {
                if let Some(r) = renamed.take() {
                    // tag Option (1 byte) tetap; panjang varint + isi hilang.
                    total -= varint_len(r.len() as u64) + r.len();
                    if total <= MAX_MSG_BYTES {
                        break;
                    }
                }
            }
        }
    }
    Message::TransferDone { offer, entries }
}

// ---------------------------------------------------------------- batas decoder

/// Deserializer berbatas untuk dipakai lewat `#[serde(deserialize_with = ...)]`.
///
/// Desain ("batas sebelum alokasi", F-18):
/// - **String**: dibaca lewat visitor `visit_str`/`visit_borrowed_str`; panjang
///   dibandingkan dengan batas bidang SEBELUM `String` dibuat. (postcard sendiri
///   sudah menolak panjang di atas sisa byte sebelum menyerahkan irisan.)
/// - **Koleksi**: visitor tidak memanggil `Vec::with_capacity(size_hint)` (itu
///   yang dilakukan serde: sampai 1 MiB per koleksi). Prefiks jumlah dari
///   `size_hint` ditolak bila > batas bidang sebelum apa pun dialokasikan;
///   Jumlah terklaim > sisa byte juga ditolak sebelum alokasi: postcard
///   (Slice flavor) mengembalikan `size_hint() == None` persis saat itu, dan di
///   format biner itu diperlakukan sebagai galat (tiap elemen >= 1 byte; format
///   terbaca-manusia seperti JSON tidak punya hint dan hanya kena batas jumlah).
///   Elemen lalu ditambahkan satu per satu, sehingga memori yang dipesan selalu
///   sebanding dengan elemen yang benar-benar terbaca dari input (tiap elemen
///   memakan >= 1 byte; prefiks jumlah palsu, mis. `u32::MAX`, gagal di elemen
///   pertama yang tak ada tanpa alokasi berarti).
pub mod bounded {
    use serde::de::{self, Deserialize, Deserializer, SeqAccess, Visitor};
    use std::fmt;
    use std::marker::PhantomData;

    use super::*;

    struct StrVisitor(usize);

    impl<'de> Visitor<'de> for StrVisitor {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "a string of at most {} bytes", self.0)
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            if v.len() > self.0 {
                return Err(E::invalid_length(v.len(), &self));
            }
            Ok(v.to_owned())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            if v.len() > self.0 {
                return Err(E::invalid_length(v.len(), &self));
            }
            Ok(v)
        }
    }

    /// `String` dengan panjang <= `max` byte.
    pub fn string_max<'de, D: Deserializer<'de>>(d: D, max: usize) -> Result<String, D::Error> {
        d.deserialize_str(StrVisitor(max))
    }

    struct OptStrVisitor(usize);

    impl<'de> Visitor<'de> for OptStrVisitor {
        type Value = Option<String>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "an optional string of at most {} bytes", self.0)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            string_max(d, self.0).map(Some)
        }
    }

    /// `Option<String>` dengan panjang <= `max` byte.
    pub fn opt_string_max<'de, D: Deserializer<'de>>(
        d: D,
        max: usize,
    ) -> Result<Option<String>, D::Error> {
        d.deserialize_option(OptStrVisitor(max))
    }

    /// (batas, format biner?, tipe elemen)
    struct VecVisitor<T>(usize, bool, PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for VecVisitor<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "a sequence of at most {} elements", self.0)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            match seq.size_hint() {
                Some(n) if n > self.0 => return Err(de::Error::invalid_length(n, &self)),
                // postcard memberi `None` bila jumlah terklaim > sisa byte; tiap
                // elemen memakan >= 1 byte, jadi di format biner itu pasti palsu.
                None if self.1 => {
                    return Err(de::Error::custom("sequence length exceeds remaining input"))
                }
                _ => {}
            }
            // Sengaja tanpa `with_capacity`: tumbuh sesuai elemen yang terbaca.
            let mut out = Vec::new();
            while let Some(item) = seq.next_element()? {
                if out.len() >= self.0 {
                    return Err(de::Error::invalid_length(out.len() + 1, &self));
                }
                out.push(item);
            }
            Ok(out)
        }
    }

    /// `Vec<T>` dengan paling banyak `max` elemen, tanpa prealokasi.
    pub fn vec_max<'de, D, T>(d: D, max: usize) -> Result<Vec<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        let binary = !d.is_human_readable();
        d.deserialize_seq(VecVisitor(max, binary, PhantomData))
    }

    macro_rules! string_fns {
        ($($name:ident = $max:expr),* $(,)?) => {$(
            pub fn $name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
                string_max(d, $max)
            }
        )*};
    }
    string_fns! {
        name = MAX_NAME_BYTES,
        label = MAX_LABEL_BYTES,
        monitor_id = MAX_MONITOR_ID_BYTES,
        clip_text = MAX_CLIP_TEXT_BYTES,
        entry_path = MAX_ENTRY_PATH_BYTES,
    }

    pub fn renamed<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        opt_string_max(d, MAX_RENAMED_BYTES)
    }

    macro_rules! vec_fns {
        ($($name:ident = $max:expr),* $(,)?) => {$(
            pub fn $name<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
            where
                D: Deserializer<'de>,
                T: Deserialize<'de>,
            {
                vec_max(d, $max)
            }
        )*};
    }
    vec_fns! {
        monitors = MAX_MONITORS,
        roster = MAX_ROSTER,
        layout_devices = MAX_LAYOUT_DEVICES,
        layout_unplaced_monitors = MAX_LAYOUT_UNPLACED_MONITORS,
        identify_labels = MAX_IDENTIFY_LABELS,
        entries = MAX_TRANSFER_ENTRIES,
        hashes = MAX_TRANSFER_ENTRIES,
        outcomes = MAX_TRANSFER_ENTRIES,
    }
}

// ---------------------------------------------------------------- codec

pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Decode satu nilai postcard dari `bytes` yang harus habis tepat; input
/// lebih dari `max` ditolak SEBELUM decode. Semua galat berupa `InvalidData`.
pub(crate) fn decode_limited<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    max: usize,
) -> io::Result<T> {
    if bytes.len() > max {
        return Err(invalid(format!(
            "input {} bytes exceeds limit {max}",
            bytes.len()
        )));
    }
    let (value, rest) =
        postcard::take_from_bytes::<T>(bytes).map_err(|e| invalid(format!("decode: {e}")))?;
    if !rest.is_empty() {
        return Err(invalid(format!("{} trailing bytes", rest.len())));
    }
    Ok(value)
}

/// Encode postcard. Tidak memeriksa batas bidang maupun ukuran (infallible);
/// jalur kirim wajib memanggil [`Message::validate`] dan memeriksa ukuran.
pub fn encode(msg: &Message) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("Message serialization is infallible")
}

/// Menolak: input > [`MAX_MSG_BYTES`], byte sisa, varian tak dikenal, string
/// atau koleksi di atas batas bidang, data terpotong. Galat selalu
/// `ErrorKind::InvalidData`.
pub fn decode(bytes: &[u8]) -> io::Result<Message> {
    decode_limited(bytes, MAX_MSG_BYTES)
}

// ---------------------------------------------------------------- frame tag 6 / 7

/// Isi frame tag 6 (`Msg`): satu pesan terenkode, <= [`MAX_INLINE_MSG_BYTES`].
/// Galat bila lebih besar (kirim lewat [`PartWriter`]).
///
/// Memanggil [`Message::validate`] lebih dulu (galat `InvalidInput`).
pub fn encode_msg_frame(msg: &Message) -> io::Result<Vec<u8>> {
    msg.validate()?;
    let bytes = encode(msg);
    if bytes.len() > MAX_INLINE_MSG_BYTES {
        return Err(invalid(format!(
            "message {} bytes exceeds inline limit {MAX_INLINE_MSG_BYTES}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

/// Isi frame tag 6; menolak > [`MAX_INLINE_MSG_BYTES`] sebelum decode.
pub fn decode_msg_frame(body: &[u8]) -> io::Result<Message> {
    decode_limited(body, MAX_INLINE_MSG_BYTES)
}

/// Panjang kepala frame `Part`: aliran, indeks, panjang_total (u32 BE masing-masing).
pub const PART_HEADER_BYTES: usize = 12;

/// Isi frame tag 7 yang sudah dipisah.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartFrame<'a> {
    pub stream: u32,
    pub index: u32,
    pub total_len: u32,
    pub chunk: &'a [u8],
}

/// Susun isi frame tag 7. Galat bila `chunk` kosong atau > [`MAX_PART_BYTES`].
pub fn encode_part(stream: u32, index: u32, total_len: u32, chunk: &[u8]) -> io::Result<Vec<u8>> {
    if chunk.is_empty() || chunk.len() > MAX_PART_BYTES {
        return Err(invalid("part chunk size out of range"));
    }
    let mut out = Vec::with_capacity(PART_HEADER_BYTES + chunk.len());
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(chunk);
    Ok(out)
}

/// Pisahkan isi frame tag 7. Menolak kepala terpotong, potongan kosong, dan
/// potongan > [`MAX_PART_BYTES`].
pub fn decode_part(body: &[u8]) -> io::Result<PartFrame<'_>> {
    if body.len() <= PART_HEADER_BYTES {
        return Err(invalid("part frame too short"));
    }
    let word = |i: usize| u32::from_be_bytes(body[i..i + 4].try_into().expect("4 bytes"));
    let chunk = &body[PART_HEADER_BYTES..];
    if chunk.len() > MAX_PART_BYTES {
        return Err(invalid("part chunk exceeds MAX_PART_BYTES"));
    }
    Ok(PartFrame {
        stream: word(0),
        index: word(4),
        total_len: word(8),
        chunk,
    })
}

/// Memecah satu `Message` terenkode menjadi isi frame tag 7 berurutan
/// (indeks 0, 1, 2, ...). Iterator menghasilkan `Vec<u8>` siap dibungkus frame.
///
/// `new` menolak: pesan yang `!allowed_in_part()`, hasil encode kosong atau
/// lebih dari [`MAX_MSG_BYTES`] (mis. `TransferDone` 10.000 entri dengan `renamed`
/// terpanjang), ukuran potongan 0 atau > [`MAX_PART_BYTES`], dan pesan yang gagal
/// [`Message::validate`] (`InvalidInput`).
#[derive(Debug)]
pub struct PartWriter {
    stream: u32,
    data: Vec<u8>,
    chunk: usize,
    offset: usize,
    index: u32,
}

impl PartWriter {
    /// Potongan [`MAX_PART_BYTES`] (rute cepat).
    pub fn new(stream: u32, msg: &Message) -> io::Result<Self> {
        Self::with_chunk(stream, msg, MAX_PART_BYTES)
    }

    /// Rute lambat: [`MAX_PART_BYTES_SLOW`].
    pub fn new_slow(stream: u32, msg: &Message) -> io::Result<Self> {
        Self::with_chunk(stream, msg, MAX_PART_BYTES_SLOW)
    }

    pub fn with_chunk(stream: u32, msg: &Message, chunk: usize) -> io::Result<Self> {
        if chunk == 0 || chunk > MAX_PART_BYTES {
            return Err(invalid("part chunk size out of range"));
        }
        if !msg.allowed_in_part() {
            return Err(invalid("message kind is not allowed in Part"));
        }
        msg.validate()?;
        Self::from_validated(stream, encode(msg), chunk)
    }

    /// Payload yang sudah divalidasi dan boleh dikirim sebagai `Part`.
    /// Pemanggil sudah memeriksa ukuran potongan.
    pub(crate) fn from_validated(stream: u32, data: Vec<u8>, chunk: usize) -> io::Result<Self> {
        debug_assert!((1..=MAX_PART_BYTES).contains(&chunk));
        if data.is_empty() || data.len() > MAX_MSG_BYTES {
            return Err(invalid(format!(
                "message {} bytes exceeds MAX_MSG_BYTES {MAX_MSG_BYTES}",
                data.len()
            )));
        }
        Ok(Self {
            stream,
            data,
            chunk,
            offset: 0,
            index: 0,
        })
    }

    /// Panjang total pesan terenkode.
    pub fn total_len(&self) -> usize {
        self.data.len()
    }
}

impl Iterator for PartWriter {
    type Item = Vec<u8>;
    fn next(&mut self) -> Option<Vec<u8>> {
        if self.offset >= self.data.len() {
            return None;
        }
        let end = (self.offset + self.chunk).min(self.data.len());
        // total <= MAX_MSG_BYTES < u32::MAX; chunk valid: encode_part tak gagal.
        let frame = encode_part(
            self.stream,
            self.index,
            self.data.len() as u32,
            &self.data[self.offset..end],
        )
        .expect("chunk validated in constructor");
        self.offset = end;
        self.index += 1;
        Some(frame)
    }
}

#[derive(Debug)]
struct PartStream {
    total: usize,
    next_index: u32,
    buf: Vec<u8>,
}

/// Perakit `Part` untuk SATU koneksi (aliran serentak dibatasi per koneksi).
///
/// `push(body)` menerima isi frame tag 7 dan mengembalikan `Ok(Some(msg))` saat
/// pesan lengkap, `Ok(None)` bila masih menunggu. Semua galat `InvalidData`
/// dan merupakan pelanggaran protokol: pemanggil menutup koneksi. Aturan:
/// - potongan pertama sebuah aliran harus berindeks 0; lalu berurutan tepat
///   (+1); indeks lompat, ulang, atau mundur ditolak;
/// - `panjang_total` 0 atau > [`MAX_MSG_BYTES`] ditolak, dan harus sama di semua
///   potongan aliran itu;
/// - aliran baru ketika sudah ada [`MAX_PART_STREAMS`] aliran terbuka ditolak;
/// - total byte yang tiba tidak boleh melebihi `panjang_total`; saat sama,
///   pesan didecode (`decode`, batas bidang berlaku) dan aliran ditutup (id
///   boleh dipakai ulang);
/// - memori hanya bertambah sesuai potongan yang benar-benar tiba (tidak
///   pernah `with_capacity(panjang_total)`);
/// - pesan yang `!allowed_in_part()` ditolak.
#[derive(Debug, Default)]
pub struct PartReader {
    streams: std::collections::HashMap<u32, PartStream>,
}

impl PartReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Jumlah aliran yang sedang terbuka.
    pub fn open_streams(&self) -> usize {
        self.streams.len()
    }

    pub fn push(&mut self, body: &[u8]) -> io::Result<Option<Message>> {
        let part = decode_part(body)?;
        let total = part.total_len as usize;
        if total == 0 || total > MAX_MSG_BYTES {
            return Err(invalid("part total length out of range"));
        }
        if !self.streams.contains_key(&part.stream) {
            if self.streams.len() >= MAX_PART_STREAMS {
                return Err(invalid("too many concurrent part streams"));
            }
            if part.index != 0 {
                return Err(invalid("first part of a stream must have index 0"));
            }
            self.streams.insert(
                part.stream,
                PartStream {
                    total,
                    next_index: 0,
                    buf: Vec::new(),
                },
            );
        }
        let st = self.streams.get_mut(&part.stream).expect("inserted above");
        let fail = |this: &mut Self, why: &str| {
            this.streams.remove(&part.stream);
            Err(invalid(why.to_owned()))
        };
        if st.total != total {
            return fail(self, "part total length changed within a stream");
        }
        if part.index != st.next_index {
            return fail(self, "part out of order");
        }
        if st.buf.len() + part.chunk.len() > st.total {
            return fail(self, "part data exceeds declared total length");
        }
        st.buf.extend_from_slice(part.chunk);
        st.next_index += 1;
        if st.buf.len() < st.total {
            return Ok(None);
        }
        let done = self.streams.remove(&part.stream).expect("present");
        let msg = decode(&done.buf)?;
        if !msg.allowed_in_part() {
            return Err(invalid("message kind is not allowed in Part"));
        }
        Ok(Some(msg))
    }
}

// ---------------------------------------------------------------- tipe kontrak beku

/// Kelas rute: parameter lease, ukuran `Part`, batas file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteClass {
    Fast,
    Slow,
}

/// Batas operasional engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Ukuran maksimum satu file di rute cepat (LAN/loopback).
    pub max_file_bytes_fast: u64,
    /// Ukuran maksimum satu file di rute lambat (Tailscale relay, BLE); awal 5 MiB.
    pub max_file_bytes_slow: u64,
    /// Transfer bersamaan: 2.
    pub max_concurrent_transfers: u32,
    /// Kuota cache privat clipboard-file: 2 GiB.
    pub cache_quota_bytes: u64,
    /// Staging transfer `Suspended` dipertahankan (detik): 120.
    pub suspend_retain_secs: u64,
    /// Teks clipboard maksimum (byte).
    pub max_clip_text_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes_fast: 64 * 1024 * 1024 * 1024,
            max_file_bytes_slow: 5 * 1024 * 1024,
            max_concurrent_transfers: 2,
            cache_quota_bytes: 2 * 1024 * 1024 * 1024,
            suspend_retain_secs: 120,
            max_clip_text_bytes: 1024 * 1024,
        }
    }
}

impl Limits {
    pub fn max_file_bytes(&self, class: RouteClass) -> u64 {
        match class {
            RouteClass::Fast => self.max_file_bytes_fast,
            RouteClass::Slow => self.max_file_bytes_slow,
        }
    }
}

/// Masa lease, heartbeat, tenggat grant.
pub type LeaseTiming = (Duration, Duration, Duration);

/// LAN/loopback: 750 ms, 200 ms, 500 ms.
pub const LEASE_FAST_DEFAULT: LeaseTiming = (
    Duration::from_millis(750),
    Duration::from_millis(200),
    Duration::from_millis(500),
);
/// Rute lambat: 1500 ms, 400 ms, 1500 ms.
pub const LEASE_SLOW_DEFAULT: LeaseTiming = (
    Duration::from_millis(1500),
    Duration::from_millis(400),
    Duration::from_millis(1500),
);

/// Jenis rute aktif ke peer (penentu [`RouteClass`], D-04). IPC:
/// `"lan" | "tailscale" | "ble" | "loopback"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    Lan,
    Tailscale,
    Ble,
    Loopback,
}

// ---------------------------------------------------------------- fokus

/// Status fokus router dan fokus bagi kait (`SharingHooks`). Tidak
/// melintasi IPC; tampilan IPC-nya `engine::api::FocusState`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusView {
    Local,
    Peer(DeviceId),
    Broadcast { members: Vec<DeviceId> },
}

/// Sasaran perintah fokus (`EngineCommand::Focus`, masukan router). IPC:
/// `{ "type": "local" }` atau `{ "type": "peer", "peer": "<hex>" }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "peer", rename_all = "snake_case")]
pub enum FocusTarget {
    Local,
    // `layout_doc::hexid` (id32, id32_opt, id32_vec, id32_set, id32_map) = kontrak beku K-5/K-6.
    Peer(#[serde(with = "crate::layout_doc::hexid::id32")] DeviceId),
}

// ---------------------------------------------------------------- tag kawat

/// Tag frame (byte pertama tiap frame koneksi kendali, K-1). Ruang angka 1-7;
/// BERBEDA dari [`InputKind`] (jenis muatan input, 0-6).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameTag {
    Grant = 1,
    Challenge = 2,
    Response = 3,
    Input = 4,
    End = 5,
    /// Ditangani `Msg` (satu pesan terenkode), lihat [`encode_msg_frame`].
    Msg = 6,
    /// Ditangani `Part` (potongan pesan besar), lihat [`encode_part`].
    Part = 7,
}

impl FrameTag {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for FrameTag {
    /// Nilai byte yang tak dikenal.
    type Error = u8;
    fn try_from(v: u8) -> Result<Self, u8> {
        Ok(match v {
            1 => Self::Grant,
            2 => Self::Challenge,
            3 => Self::Response,
            4 => Self::Input,
            5 => Self::End,
            6 => Self::Msg,
            7 => Self::Part,
            other => return Err(other),
        })
    }
}

/// Jenis muatan frame `Input` (byte pertama muatan, K-1). Ruang angka 0-6;
/// BERBEDA dari [`FrameTag`] (tag frame, 1-7).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    KeyDown = 0,
    KeyUp = 1,
    ButtonDown = 2,
    ButtonUp = 3,
    Motion = 4,
    Scroll = 5,
    MoveTo = 6,
}

impl InputKind {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for InputKind {
    /// Nilai byte yang tak dikenal.
    type Error = u8;
    fn try_from(v: u8) -> Result<Self, u8> {
        Ok(match v {
            0 => Self::KeyDown,
            1 => Self::KeyUp,
            2 => Self::ButtonDown,
            3 => Self::ButtonUp,
            4 => Self::Motion,
            5 => Self::Scroll,
            6 => Self::MoveTo,
            other => return Err(other),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(i: usize) -> MonitorInfo {
        MonitorInfo {
            id: format!("mon-{i}"),
            x: -1920 + i as i32,
            y: 0,
            w: 1920,
            h: 1080,
            scale_milli: 2000,
            primary: i == 0,
        }
    }

    fn origin() -> Origin {
        Origin {
            id: [3; 32],
            name: "meja".into(),
        }
    }

    /// Satu contoh untuk SETIAP varian `Message` (29), urut sesuai deklarasi.
    pub(crate) fn samples() -> Vec<Message> {
        vec![
            Message::Hello {
                version: PROTO_VERSION,
                name: "n".repeat(MAX_NAME_BYTES),
                os: Os::Linux,
                caps: Caps::CONTROL_TARGET | Caps::CLIP_TEXT | Caps::DRAG_TARGET,
                controller: true,
                monitors: (0..MAX_MONITORS).map(mon).collect(),
                perms: Perms {
                    control: true,
                    files_receive: true,
                    ..Perms::default()
                },
                receive_label: "Unduhan".into(),
            },
            Message::MonitorsChanged {
                monitors: vec![mon(0), mon(1)],
            },
            Message::PermsChanged {
                perms: Perms::default(),
            },
            Message::Roster {
                peers: vec![RosterEntry {
                    id: [1; 32],
                    name: "a".into(),
                    files_receive: true,
                    receive_label: "b".into(),
                }],
            },
            Message::Ping { n: 1 },
            Message::Pong { n: u32::MAX },
            Message::Bye {
                why: ByeReason::Shutdown,
            },
            Message::LeaseRequest {
                purpose: LeasePurpose::Broadcast { monitor: 7 },
            },
            Message::LeaseDenied {
                why: DenyReason::Unsupported,
            },
            Message::LeaseEnded {
                id: [5; 16],
                why: EndReason::Expired,
            },
            Message::Identify {
                secs: 3,
                labels: vec![(0, 1), (1, 2)],
            },
            Message::ClipAnnounce {
                version: 9,
                kind: ClipKind::Files {
                    count: 2,
                    total: 1 << 40,
                },
            },
            Message::ClipFetch { version: 10 },
            Message::ClipData {
                version: 11,
                text: "halo \u{1F600}".into(),
            },
            Message::ClipOffer {
                version: 12,
                origin: origin(),
                explicit: true,
                payload: ClipPayload::Text("teks".into()),
            },
            Message::ClipResult {
                version: 13,
                applied: false,
            },
            Message::TransferRequest {
                offer: [1; 16],
                version: 14,
                destination: [2; 32],
            },
            Message::TransferOffer {
                offer: [1; 16],
                origin: origin(),
                destination: [2; 32],
                purpose: Purpose::Clipboard,
                entries: vec![
                    EntryWire {
                        path: "a/b.txt".into(),
                        kind: EntryKindWire::File,
                        size: 5,
                    },
                    EntryWire {
                        path: "a".into(),
                        kind: EntryKindWire::Directory,
                        size: 0,
                    },
                ],
                hashes: vec![[8; 32]],
            },
            Message::TransferAnswer {
                offer: [1; 16],
                accept: false,
                resume: Some((3, 99)),
                why: Some(RejectReason::NoSpace),
            },
            Message::TransferCancel {
                offer: [1; 16],
                why: CancelReason::VerifyFailed,
            },
            Message::TransferVerified { offer: [1; 16] },
            Message::TransferDone {
                offer: [1; 16],
                entries: vec![
                    (
                        0,
                        EntryOutcome::Published {
                            renamed: Some("x".repeat(MAX_RENAMED_BYTES)),
                        },
                    ),
                    (1, EntryOutcome::Published { renamed: None }),
                    (2, EntryOutcome::Skipped),
                    (3, EntryOutcome::Failed),
                ],
            },
            Message::DragBegin { offer: [1; 16] },
            Message::DragEnd {
                offer: [1; 16],
                dropped: true,
            },
            Message::LayoutSync {
                revision: 2,
                updated_at_ms: 1_700_000_000_000,
                origin: [1; 32],
                auto: false,
                devices: vec![LayoutDeviceWire {
                    device: [1; 32],
                    x: 0,
                    y: 0,
                    monitors: vec![LayoutMonitorWire {
                        id: "m0".into(),
                        x: 0,
                        y: 0,
                        w: 1920,
                        h: 1080,
                    }],
                }],
                unplaced: vec![[2; 32]],
                unplaced_monitors: vec![UnplacedMonitorWire {
                    device: [2; 32],
                    id: "ext".into(),
                }],
            },
            Message::ClipPrepareProgress {
                offer: [1; 16],
                entries_seen: 1,
                bytes_hashed: 100,
            },
            Message::Holder {
                holder: Some([4; 32]),
                epoch: u64::MAX,
            },
            Message::PeerMetadata {
                name: "Office".into(),
                receive_label: "Downloads".into(),
            },
            Message::FolderDrag {
                offer: [3; 16],
                event: FolderGesture::Enter {
                    monitor: "left".into(),
                    count: 2,
                    x: 0,
                    y: 32768,
                },
            },
        ]
    }

    fn big_done(n: usize) -> Message {
        Message::TransferDone {
            offer: [1; 16],
            entries: (0..n as u32)
                .map(|i| (i, EntryOutcome::Published { renamed: None }))
                .collect(),
        }
    }

    #[test]
    fn ws4_k2_wire_legacy_and_progress() {
        let offer = [7; 16];
        let request = Message::TransferRequest {
            offer,
            version: 3,
            destination: [8; 32],
        };
        let old = [vec![16], offer.to_vec(), vec![3], vec![8; 32]].concat();
        assert_eq!(postcard::to_stdvec(&request).unwrap(), old);
        assert_eq!(postcard::from_bytes::<Message>(&old).unwrap(), request);
        let clip = Message::ClipOffer {
            version: 9,
            origin: Origin {
                id: [3; 32],
                name: "a".into(),
            },
            explicit: true,
            payload: ClipPayload::Files { offer },
        };
        let old_clip = [
            vec![14, 9],
            vec![3; 32],
            vec![1, b'a', 1, 1],
            offer.to_vec(),
        ]
        .concat();
        assert_eq!(encode(&clip), old_clip);
        assert_eq!(decode(&old_clip).unwrap(), clip);
        let old_hello = [0, 2, 1, b'a', 2, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let hello = Message::Hello {
            version: 2,
            name: "a".into(),
            os: Os::Linux,
            caps: Caps::CLIP_FILES,
            controller: false,
            monitors: vec![],
            perms: Perms::default(),
            receive_label: String::new(),
        };
        assert_eq!(encode(&hello), old_hello);
        assert_eq!(decode(&old_hello).unwrap(), hello);
        // The legacy decoder reads Caps as a u32 and retains unknown bits.
        let mut hello = samples().remove(0);
        if let Message::Hello { caps, .. } = &mut hello {
            *caps = Caps::from_bits_retain((1 << 31) | Caps::CLIP_FILES.bits());
        }
        assert_eq!(decode(&encode(&hello)).unwrap(), hello);
        let result = Message::ClipResult {
            version: 3,
            applied: false,
        };
        assert_eq!(encode(&result), [15, 3, 0]);
        let cancel = Message::TransferCancel {
            offer,
            why: CancelReason::User,
        };
        assert_eq!(
            encode(&cancel),
            [vec![19], offer.to_vec(), vec![0]].concat()
        );
        let progress = Message::ClipPrepareProgress {
            offer,
            entries_seen: 1,
            bytes_hashed: 10,
        };
        assert_eq!(progress.priority(), Priority::Normal);
    }

    #[test]
    fn metadata_obeys_the_same_limits_as_hello() {
        for (name, receive_label) in [
            ("a".repeat(MAX_NAME_BYTES + 1), String::new()),
            (String::new(), "b".repeat(MAX_LABEL_BYTES + 1)),
        ] {
            let msg = Message::PeerMetadata {
                name,
                receive_label,
            };
            assert!(msg.validate().is_err());
            assert!(decode(&encode(&msg)).is_err());
        }
    }

    #[test]
    fn samples_cover_all_variants() {
        // indeks varian postcard = byte pertama untuk varian < 128
        let idx: Vec<u8> = samples().iter().map(|m| encode(m)[0]).collect();
        assert_eq!(idx, (0..29).collect::<Vec<u8>>());
    }

    #[test]
    fn roundtrip_all_variants() {
        for m in samples() {
            let b = encode(&m);
            assert_eq!(decode(&b).unwrap(), m, "{m:?}");
        }
    }

    #[test]
    fn inline_samples_fit_in_frame() {
        for m in samples() {
            let f = encode_msg_frame(&m).unwrap();
            assert_eq!(decode_msg_frame(&f).unwrap(), m);
        }
    }

    #[test]
    fn every_truncation_rejected_without_panic() {
        for m in samples() {
            let b = encode(&m);
            for n in 0..b.len() {
                assert!(decode(&b[..n]).is_err(), "{m:?} prefix {n}/{}", b.len());
            }
        }
    }

    #[test]
    fn trailing_bytes_rejected() {
        for m in samples() {
            let mut b = encode(&m);
            b.push(0);
            assert!(decode(&b).is_err(), "{m:?}");
        }
    }

    #[test]
    fn unknown_variant_rejected() {
        assert!(decode(&[25]).is_err());
        assert!(decode(&[127]).is_err());
        assert!(decode(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]).is_err());
        assert!(decode(&[]).is_err());
        // enum bersarang tak dikenal: Bye { why = 99 }
        assert!(decode(&[6, 99]).is_err());
    }

    #[test]
    fn input_over_max_msg_rejected() {
        assert!(decode(&vec![4u8; MAX_MSG_BYTES + 1]).is_err());
    }

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    /// Roster (varian 3) dengan prefiks jumlah `n` lalu `pad` byte nol.
    fn roster_with_count(n: u64, pad: usize) -> Vec<u8> {
        let mut b = vec![3u8];
        varint(n, &mut b);
        b.resize(b.len() + pad, 0);
        b
    }

    #[test]
    fn fake_huge_collection_counts_rejected() {
        for n in [
            u32::MAX as u64,
            u64::MAX >> 1,
            1 << 40,
            MAX_ROSTER as u64 + 1,
        ] {
            assert!(decode(&roster_with_count(n, 64)).is_err(), "n={n}");
            assert!(decode(&roster_with_count(n, 0)).is_err(), "n={n}");
        }
        // Di batas dan sisa byte nol: ditolak karena elemen tak valid/terpotong, bukan panik
        assert!(decode(&roster_with_count(MAX_ROSTER as u64, 10)).is_err());
    }

    #[test]
    fn collection_just_over_limit_with_enough_bytes_rejected() {
        let mut b = vec![3u8];
        varint(MAX_ROSTER as u64 + 1, &mut b);
        b.resize(b.len() + 1_000_000, 0);
        assert!(decode(&b).is_err());
    }

    #[test]
    fn collection_exactly_at_limit_ok() {
        let peers: Vec<RosterEntry> = (0..MAX_ROSTER)
            .map(|i| RosterEntry {
                id: [i as u8; 32],
                name: "n".into(),
                files_receive: false,
                receive_label: String::new(),
            })
            .collect();
        let m = Message::Roster { peers };
        assert_eq!(decode(&encode(&m)).unwrap(), m);
        let m = Message::Hello {
            version: 2,
            name: String::new(),
            os: Os::Macos,
            caps: Caps::empty(),
            controller: false,
            monitors: (0..MAX_MONITORS + 1).map(mon).collect(),
            perms: Perms::default(),
            receive_label: String::new(),
        };
        assert!(decode(&encode(&m)).is_err());
    }

    #[test]
    fn field_limits_enforced() {
        let hello = |name: String, label: String| Message::Hello {
            version: 2,
            name,
            os: Os::Windows,
            caps: Caps::empty(),
            controller: false,
            monitors: vec![],
            perms: Perms::default(),
            receive_label: label,
        };
        assert!(decode(&encode(&hello("a".repeat(63), "b".repeat(63)))).is_ok());
        assert!(decode(&encode(&hello("a".repeat(64), String::new()))).is_err());
        assert!(decode(&encode(&hello(String::new(), "b".repeat(64)))).is_err());
        // id monitor 65
        let mut m = mon(0);
        m.id = "i".repeat(65);
        assert!(decode(&encode(&Message::MonitorsChanged { monitors: vec![m] })).is_err());
        // teks clipboard di batas / di atas
        let clip = |n: usize| Message::ClipData {
            version: 1,
            text: "t".repeat(n),
        };
        assert!(decode(&encode(&clip(MAX_CLIP_TEXT_BYTES))).is_ok());
        assert!(decode(&encode(&clip(MAX_CLIP_TEXT_BYTES + 1))).is_err());
        // renamed 256
        let done = |r: usize| Message::TransferDone {
            offer: [0; 16],
            entries: vec![(
                0,
                EntryOutcome::Published {
                    renamed: Some("r".repeat(r)),
                },
            )],
        };
        assert!(decode(&encode(&done(255))).is_ok());
        assert!(decode(&encode(&done(256))).is_err());
        // path 4097
        let offer = |p: usize| Message::TransferOffer {
            offer: [0; 16],
            origin: origin(),
            destination: [0; 32],
            purpose: Purpose::Drop,
            entries: vec![EntryWire {
                path: "p".repeat(p),
                kind: EntryKindWire::File,
                size: 0,
            }],
            hashes: vec![],
        };
        assert!(decode(&encode(&offer(4096))).is_ok());
        assert!(decode(&encode(&offer(4097))).is_err());
        // origin.name 64
        let m = Message::ClipOffer {
            version: 1,
            origin: Origin {
                id: [0; 32],
                name: "o".repeat(64),
            },
            explicit: false,
            payload: ClipPayload::Files { offer: [0; 16] },
        };
        assert!(decode(&encode(&m)).is_err());
        // identify > 32
        let m = Message::Identify {
            secs: 1,
            labels: (0..33).map(|i| (i, i)).collect(),
        };
        assert!(decode(&encode(&m)).is_err());
        // hashes / entries > 10000
        let m = Message::TransferOffer {
            offer: [0; 16],
            origin: origin(),
            destination: [0; 32],
            purpose: Purpose::Drop,
            entries: vec![],
            hashes: vec![[0; 32]; MAX_TRANSFER_ENTRIES + 1],
        };
        assert!(decode(&encode(&m)).is_err());
        assert!(decode(&encode(&big_done(MAX_TRANSFER_ENTRIES + 1))).is_err());
        assert!(decode(&encode(&big_done(MAX_TRANSFER_ENTRIES))).is_ok());
    }

    #[test]
    fn invalid_utf8_rejected() {
        // ClipData (13): version 0, len 2, bytes 0xFF 0xFE
        assert!(decode(&[13, 0, 2, 0xFF, 0xFE]).is_err());
    }

    #[test]
    fn truncated_element_rejected() {
        // Roster dengan 2 elemen terdeklarasi, hanya 1 lengkap
        let m = Message::Roster {
            peers: vec![
                RosterEntry {
                    id: [1; 32],
                    name: "a".into(),
                    files_receive: true,
                    receive_label: "b".into()
                };
                2
            ],
        };
        let b = encode(&m);
        let one = (b.len() - 2) / 2 + 2;
        assert!(decode(&b[..one + 10]).is_err());
    }

    #[test]
    fn caps_unknown_bits_behavior() {
        // Hello kosong: [0, ver=2, name len 0, os=0, caps=0, controller, monitors 0, ...]
        let m = Message::Hello {
            version: 2,
            name: String::new(),
            os: Os::Macos,
            caps: Caps::empty(),
            controller: false,
            monitors: vec![],
            perms: Perms::default(),
            receive_label: String::new(),
        };
        let mut b = encode(&m);
        assert_eq!(&b[..5], &[0, 2, 0, 0, 0]);
        let mut caps = Vec::new();
        varint(1 << 20, &mut caps); // bit tak dikenal
        b.splice(4..5, caps);
        // bitflags 2 mempertahankan bit tak dikenal (kompatibel ke depan).
        match decode(&b).unwrap() {
            Message::Hello { caps, .. } => assert_eq!(caps.bits(), 1 << 20),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn bounded_works_with_json_too() {
        // JSON tidak punya size_hint: harus tetap diterima di bawah batas dan
        // ditolak di atasnya.
        let ok = Message::Identify {
            secs: 1,
            labels: (0..32).map(|i| (i, i)).collect(),
        };
        let j = serde_json::to_string(&ok).unwrap();
        assert_eq!(serde_json::from_str::<Message>(&j).unwrap(), ok);
        let bad = Message::Identify {
            secs: 1,
            labels: (0..33).map(|i| (i, i)).collect(),
        };
        let j = serde_json::to_string(&bad).unwrap();
        assert!(serde_json::from_str::<Message>(&j).is_err());
        let long = Message::ClipData {
            version: 1,
            text: "é".repeat(10),
        };
        let j = serde_json::to_string(&long).unwrap();
        assert_eq!(serde_json::from_str::<Message>(&j).unwrap(), long);
        let j = serde_json::to_string(&Message::Roster { peers: vec![] }).unwrap();
        assert!(serde_json::from_str::<Message>(&j).is_ok());
    }

    #[test]
    fn priority_per_variant() {
        use Priority::*;
        let expect = [
            Normal, Normal, Normal, Normal, // Hello, MonitorsChanged, PermsChanged, Roster
            High, High, High, // Ping, Pong, Bye
            High, High, High,   // LeaseRequest, LeaseDenied, LeaseEnded
            Normal, // Identify
            Normal, Normal, Normal, Normal, Normal, // Clip*
            Normal, Normal, Normal, Normal, Normal, Normal, // Transfer*
            Normal, Normal, // Drag*
            Normal, // LayoutSync
            Normal, // ClipPrepareProgress
            High,   // Holder
            Normal, // PeerMetadata
            Normal, // FolderDrag
        ];
        let got: Vec<Priority> = samples().iter().map(|m| m.priority()).collect();
        assert_eq!(got, expect);
    }

    #[test]
    fn allowed_in_part_set() {
        let ok: Vec<u8> = samples()
            .iter()
            .filter(|m| m.allowed_in_part())
            .map(|m| encode(m)[0])
            .collect();
        assert_eq!(ok, vec![3, 13, 14, 17, 21, 24]);
    }

    // ------------------------------------------------------------ frame Msg / Part

    #[test]
    fn msg_frame_over_16k_rejected() {
        let m = Message::ClipData {
            version: 1,
            text: "x".repeat(MAX_INLINE_MSG_BYTES),
        };
        assert!(encode_msg_frame(&m).is_err());
        let b = encode(&m);
        assert!(b.len() > MAX_INLINE_MSG_BYTES);
        assert!(decode_msg_frame(&b).is_err());
        // tepat di batas diterima
        let mut bytes = encode(&Message::ClipData {
            version: 1,
            text: String::new(),
        });
        assert!(bytes.len() < MAX_INLINE_MSG_BYTES);
        let m = Message::ClipData {
            version: 1,
            text: "x".repeat(MAX_INLINE_MSG_BYTES - 4),
        };
        bytes = encode(&m);
        assert_eq!(bytes.len(), MAX_INLINE_MSG_BYTES);
        assert!(decode_msg_frame(&bytes).is_ok());
    }

    fn through_parts(m: &Message, chunk: usize) -> Message {
        let w = PartWriter::with_chunk(7, m, chunk).unwrap();
        let mut r = PartReader::new();
        let mut out = None;
        for f in w {
            assert!(f.len() <= PART_HEADER_BYTES + chunk);
            assert!(out.is_none());
            out = r.push(&f).unwrap();
        }
        assert_eq!(r.open_streams(), 0);
        out.expect("complete")
    }

    #[test]
    fn transfer_done_10000_via_parts() {
        let m = big_done(MAX_TRANSFER_ENTRIES);
        assert!(encode(&m).len() > MAX_INLINE_MSG_BYTES);
        for chunk in [MAX_PART_BYTES, MAX_PART_BYTES_SLOW, 1000, 1] {
            if chunk == 1 {
                continue; // terlalu banyak frame untuk uji unit
            }
            assert_eq!(through_parts(&m, chunk), m);
        }
    }

    #[test]
    fn all_part_kinds_roundtrip() {
        let big_text = Message::ClipData {
            version: 1,
            text: "é".repeat(MAX_CLIP_TEXT_BYTES / 2),
        };
        assert_eq!(through_parts(&big_text, MAX_PART_BYTES), big_text);
        for m in samples().into_iter().filter(|m| m.allowed_in_part()) {
            assert_eq!(through_parts(&m, 5), m);
        }
    }

    #[test]
    fn writer_rejects_bad_input() {
        assert!(PartWriter::new(1, &Message::Ping { n: 1 }).is_err());
        let m = big_done(1);
        assert!(PartWriter::with_chunk(1, &m, 0).is_err());
        assert!(PartWriter::with_chunk(1, &m, MAX_PART_BYTES + 1).is_err());
        // melampaui MAX_MSG_BYTES: tes pesan 1 MiB teks x3 tidak mungkin (batas bidang);
        // pakai TransferOffer dengan 10.000 path 4096 byte.
        let huge = Message::TransferOffer {
            offer: [0; 16],
            origin: origin(),
            destination: [0; 32],
            purpose: Purpose::Drop,
            entries: vec![
                EntryWire {
                    path: "p".repeat(MAX_ENTRY_PATH_BYTES),
                    kind: EntryKindWire::File,
                    size: 0
                };
                MAX_TRANSFER_ENTRIES
            ],
            hashes: vec![],
        };
        assert!(PartWriter::new(1, &huge).is_err());
        let slow = PartWriter::new_slow(1, &big_done(5000)).unwrap();
        assert!(slow.map(|f| f.len() - PART_HEADER_BYTES).max().unwrap() <= MAX_PART_BYTES_SLOW);
    }

    #[test]
    fn worst_case_transfer_done_exceeds_msg_limit() {
        // 10.000 entri dengan renamed 255 byte melebihi MAX_MSG_BYTES; pengirim
        // memakai `transfer_done_bounded` (K-D1, diuji di tests/proto_bounds.rs).
        let m = Message::TransferDone {
            offer: [0; 16],
            entries: vec![
                (
                    u32::MAX,
                    EntryOutcome::Published {
                        renamed: Some("r".repeat(255))
                    }
                );
                MAX_TRANSFER_ENTRIES
            ],
        };
        assert!(encode(&m).len() > MAX_MSG_BYTES);
        assert!(PartWriter::new(1, &m).is_err());
        let Message::TransferDone { offer, entries } = m else {
            unreachable!()
        };
        let b = transfer_done_bounded(offer, entries);
        assert!(encode(&b).len() <= MAX_MSG_BYTES);
        assert!(PartWriter::new(1, &b).is_ok());
    }

    #[test]
    fn validate_accepts_all_samples() {
        for m in samples() {
            m.validate().unwrap();
        }
    }

    fn frame(stream: u32, index: u32, total: u32, chunk: &[u8]) -> Vec<u8> {
        encode_part(stream, index, total, chunk).unwrap()
    }

    #[test]
    fn part_frame_roundtrip_and_malformed() {
        let f = frame(1, 2, 3, b"abc");
        let p = decode_part(&f).unwrap();
        assert_eq!(
            (p.stream, p.index, p.total_len, p.chunk),
            (1, 2, 3, &b"abc"[..])
        );
        assert!(decode_part(&f[..PART_HEADER_BYTES]).is_err());
        assert!(decode_part(&[]).is_err());
        assert!(decode_part(&vec![0u8; PART_HEADER_BYTES + MAX_PART_BYTES + 1]).is_err());
        assert!(encode_part(0, 0, 1, &[]).is_err());
    }

    fn done_frames(stream: u32, n: usize, chunk: usize) -> Vec<Vec<u8>> {
        PartWriter::with_chunk(stream, &big_done(n), chunk)
            .unwrap()
            .collect()
    }

    #[test]
    fn out_of_order_parts_rejected() {
        let fr = done_frames(1, 2000, 1000);
        assert!(fr.len() > 3);
        // indeks lompat
        let mut r = PartReader::new();
        assert!(r.push(&fr[0]).unwrap().is_none());
        assert!(r.push(&fr[2]).is_err());
        // aliran baru tidak mulai dari 0
        let mut r = PartReader::new();
        assert!(r.push(&fr[1]).is_err());
        // ulang
        let mut r = PartReader::new();
        r.push(&fr[0]).unwrap();
        assert!(r.push(&fr[0]).is_err());
    }

    #[test]
    fn fifth_concurrent_stream_rejected() {
        let mut r = PartReader::new();
        for s in 0..MAX_PART_STREAMS as u32 {
            assert!(r.push(&done_frames(s, 2000, 1000)[0]).unwrap().is_none());
        }
        assert_eq!(r.open_streams(), MAX_PART_STREAMS);
        assert!(r.push(&done_frames(99, 2000, 1000)[0]).is_err());
        // aliran yang ada tetap bisa lanjut dan selesai; lalu slot bebas
        let fr = done_frames(0, 2000, 1000);
        let mut got = None;
        for f in &fr[1..] {
            got = r.push(f).unwrap();
        }
        assert_eq!(got, Some(big_done(2000)));
        assert_eq!(r.open_streams(), MAX_PART_STREAMS - 1);
        assert!(r.push(&done_frames(99, 2000, 1000)[0]).unwrap().is_none());
    }

    #[test]
    fn total_length_rules() {
        let mut r = PartReader::new();
        assert!(r
            .push(&frame(1, 0, MAX_MSG_BYTES as u32 + 1, b"x"))
            .is_err());
        assert!(r.push(&frame(1, 0, u32::MAX, b"x")).is_err());
        assert!(r.push(&frame(1, 0, 0, b"x")).is_err());
        assert_eq!(r.open_streams(), 0);
        // total berubah di tengah aliran
        let fr = done_frames(1, 2000, 1000);
        let p0 = decode_part(&fr[0]).unwrap();
        r.push(&fr[0]).unwrap();
        assert!(r.push(&frame(1, 1, p0.total_len + 1, &[0u8; 10])).is_err());
        // data melebihi total
        let mut r = PartReader::new();
        assert!(r.push(&frame(2, 0, 5, b"abcdef")).is_err());
    }

    #[test]
    fn claimed_total_does_not_preallocate() {
        let mut r = PartReader::new();
        r.push(&frame(1, 0, MAX_MSG_BYTES as u32, b"x")).unwrap();
        let st = r.streams.get(&1).unwrap();
        assert!(st.buf.capacity() < 1024, "cap={}", st.buf.capacity());
    }

    #[test]
    fn disallowed_message_via_part_rejected() {
        // Ping lewat Part: dirakit manual
        let bytes = encode(&Message::Ping { n: 5 });
        let mut r = PartReader::new();
        assert!(r.push(&frame(1, 0, bytes.len() as u32, &bytes)).is_err());
        assert_eq!(r.open_streams(), 0);
    }

    #[test]
    fn garbage_assembled_message_rejected() {
        let junk = vec![0xFFu8; 100];
        let mut r = PartReader::new();
        assert!(r.push(&frame(1, 0, 100, &junk)).is_err());
        // Roster valid dengan sisa byte
        let mut b = encode(&Message::Roster { peers: vec![] });
        b.push(0);
        assert!(r.push(&frame(2, 0, b.len() as u32, &b)).is_err());
    }

    #[test]
    fn stream_id_reusable_after_completion() {
        let m = Message::Roster { peers: vec![] };
        assert_eq!(through_parts(&m, 1), m);
        let mut r = PartReader::new();
        for _ in 0..3 {
            let mut out = None;
            for f in PartWriter::with_chunk(5, &m, 1).unwrap() {
                out = r.push(&f).unwrap();
            }
            assert_eq!(out, Some(m.clone()));
        }
    }

    #[test]
    fn frame_tag_and_input_kind_roundtrip() {
        for v in 1..=7u8 {
            assert_eq!(FrameTag::try_from(v).unwrap().as_u8(), v);
        }
        assert_eq!(FrameTag::try_from(0), Err(0));
        assert_eq!(FrameTag::try_from(8), Err(8));
        for v in 0..=6u8 {
            assert_eq!(InputKind::try_from(v).unwrap().as_u8(), v);
        }
        assert_eq!(InputKind::try_from(7), Err(7));
        assert_eq!(FrameTag::Msg.as_u8(), 6);
        assert_eq!(InputKind::MoveTo.as_u8(), 6);
    }

    #[test]
    fn route_class_limits_and_lease_defaults() {
        let l = Limits::default();
        assert_eq!(l.max_file_bytes(RouteClass::Fast), 64 * 1024 * 1024 * 1024);
        assert_eq!(l.max_file_bytes(RouteClass::Slow), 5 * 1024 * 1024);
        let ms = Duration::from_millis;
        assert_eq!(LEASE_FAST_DEFAULT, (ms(750), ms(200), ms(500)));
        assert_eq!(LEASE_SLOW_DEFAULT, (ms(1500), ms(400), ms(1500)));
        assert_eq!(
            serde_json::to_string(&RouteClass::Slow).unwrap(),
            "\"slow\""
        );
    }

    #[test]
    fn route_kind_and_focus_types_without_net() {
        assert_eq!(
            serde_json::to_string(&RouteKind::Tailscale).unwrap(),
            "\"tailscale\""
        );
        assert_eq!(
            serde_json::to_value(FocusTarget::Local).unwrap(),
            serde_json::json!({ "type": "local" })
        );
        let id = [0xabu8; 32];
        let v = serde_json::to_value(FocusTarget::Peer(id)).unwrap();
        assert_eq!(v["type"], "peer");
        assert_eq!(v["peer"], "ab".repeat(32));
        assert_eq!(
            serde_json::from_value::<FocusTarget>(v).unwrap(),
            FocusTarget::Peer(id)
        );
        let b = FocusView::Broadcast { members: vec![id] };
        assert_ne!(b, FocusView::Local);
        assert_eq!(FocusView::Peer(id), FocusView::Peer(id));
    }
}
