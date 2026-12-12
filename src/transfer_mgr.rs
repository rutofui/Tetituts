//! Manajer transfer tanpa I/O (sans-IO): mesin status K-4 `TransferState` untuk
//! tawaran file (K-2 `Transfer*`, D-13) dan token bucket D-21.
//!
//! Tidak ada jaringan, disk, thread, atau jam sistem di sini. Semua masukan
//! (pesan masuk, perintah pengguna, hasil pekerja, perubahan peer/izin, `now`)
//! lewat metode `TransferMgr`; semua keluaran berupa nilai [`Effect`] yang
//! dieksekusi pemanggil (kait `SharingHooks` WS-31, di thread engine). Rancangan
//! lengkap, tabel transisi, dan keputusan ada di `rincian/WS-15-C-mgr.md`.
//!
//! Peran sebuah tawaran:
//! - **Keluar** (kita pengirim): `send_files` -> [`Effect::BuildManifest`] ->
//!   `manifest_ready` -> `TransferOffer` -> `TransferAnswer` ->
//!   [`Effect::StartSend`] -> `TransferVerified` -> `TransferDone`.
//! - **Masuk** (kita penerima): `TransferOffer` -> validasi -> (terima otomatis
//!   atau `answer`) -> [`Effect::StartReceive`] -> `receiver_ready` ->
//!   `TransferAnswer` -> data -> `receive_complete` (`TransferVerified`) ->
//!   [`Effect::Publish`] -> `publish_finished` -> `TransferDone`.
//! - **Relay** (hub meneruskan B -> C): tidak dapat dilanjutkan.
//!
//! Otorisasi selalu terhadap peer koneksi; `origin` hanya tampilan.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::engine::api::{
    EngineEvent, EntryAction, EntryResult, PartialTransfer, TransferDirection, TransferState,
    TransferView,
};
use crate::proto::{
    transfer_done_bounded, CancelReason, DeviceId, EntryKindWire, EntryOutcome, EntryWire, Limits,
    Message, OfferId, Origin, Perms, Purpose, RejectReason, RouteClass,
};
use crate::transfer_manifest::{self, EntryKind, ManifestEntry, ValidatedManifest};
use crate::transfer_storage::{PublishAction, PublishOutcome};

/// Selang minimum antar event progres per tawaran (4 Hz).
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// Lama menunggu `TransferAnswer` (pengirim) atau keputusan pengguna (penerima).
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Time for a receiver to choose names for staged entries.
pub const CONFLICT_TIMEOUT: Duration = Duration::from_secs(300);
/// Antrean lokal `SendFiles` yang menunggu slot (di luar 2 transfer aktif).
pub const MAX_QUEUED: usize = 16;
/// Tawaran masuk yang menunggu keputusan pengguna sekaligus.
pub const MAX_PENDING_PROMPTS: usize = 8;
/// Percobaan ulang otomatis pengirim saat hanya kanal data yang putus.
pub const MAX_DATA_RETRIES: u32 = 5;
/// Lama transfer berstatus akhir tetap tampil di `views()`.
pub const VIEW_RETAIN: Duration = Duration::from_secs(600);
/// Batas catatan tawaran masuk/relay per peer (termasuk yang sudah berakhir).
/// Bila penuh, catatan berakhir tertua milik peer itu digusur; bila semuanya
/// masih aktif, tawaran baru ditolak `Busy`.
pub const MAX_XFERS_PER_PEER: usize = 32;
/// Laju awal token bucket D-21 (byte/detik); diukur ulang di L-14.
pub const DEFAULT_RATE_BYTES_PER_SEC: u64 = 8 * 1024 * 1024;
/// Burst bawaan token bucket (125 ms pada laju awal).
pub const DEFAULT_BURST_BYTES: u64 = 1024 * 1024;

// ------------------------------------------------------------ token bucket

/// Token bucket murni: membatasi laju pengirim data ke peer yang
/// lease-nya aktif agar input tetap responsif. `now` disuntikkan.
///
/// Model reservasi: `reserve` langsung mengambil `n` token (boleh berutang) dan
/// mengembalikan berapa lama pemanggil harus menunggu sebelum menulis `n` byte.
#[derive(Clone, Debug)]
pub struct TokenBucket {
    rate: u64,
    burst: u64,
    tokens: f64,
    last: Option<Instant>,
}

impl Default for TokenBucket {
    fn default() -> Self {
        Self::new(DEFAULT_RATE_BYTES_PER_SEC, DEFAULT_BURST_BYTES)
    }
}

impl TokenBucket {
    /// `rate` byte/detik dan `burst` byte (keduanya minimum 1). Mulai penuh.
    pub fn new(rate: u64, burst: u64) -> Self {
        let (rate, burst) = (rate.max(1), burst.max(1));
        TokenBucket {
            rate,
            burst,
            tokens: burst as f64,
            last: None,
        }
    }

    /// Laju (byte/detik).
    pub fn rate(&self) -> u64 {
        self.rate
    }

    /// Kapasitas burst (byte).
    pub fn burst(&self) -> u64 {
        self.burst
    }

    /// Mengambil `n` byte pada `now`. `limited == false` (peer tanpa lease
    /// aktif) tidak membatasi: selalu `Duration::ZERO` dan bucket diisi penuh.
    /// Selain itu mengembalikan lama menunggu sebelum `n` byte boleh ditulis
    /// (nol bila token cukup). `n` > `burst` sah: hasilnya menunggu lebih lama.
    pub fn reserve(&mut self, now: Instant, n: u64, limited: bool) -> Duration {
        if !limited {
            self.tokens = self.burst as f64;
            self.last = Some(now);
            return Duration::ZERO;
        }
        if let Some(last) = self.last {
            if now > last {
                let elapsed = now.duration_since(last).as_secs_f64();
                self.tokens = (self.tokens + elapsed * self.rate as f64).min(self.burst as f64);
                self.last = Some(now);
            }
        } else {
            self.last = Some(now);
        }
        self.tokens -= n as f64;
        if self.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-self.tokens / self.rate as f64)
        }
    }
}

// ------------------------------------------------------------ tipe publik

/// Keadaan peer yang dimasukkan pemanggil lewat [`TransferMgr::set_peer`].
#[derive(Clone, Debug)]
pub struct PeerEnv {
    /// Sesi kendali ke peer hidup.
    pub connected: bool,
    /// Izin yang SAYA berikan ke peer ini (`files_send`: saya boleh mengirim
    /// ke peer; `files_receive`: saya mau menerima dari peer).
    pub perms: Perms,
    /// Kelas rute aktif ke peer (penentu `Limits::max_file_bytes`).
    pub route: RouteClass,
    /// Peer adalah pengendali (hub) bagi perangkat ini. Hanya pengendali boleh
    /// mengirim `origin` selain dirinya.
    pub peer_is_controller: bool,
    /// Lease peer aktif: token bucket D-21 berlaku untuk pengiriman ke peer ini.
    pub lease_active: bool,
}

/// Bendera bersama antara mgr dan pekerja satu tawaran (bukan I/O).
#[derive(Clone, Debug)]
pub struct JobFlags {
    /// Dipasang mgr saat batal/cabut/kedaluwarsa; `authorize` pekerja gagal.
    pub cancel: Arc<AtomicBool>,
    /// Token bucket D-21 berlaku saat true (lease peer tujuan aktif).
    pub throttle: Arc<AtomicBool>,
    /// Generasi percobaan tawaran ini (mulai 1; naik tiap `renew_flags`, yaitu
    /// saat tawaran dilanjutkan/ditangguhkan/dikirim ulang). Pekerja WAJIB
    /// melaporkan `flags.attempt` milik Effect yang memulainya di setiap laporan
    /// (`receiver_ready`, `progress`, `receive_complete`, `data_failed`); laporan
    /// dengan generasi lain dianggap basi dan diabaikan tanpa mengubah state.
    pub attempt: u64,
}

impl JobFlags {
    fn new(throttle: bool) -> Self {
        JobFlags {
            cancel: Arc::new(AtomicBool::new(false)),
            throttle: Arc::new(AtomicBool::new(throttle)),
            attempt: 1,
        }
    }
    /// Pekerja diminta berhenti.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    /// Token bucket berlaku sekarang.
    pub fn is_throttled(&self) -> bool {
        self.throttle.load(Ordering::SeqCst)
    }
}

/// Hasil pekerja `build_manifest` untuk [`TransferMgr::manifest_ready`].
#[derive(Debug)]
pub enum ManifestOutcome {
    /// Manifest tervalidasi dan hash tiap berkas (urutan berkas di manifest).
    Ready {
        /// Manifest tervalidasi.
        manifest: ValidatedManifest,
        /// SHA-256 satu per berkas (termasuk berkas kosong).
        hashes: Vec<[u8; 32]>,
    },
    /// Sumber berubah di antara pemindaian dan hash.
    SourceChanged,
    /// Galat lain (teks untuk UI).
    Failed(String),
}

/// Kegagalan pekerja data untuk [`TransferMgr::data_failed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataFailure {
    /// Koneksi data putus; dapat dipulihkan pada transfer langsung.
    Disconnected,
    /// Berkas sumber berubah (identitas tidak cocok dengan manifest).
    SourceChanged,
    /// Hash/ukuran tidak cocok di penerima.
    VerifyFailed,
    /// Galat tak dapat dipulihkan.
    Fatal(String),
}

/// Galat penyiapan penerima untuk [`TransferMgr::receiver_ready`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupError {
    /// Ruang tidak cukup / melebihi batas penerimaan.
    NoSpace,
    /// Galat lain (staging gagal dibuat, dst.).
    Failed(String),
}

/// Alasan [`Effect::Cleanup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupReason {
    /// Tawaran selesai normal (Done); hanya melepas pegangan.
    Completed,
    /// Dibatalkan pengguna atau lawan.
    Cancelled,
    /// Izin atau kepercayaan dicabut.
    Revoked,
    /// Jendela penangguhan atau tenggat jawaban habis.
    Expired,
    /// Gagal (putus tak terpulihkan, relay putus, verifikasi, galat).
    Failed,
    /// Sumber berubah.
    SourceChanged,
}

/// Sisi koneksi data yang diklaim lewat [`TransferMgr::claim_data_connection`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataRole {
    /// Kita pengirim (tawaran keluar).
    Send,
    /// Kita penerima (tawaran masuk).
    Receive,
    /// Relay, kaki dari pengirim (B).
    RelayFrom,
    /// Relay, kaki ke penerima (C).
    RelayTo,
}

/// Penolakan [`TransferMgr::claim_data_connection`] (kewajiban M-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataReject {
    /// Tawaran tidak dikenal atau bukan milik peer itu.
    Unknown,
    /// Status tawaran belum/tidak lagi menerima koneksi data (mis. `Suspended`
    /// yang belum dilanjutkan, terminal, `AwaitUser`).
    BadState,
    /// Sudah diklaim (sekali pakai).
    AlreadyClaimed,
    /// Tenggat tawaran lewat.
    Expired,
}

/// Efek yang harus dieksekusi pemanggil. Urutan dalam satu `Vec` bermakna.
/// `EngineEvent` sengaja tidak di-`Box` (seperti `api.rs`).
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum Effect {
    /// Kirim pesan kendali ke `peer` (sesi kendali yang kini hidup). Gagal kirim
    /// diabaikan: mgr memulihkan lewat penangguhan atau hasil terminal tersimpan.
    Send {
        /// Tujuan.
        peer: DeviceId,
        /// Pesan.
        msg: Message,
    },
    /// Teruskan ke UI (`EngineEvent::Transfer` dibatasi 4 Hz oleh mgr; juga
    /// `EngineEvent::Notice`). Setelah efek apa pun, segarkan `AppState.transfers`
    /// dari [`TransferMgr::views`].
    Emit(EngineEvent),
    /// Minta pekerja menjalankan `build_manifest(paths)`; hasilnya masuk lewat
    /// `manifest_ready`. Pekerja memeriksa `cancel`.
    BuildManifest {
        /// Tawaran.
        offer: OfferId,
        /// Jalur sumber.
        paths: Vec<PathBuf>,
        /// Token pembatalan.
        cancel: Arc<AtomicBool>,
    },
    /// Mulai mengirim: dial kanal data, pembuka, ikat, lalu `transfer_channel::send`
    /// dengan `resume` APA ADANYA (`None` = penerima sudah punya semua byte: END).
    StartSend {
        /// Tawaran.
        offer: OfferId,
        /// Penerima.
        peer: DeviceId,
        /// `TransferAnswer.resume` apa adanya.
        resume: Option<(u32, u64)>,
        /// Bendera pekerja.
        flags: JobFlags,
        /// Kelas rute ke `peer`.
        route: RouteClass,
    },
    /// Siapkan penerima: `Receiver::begin` (atau, bila `resume`, pakai kembali
    /// `Receiver` yang dipertahankan dan hentikan pekerja lama), lalu panggil
    /// `receiver_ready(Receiver::position())`. Pekerja terima dijalankan saat
    /// koneksi data diklaim DAN penerima siap. `resume == true` menggantikan
    /// semua pekerja lama tawaran ini (token lama sudah dipasang).
    StartReceive {
        /// Tawaran.
        offer: OfferId,
        /// Pengirim (atau hub).
        peer: DeviceId,
        /// Entri tawaran (sudah divalidasi mgr).
        entries: Vec<EntryWire>,
        /// Hash per berkas.
        hashes: Vec<[u8; 32]>,
        /// Lanjutan dari staging yang dipertahankan.
        resume: bool,
        /// Bendera pekerja.
        flags: JobFlags,
        /// Kelas rute ke `peer`.
        route: RouteClass,
    },
    /// Mulai relay hub: `transfer_channel::relay_with` antara kaki `from` (B) dan
    /// `to` (C); `resume` diteruskan apa adanya dari jawaban C. Kait `pace(n)`
    /// menerapkan `TokenBucket::reserve(now, n, flags.is_throttled())` (D-21,
    /// lease kaki `to`) sebelum tiap chunk diteruskan.
    StartRelay {
        /// Tawaran.
        offer: OfferId,
        /// Kaki pengirim.
        from: DeviceId,
        /// Kaki penerima.
        to: DeviceId,
        /// Posisi dari jawaban C.
        resume: Option<(u32, u64)>,
        /// Bendera pekerja (`throttle` mengikuti lease `to`).
        flags: JobFlags,
        /// Rute kaki `from`.
        route_from: RouteClass,
        /// Rute kaki `to`.
        route_to: RouteClass,
    },
    /// Terbitkan entri tingkat atas (`Receiver::publish_entries`). Hasil kembali
    /// lewat `publish_finished`; `Err` sebagai panggilan → `publish_failed`.
    /// Izin sudah diperiksa mgr tepat sebelum efek ini.
    Publish {
        /// Tawaran.
        offer: OfferId,
        /// Pengirim.
        peer: DeviceId,
        /// (indeks entri tingkat atas, tindakan).
        actions: Vec<(u32, PublishAction)>,
    },
    /// Lepas semua sumber daya tawaran: batalkan pekerja, hapus staging
    /// (`Receiver::cancel`), buang `SourceSet`/parkir. `Completed` hanya melepas
    /// pegangan. Bendera `cancel` sudah dipasang sebelum efek ini.
    Cleanup {
        /// Tawaran.
        offer: OfferId,
        /// Peer (kaki pertama).
        peer: DeviceId,
        /// Kaki kedua (relay).
        peer2: Option<DeviceId>,
        /// Alasan.
        reason: CleanupReason,
    },
    /// Pelanggaran protokol (mis. `origin` palsu): tutup koneksi kendali `peer`.
    CloseConnection {
        /// Peer pelanggar.
        peer: DeviceId,
        /// Alasan singkat untuk log.
        why: &'static str,
    },
}

// ------------------------------------------------------------ internal

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Out,
    In,
    Relay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Queued,
    Manifesting,
    Offered,
    AwaitUser,
    Preparing,
    Accepted,
    Running,
    Suspended,
    Verified,
    Publishing,
    Conflict,
    Terminal,
}

#[derive(Clone, Debug)]
enum TerminalRecord {
    Done(Message),
    Cancelled(CancelReason),
}

struct Xfer {
    seq: u64,
    offer: OfferId,
    role: Role,
    peer: DeviceId,
    peer2: Option<DeviceId>,
    destination: DeviceId,
    origin: Origin,
    purpose: Purpose,
    phase: Phase,
    terminal: Option<TransferState>,
    paths: Vec<PathBuf>,
    entries: Vec<EntryWire>,
    hashes: Vec<[u8; 32]>,
    top: Vec<(u32, String)>,
    label: String,
    total: u64,
    done: u64,
    flags: JobFlags,
    deadline: Option<Instant>,
    // Fixed once the first conflict appears. While a retry is publishing, the
    // worker has its own I/O timeout and the choice timer is not scheduled.
    conflict_deadline: Option<Instant>,
    claimed: [bool; 2],
    retries: u32,
    conflicts: Vec<u32>,
    outcomes: BTreeMap<u32, EntryOutcome>,
    partial: Option<PartialTransfer>,
    last_emit: Option<Instant>,
    dirty: bool,
    finished_at: Option<Instant>,
}

impl Xfer {
    fn clipboard_deadline(&self, now: Instant) -> Option<Instant> {
        (self.purpose == Purpose::Clipboard).then(|| now + crate::clip_sync::FILE_IDLE)
    }

    fn is_terminal(&self) -> bool {
        self.phase == Phase::Terminal
    }
    fn counted(&self) -> bool {
        !matches!(
            self.phase,
            Phase::Queued | Phase::AwaitUser | Phase::Terminal
        )
    }
    fn involves(&self, peer: DeviceId) -> bool {
        self.peer == peer || self.peer2 == Some(peer)
    }
    fn name_of(&self, idx: u32) -> Option<&str> {
        self.top
            .iter()
            .find(|(i, _)| *i == idx)
            .map(|(_, n)| n.as_str())
    }
    fn state(&self) -> TransferState {
        match self.phase {
            Phase::Queued => TransferState::Queued,
            Phase::Manifesting => TransferState::Preparing,
            Phase::Offered | Phase::AwaitUser => TransferState::Offered,
            Phase::Preparing | Phase::Accepted => TransferState::Accepted,
            Phase::Running => TransferState::Running,
            Phase::Suspended => TransferState::Suspended,
            Phase::Verified | Phase::Publishing => TransferState::Verified,
            Phase::Conflict => TransferState::Conflict {
                entries: self
                    .conflicts
                    .iter()
                    .filter_map(|i| self.name_of(*i).map(str::to_owned))
                    .collect(),
            },
            Phase::Terminal => self.terminal.clone().unwrap_or(TransferState::Cancelled),
        }
    }
}

fn final_outcome(outcome: PublishOutcome) -> Option<EntryOutcome> {
    match outcome {
        PublishOutcome::Published { renamed } => Some(EntryOutcome::Published { renamed }),
        PublishOutcome::Skipped => Some(EntryOutcome::Skipped),
        PublishOutcome::Failed => Some(EntryOutcome::Failed),
        PublishOutcome::Conflict => None,
    }
}

fn entry_results(
    tops: &[(u32, String)],
    outcomes: &BTreeMap<u32, EntryOutcome>,
) -> Vec<EntryResult> {
    // Match the index order of TransferDone, including implicit directories.
    let mut results: Vec<_> = tops
        .iter()
        .filter_map(|(idx, name)| {
            outcomes.get(idx).map(|outcome| {
                (
                    *idx,
                    EntryResult {
                        entry: name.clone(),
                        outcome: outcome.into(),
                    },
                )
            })
        })
        .collect();
    results.sort_unstable_by_key(|(idx, _)| *idx);
    results.into_iter().map(|(_, result)| result).collect()
}

fn to_wire(manifest: &ValidatedManifest) -> Vec<EntryWire> {
    manifest
        .entries()
        .iter()
        .map(|e| EntryWire {
            path: e.path.clone(),
            kind: match e.kind {
                EntryKind::File => EntryKindWire::File,
                EntryKind::Directory => EntryKindWire::Directory,
            },
            size: e.size,
        })
        .collect()
}

/// Entri tingkat atas: komponen pertama tiap path, urutan kemunculan; indeks =
/// entri dengan path persis komponen itu bila ada, jika tidak entri pertama
/// yang berawalan komponen itu.
fn top_level(entries: &[EntryWire]) -> Vec<(u32, String)> {
    let mut order: Vec<&str> = Vec::new();
    let mut map: HashMap<&str, (u32, bool)> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let (first, exact) = match e.path.split_once('/') {
            Some((f, _)) => (f, false),
            None => (e.path.as_str(), true),
        };
        match map.get_mut(first) {
            None => {
                order.push(first);
                map.insert(first, (i as u32, exact));
            }
            Some(slot) => {
                if exact && !slot.1 {
                    *slot = (i as u32, true);
                }
            }
        }
    }
    order
        .into_iter()
        .map(|n| (map[n].0, n.to_owned()))
        .collect()
}

fn file_total(entries: &[EntryWire]) -> u64 {
    entries
        .iter()
        .filter(|e| e.kind == EntryKindWire::File)
        .map(|e| e.size)
        .sum()
}

fn label_of(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        many => format!("{} files", many.len()),
    }
}

/// Byte yang sudah dilewati menurut `TransferAnswer.resume`; `None` bila posisi
/// tak sah (bukan berkas, berkas kosong, atau offset di luar ukuran).
fn done_from(entries: &[EntryWire], total: u64, resume: Option<(u32, u64)>) -> Option<u64> {
    let Some((idx, off)) = resume else {
        return Some(total);
    };
    let e = entries.get(idx as usize)?;
    if e.kind != EntryKindWire::File || e.size == 0 || off >= e.size {
        return None;
    }
    let before: u64 = entries[..idx as usize]
        .iter()
        .filter(|x| x.kind == EntryKindWire::File)
        .map(|x| x.size)
        .sum();
    Some(before + off)
}

fn reject_text(why: RejectReason) -> &'static str {
    match why {
        RejectReason::Declined => "declined",
        RejectReason::NoPermission => "no_permission",
        RejectReason::Busy => "busy",
        RejectReason::NoSpace => "no_space",
        RejectReason::InvalidManifest => "invalid_manifest",
        RejectReason::Unsupported => "unsupported",
    }
}

fn cancel_text(why: CancelReason) -> &'static str {
    match why {
        CancelReason::User => "peer_cancelled",
        CancelReason::PeerGone => "peer_gone",
        CancelReason::Revoked => "peer_revoked",
        CancelReason::Timeout => "peer_timeout",
        CancelReason::VerifyFailed => "verify_failed",
        CancelReason::Error => "peer_error",
    }
}

fn answer(
    offer: OfferId,
    accept: bool,
    resume: Option<(u32, u64)>,
    why: Option<RejectReason>,
) -> Message {
    Message::TransferAnswer {
        offer,
        accept,
        resume,
        why,
    }
}

// ------------------------------------------------------------ TransferMgr

/// Mesin status transfer tanpa I/O. Satu instans per engine (thread engine).
pub struct TransferMgr {
    me: Origin,
    limits: Limits,
    auto_accept: bool,
    peers: HashMap<DeviceId, PeerEnv>,
    xfers: HashMap<OfferId, Xfer>,
    clipboard_slots: HashSet<OfferId>,
    terminals: HashMap<(DeviceId, OfferId), (TerminalRecord, Instant)>,
    next_seq: u64,
}

impl TransferMgr {
    /// `me`: identitas perangkat ini (`origin` pada tawaran keluar; pembanding
    /// `destination` pada tawaran masuk).
    pub fn new(me: Origin, limits: Limits) -> Self {
        TransferMgr {
            me,
            limits,
            auto_accept: false,
            peers: HashMap::new(),
            xfers: HashMap::new(),
            clipboard_slots: HashSet::new(),
            terminals: HashMap::new(),
            next_seq: 0,
        }
    }

    /// Ganti `Limits` (berlaku untuk tawaran baru).
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    /// `Settings.auto_accept_files` (masukan pemanggil; berlaku untuk tawaran baru).
    pub fn set_auto_accept(&mut self, on: bool) {
        self.auto_accept = on;
    }

    /// `Settings.name` berubah (berlaku untuk tawaran keluar baru).
    pub fn set_name(&mut self, name: String) {
        self.me.name = name;
    }

    // ---------------------------------------------------------- peer/izin

    /// Perbarui keadaan `peer` (izin, rute, lease, koneksi). Menangani, berurutan:
    /// pencabutan izin (transfer yang tak lagi sah dibatalkan, termasuk yang
    /// `Suspended` atau menunggu penerbitan), bendera token bucket, putus
    /// (`connected` true -> false: penangguhan atau gagal) dan tersambung
    /// kembali (false -> true: pengirim mengirim ulang `TransferOffer` untuk
    /// tawaran `Suspended`).
    pub fn set_peer(&mut self, now: Instant, peer: DeviceId, env: PeerEnv) -> Vec<Effect> {
        let mut out = Vec::new();
        let was = self.peers.insert(peer, env.clone());
        let was_connected = was.is_some_and(|e| e.connected);
        self.enforce_perms(now, Some(peer), &mut out);
        for x in self.xfers.values().filter(|x| !x.is_terminal()) {
            let egress = match x.role {
                Role::Out => Some(x.peer),
                Role::Relay => x.peer2,
                Role::In => None,
            };
            if egress == Some(peer) {
                x.flags.throttle.store(env.lease_active, Ordering::SeqCst);
            }
        }
        if was_connected && !env.connected {
            self.on_disconnect(now, peer, &mut out);
        } else if !was_connected && env.connected {
            self.on_connect(now, peer, &mut out);
        }
        out
    }

    /// Sesi kendali ke `peer` hilang (setara `set_peer` dengan `connected: false`).
    pub fn peer_gone(&mut self, now: Instant, peer: DeviceId) -> Vec<Effect> {
        let Some(mut env) = self.peers.get(&peer).cloned() else {
            return Vec::new();
        };
        env.connected = false;
        self.set_peer(now, peer, env)
    }

    /// Kepercayaan `peer` dicabut/peer dihapus: semua tawaran peer itu (termasuk
    /// `Suspended`) dibersihkan dengan `TransferCancel{Revoked}` dan hasil
    /// terminal tersimpan dibuang.
    pub fn peer_revoked(&mut self, now: Instant, peer: DeviceId) -> Vec<Effect> {
        let mut out = Vec::new();
        self.peers.remove(&peer);
        let offers: Vec<OfferId> = self
            .xfers
            .values()
            .filter(|x| !x.is_terminal() && x.involves(peer))
            .map(|x| x.offer)
            .collect();
        for o in offers {
            self.revoke(now, o, &mut out);
        }
        self.terminals.retain(|(p, _), _| *p != peer);
        out
    }

    // ---------------------------------------------------------- perintah

    /// `EngineCommand::SendFiles`. `peer` = hop kendali; `destination` = tujuan
    /// akhir (sama dengan `peer` kecuali zona drop B -> C lewat hub). `offer`
    /// dibuat pemanggil (acak). Tanpa izin/peer: hanya `Notice`. Melebihi batas
    /// bersamaan: antre lokal (`Queued`, tampil `Offered`).
    pub fn send_files(
        &mut self,
        now: Instant,
        offer: OfferId,
        peer: DeviceId,
        destination: DeviceId,
        paths: Vec<PathBuf>,
        purpose: Purpose,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if paths.is_empty() || self.xfers.get(&offer).is_some_and(|x| !x.is_terminal()) {
            return out;
        }
        let Some(env) = self.peers.get(&peer).filter(|e| e.connected).cloned() else {
            out.push(notice(
                "files_peer_offline",
                "The destination device is not connected.",
            ));
            return out;
        };
        if !send_allowed(&env.perms, purpose) {
            out.push(notice(
                "files_no_permission",
                "You do not have permission to send files to this device.",
            ));
            return out;
        }
        let queued = self
            .xfers
            .values()
            .filter(|x| x.phase == Phase::Queued)
            .count();
        let slot = self.has_slot((purpose == Purpose::Clipboard).then_some(offer));
        if !slot && queued >= MAX_QUEUED {
            out.push(notice("transfer_queue_full", "Antrean transfer penuh."));
            return out;
        }
        let names: Vec<String> = paths
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned())
            })
            .collect();
        let x = Xfer {
            seq: self.bump(),
            offer,
            role: Role::Out,
            peer,
            peer2: None,
            destination,
            origin: self.me.clone(),
            purpose,
            phase: if slot {
                Phase::Manifesting
            } else {
                Phase::Queued
            },
            terminal: None,
            paths,
            entries: Vec::new(),
            hashes: Vec::new(),
            top: Vec::new(),
            label: label_of(&names),
            total: 0,
            done: 0,
            flags: JobFlags::new(env.lease_active),
            deadline: None,
            conflict_deadline: None,
            claimed: [false; 2],
            retries: 0,
            conflicts: Vec::new(),
            outcomes: BTreeMap::new(),
            partial: None,
            last_emit: None,
            dirty: false,
            finished_at: None,
        };
        if slot {
            out.push(Effect::BuildManifest {
                offer,
                paths: x.paths.clone(),
                cancel: x.flags.cancel.clone(),
            });
        }
        self.xfers.insert(offer, x);
        self.emit(now, offer, true, &mut out);
        out
    }

    /// `EngineCommand::AnswerTransfer` untuk tawaran masuk yang menunggu pengguna.
    pub fn answer(&mut self, now: Instant, offer: OfferId, accept: bool) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::AwaitUser {
            return out;
        }
        let peer = x.peer;
        if !accept {
            self.decline_in(
                now,
                offer,
                RejectReason::Declined,
                CancelReason::User,
                &mut out,
            );
            return out;
        }
        if !self.in_allowed(offer) {
            self.decline_in(
                now,
                offer,
                RejectReason::NoPermission,
                CancelReason::Revoked,
                &mut out,
            );
            return out;
        }
        if !self.has_slot((x.purpose == Purpose::Clipboard).then_some(offer)) {
            self.decline_in(
                now,
                offer,
                RejectReason::Busy,
                CancelReason::Error,
                &mut out,
            );
            return out;
        }
        let _ = peer;
        self.accept_in(now, offer, &mut out);
        out
    }

    /// `EngineCommand::ResolveTransfer`: nama entri tingkat atas -> indeks.
    /// `Rename` -> `PublishAction::Rename`, `Skip` -> `Skip`, `Retry` -> `Keep`.
    /// Hanya entri berstatus konflik; nama tak dikenal/bukan konflik diabaikan.
    /// Nama `Rename` divalidasi dengan `transfer_storage::validate_publish_name`;
    /// yang tak sah diabaikan dengan `Notice` ("invalid_name") dan entrinya tetap
    /// `Conflict`. Bila tidak ada pilihan sah, hanya `Notice` (tanpa `Publish`).
    pub fn resolve(
        &mut self,
        now: Instant,
        offer: OfferId,
        actions: Vec<(String, EntryAction)>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Conflict {
            return out;
        }
        if x.deadline.is_some_and(|d| now >= d) {
            self.expire_conflict(now, offer, &mut out);
            return out;
        }
        let mut chosen: Vec<(u32, PublishAction)> = Vec::new();
        let mut invalid: Vec<String> = Vec::new();
        for (name, action) in actions {
            let Some(&(idx, _)) = x.top.iter().find(|(_, n)| *n == name) else {
                continue;
            };
            if !x.conflicts.contains(&idx) || chosen.iter().any(|(i, _)| *i == idx) {
                continue;
            }
            let a = match action {
                EntryAction::Rename(n) => {
                    if crate::transfer_storage::validate_publish_name(&n).is_err() {
                        invalid.push(name);
                        continue;
                    }
                    PublishAction::Rename(n)
                }
                EntryAction::Skip => PublishAction::Skip,
                EntryAction::Retry => PublishAction::Keep,
            };
            chosen.push((idx, a));
        }
        for n in invalid {
            out.push(notice(
                "invalid_name",
                &format!("Choose another name for {n}. Its new name is invalid."),
            ));
        }
        if chosen.is_empty() {
            return out;
        }
        self.begin_publish(now, offer, chosen, &mut out);
        out
    }

    fn expire_conflict(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: "conflict_timeout".into(),
            },
            CleanupReason::Expired,
            Some(CancelReason::Timeout),
            None,
            out,
        );
    }

    /// `Receiver::publish_entries` mengembalikan `Err` sebagai panggilan (bukan
    /// hasil per entri): WS-31 memanggil ini. Hanya `Role::In` fase `Publishing`:
    /// `Failed{why}` + `TransferCancel{Error}` ke peer + `Cleanup`; slot dilepas.
    pub fn publish_failed(&mut self, now: Instant, offer: OfferId, why: String) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Publishing {
            return out;
        }
        self.end(
            now,
            offer,
            TransferState::Failed { why },
            CleanupReason::Failed,
            Some(CancelReason::Error),
            None,
            &mut out,
        );
        out
    }

    /// `EngineCommand::CancelTransfer`. Penawaran masuk yang menunggu pengguna
    /// dijawab `accept: false`; selainnya `TransferCancel{User}` ke tiap kaki.
    pub fn cancel(&mut self, now: Instant, offer: OfferId) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.is_terminal() {
            return out;
        }
        if x.phase == Phase::Conflict && x.deadline.is_some_and(|d| now >= d) {
            self.expire_conflict(now, offer, &mut out);
            return out;
        }
        if x.role == Role::In && x.phase == Phase::AwaitUser {
            self.decline_in(
                now,
                offer,
                RejectReason::Declined,
                CancelReason::User,
                &mut out,
            );
            return out;
        }
        self.end(
            now,
            offer,
            TransferState::Cancelled,
            CleanupReason::Cancelled,
            Some(CancelReason::User),
            None,
            &mut out,
        );
        out
    }

    // ---------------------------------------------------------- pesan masuk

    /// Pesan kendali dari `peer` (hanya `Transfer*` ditangani; lainnya diabaikan).
    pub fn on_message(&mut self, now: Instant, peer: DeviceId, msg: &Message) -> Vec<Effect> {
        let mut out = Vec::new();
        match msg {
            Message::TransferOffer {
                offer,
                origin,
                destination,
                purpose,
                entries,
                hashes,
            } => self.on_offer(
                now,
                peer,
                *offer,
                origin,
                *destination,
                *purpose,
                entries,
                hashes,
                &mut out,
            ),
            Message::TransferAnswer {
                offer,
                accept,
                resume,
                why,
            } => self.on_answer(now, peer, *offer, *accept, *resume, *why, msg, &mut out),
            Message::TransferCancel { offer, why } => {
                self.on_peer_cancel(now, peer, *offer, *why, &mut out)
            }
            Message::TransferVerified { offer } => {
                self.on_verified(now, peer, *offer, msg, &mut out)
            }
            Message::TransferDone { offer, entries } => {
                self.on_done(now, peer, *offer, entries, msg, &mut out)
            }
            _ => {}
        }
        out
    }

    // ---------------------------------------------------------- hasil pekerja

    /// Hasil `Effect::BuildManifest`. Memeriksa izin dan batas ukuran per kelas
    /// rute sebelum menawarkan; berkas > batas: tidak ditawarkan + `Notice`.
    pub fn manifest_ready(
        &mut self,
        now: Instant,
        offer: OfferId,
        outcome: ManifestOutcome,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::Out || x.phase != Phase::Manifesting {
            return out;
        }
        let peer = x.peer;
        let (manifest, hashes) = match outcome {
            ManifestOutcome::Ready { manifest, hashes } => (manifest, hashes),
            ManifestOutcome::SourceChanged => {
                out.push(notice(
                    "source_changed",
                    "The source file changed during the scan.",
                ));
                self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "source_changed".into(),
                    },
                    CleanupReason::SourceChanged,
                    None,
                    None,
                    &mut out,
                );
                return out;
            }
            ManifestOutcome::Failed(why) => {
                self.end(
                    now,
                    offer,
                    TransferState::Failed { why },
                    CleanupReason::Failed,
                    None,
                    None,
                    &mut out,
                );
                return out;
            }
        };
        let env = self.peers.get(&peer).cloned();
        let ok = env.as_ref().is_some_and(|e| e.connected) && self.out_allowed(offer);
        let Some(env) = env.filter(|_| ok) else {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "peer_unavailable".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        };
        let entries = to_wire(&manifest);
        if entries.is_empty() {
            out.push(notice(
                "nothing_to_send",
                "There are no files that can be sent.",
            ));
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "nothing_to_send".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        }
        let limit = self.limits.max_file_bytes(env.route);
        if let Some(big) = entries
            .iter()
            .find(|e| e.kind == EntryKindWire::File && e.size > limit)
        {
            let msg = if env.route == RouteClass::Slow {
                format!(
                    "\"{}\" is too large for this route. Use an IP route instead.",
                    big.path
                )
            } else {
                format!("\"{}\" exceeds the file size limit.", big.path)
            };
            out.push(notice("file_too_large", &msg));
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "file_too_large".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        }
        let top = top_level(&entries);
        let names: Vec<String> = top.iter().map(|(_, n)| n.clone()).collect();
        let label = label_of(&names);
        let preview = {
            let x = &self.xfers[&offer];
            Message::TransferOffer {
                offer,
                origin: self.me.clone(),
                destination: x.destination,
                purpose: x.purpose,
                entries: entries.clone(),
                hashes: hashes.clone(),
            }
        };
        if crate::proto::encode(&preview).len() > crate::proto::MAX_MSG_BYTES {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "invalid_manifest".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                &mut out,
            );
            return out;
        }
        let msg = {
            let x = self.xfers.get_mut(&offer).expect("ada");
            x.total = file_total(&entries);
            x.top = top;
            x.label = label;
            x.entries = entries;
            x.hashes = hashes;
            x.phase = Phase::Offered;
            x.deadline = Some(now + ANSWER_TIMEOUT);
            offer_msg(x)
        };
        out.push(Effect::Send { peer, msg });
        self.emit(now, offer, true, &mut out);
        out
    }

    /// The local control queue rejected a file offer. There is no answer to wait for.
    pub(crate) fn offer_not_sent(
        &mut self,
        now: Instant,
        offer: OfferId,
        peer: DeviceId,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.xfers.get(&offer).is_some_and(|x| {
            x.phase == Phase::Offered
                && x.purpose == Purpose::Drop
                && x.peer2.unwrap_or(x.peer) == peer
        }) {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "offer_not_sent".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::Error),
                Some(peer),
                &mut out,
            );
        }
        out
    }

    /// Penerima siap (`Receiver::begin` atau staging dipertahankan): `position`
    /// = `Receiver::position()` dipetakan ke `(file_index, offset)` dan diisi
    /// APA ADANYA ke `TransferAnswer.resume` (`None` = semua byte sudah ada).
    /// `attempt` = `flags.attempt` milik `Effect::StartReceive` yang memulai
    /// persiapan ini; generasi lain (basi) diabaikan tanpa mengubah state.
    pub fn receiver_ready(
        &mut self,
        now: Instant,
        offer: OfferId,
        attempt: u64,
        position: Result<Option<(u32, u64)>, SetupError>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Preparing || x.flags.attempt != attempt {
            return out;
        }
        let peer = x.peer;
        match position {
            Err(e) => {
                let (why, text) = match e {
                    SetupError::NoSpace => (RejectReason::NoSpace, "no_space".to_owned()),
                    SetupError::Failed(s) => (RejectReason::Unsupported, s),
                };
                out.push(Effect::Send {
                    peer,
                    msg: answer(offer, false, None, Some(why)),
                });
                self.end(
                    now,
                    offer,
                    TransferState::Failed { why: text },
                    CleanupReason::Failed,
                    None,
                    None,
                    &mut out,
                );
            }
            Ok(pos) => {
                if !self.in_allowed(offer) {
                    out.push(Effect::Send {
                        peer,
                        msg: answer(offer, false, None, Some(RejectReason::NoPermission)),
                    });
                    self.revoke_quiet(now, offer, &mut out);
                    return out;
                }
                let x = self.xfers.get_mut(&offer).expect("ada");
                x.done = done_from(&x.entries, x.total, pos).unwrap_or(0);
                x.phase = Phase::Accepted;
                x.deadline = x.clipboard_deadline(now);
                out.push(Effect::Send {
                    peer,
                    msg: answer(offer, true, pos, None),
                });
                self.emit(now, offer, true, &mut out);
            }
        }
        out
    }

    /// Kemajuan byte (terkirim atau tertulis). Pertama kali memindah `Accepted`
    /// ke `Running`. Event UI dibatasi 4 Hz per tawaran (sisanya di `tick`).
    /// `attempt` = `flags.attempt` Effect pekerja pelapor; basi diabaikan.
    pub fn progress(
        &mut self,
        now: Instant,
        offer: OfferId,
        attempt: u64,
        done: u64,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get_mut(&offer) else {
            return out;
        };
        if x.flags.attempt != attempt || !matches!(x.phase, Phase::Accepted | Phase::Running) {
            return out;
        }
        if x.deadline.is_some_and(|d| now >= d) {
            return self.tick(now);
        }
        let done = done.min(x.total);
        if x.purpose == Purpose::Clipboard && done < x.done {
            return out;
        }
        if done > x.done {
            x.deadline = x.clipboard_deadline(now);
            // Anggaran coba-ulang berlaku per macet, bukan seumur transfer: kemajuan baru
            // melewati titik tertinggi sebelumnya memulihkannya.
            x.retries = 0;
        }
        x.done = done;
        let force = x.phase == Phase::Accepted;
        x.phase = Phase::Running;
        self.emit(now, offer, force, &mut out);
        out
    }

    /// Seluruh isi terverifikasi di staging (penerima). Mengirim
    /// `TransferVerified`, memeriksa izin, lalu `Effect::Publish` semua entri.
    /// `attempt` = `flags.attempt` Effect `StartReceive` pelapor; basi diabaikan.
    pub fn receive_complete(&mut self, now: Instant, offer: OfferId, attempt: u64) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get_mut(&offer) else {
            return out;
        };
        if x.role != Role::In
            || x.flags.attempt != attempt
            || !matches!(x.phase, Phase::Accepted | Phase::Running)
        {
            return out;
        }
        x.done = x.total;
        x.phase = Phase::Verified;
        x.deadline = x.clipboard_deadline(now);
        let peer = x.peer;
        out.push(Effect::Send {
            peer,
            msg: Message::TransferVerified { offer },
        });
        self.emit(now, offer, true, &mut out);
        let all: Vec<(u32, PublishAction)> = self
            .xfers
            .get(&offer)
            .map(|x| {
                x.top
                    .iter()
                    .map(|(i, _)| (*i, PublishAction::Keep))
                    .collect()
            })
            .unwrap_or_default();
        self.begin_publish(now, offer, all, &mut out);
        out
    }

    /// Cancellation or an I/O error can race the worker after its first atomic
    /// move. Only that attempt's receiver can complete the local result summary,
    /// even if a different transfer has since reused this offer ID.
    pub(crate) fn interrupted_publication(
        &mut self,
        offer: OfferId,
        cancel: &Arc<AtomicBool>,
        tops: Vec<(u32, String)>,
        completed: Vec<(u32, PublishOutcome)>,
    ) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        if x.role != Role::In
            || x.purpose != Purpose::Drop
            || !Arc::ptr_eq(cancel, &x.flags.cancel)
            || !matches!(x.phase, Phase::Publishing | Phase::Terminal)
            || matches!(x.terminal, Some(TransferState::Done { .. }))
        {
            return;
        }
        let outcomes = completed
            .into_iter()
            .filter_map(|(idx, o)| final_outcome(o).map(|o| (idx, o)))
            .collect();
        let entries = entry_results(&tops, &outcomes);
        if !entries.is_empty() {
            x.partial = Some(PartialTransfer {
                total: tops.len(),
                entries,
            });
        }
    }

    /// Hasil `Effect::Publish`.
    pub fn publish_finished(
        &mut self,
        now: Instant,
        offer: OfferId,
        results: Vec<(u32, PublishOutcome)>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get_mut(&offer) else {
            return out;
        };
        if x.role != Role::In || x.phase != Phase::Publishing {
            return out;
        }
        let mut conflicts: Vec<u32> = Vec::new();
        for (idx, res) in results {
            if x.name_of(idx).is_none() {
                continue;
            }
            x.conflicts.retain(|c| *c != idx);
            if let Some(outcome) = final_outcome(res) {
                x.outcomes.insert(idx, outcome);
            } else {
                conflicts.push(idx);
            }
        }
        // Entri tanpa hasil dan tanpa konflik dianggap gagal (tidak menggantung).
        let unresolved: Vec<u32> = x
            .top
            .iter()
            .map(|(i, _)| *i)
            .filter(|i| {
                !x.outcomes.contains_key(i) && !conflicts.contains(i) && !x.conflicts.contains(i)
            })
            .collect();
        for i in unresolved {
            x.outcomes.insert(i, EntryOutcome::Failed);
        }
        x.conflicts.extend(conflicts);
        x.conflicts.sort_unstable();
        x.conflicts.dedup();
        if !x.conflicts.is_empty() {
            x.phase = Phase::Conflict;
            let deadline = *x.conflict_deadline.get_or_insert(now + CONFLICT_TIMEOUT);
            x.deadline = Some(deadline);
            if x.purpose != Purpose::Clipboard && !x.outcomes.is_empty() {
                x.partial = Some(PartialTransfer {
                    total: x.top.len(),
                    entries: entry_results(&x.top, &x.outcomes),
                });
            }
            if now >= deadline {
                self.expire_conflict(now, offer, &mut out);
                return out;
            }
            self.emit(now, offer, true, &mut out);
            return out;
        }
        self.finish_done(now, offer, &mut out);
        out
    }

    /// Kegagalan pekerja data (kirim/terima/relay). `attempt` = `flags.attempt`
    /// Effect yang memulai pekerja pelapor; laporan basi (generasi lain, mis.
    /// pekerja lama setelah tawaran dilanjutkan) diabaikan tanpa mengubah state.
    pub fn data_failed(
        &mut self,
        now: Instant,
        offer: OfferId,
        attempt: u64,
        failure: DataFailure,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(x) = self.xfers.get(&offer) else {
            return out;
        };
        if x.is_terminal() || x.flags.attempt != attempt {
            return out;
        }
        let (role, phase, peer) = (x.role, x.phase, x.peer);
        if role == Role::Relay {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "relay_broken".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::Error),
                None,
                &mut out,
            );
            return out;
        }
        match failure {
            DataFailure::Disconnected => {
                if !matches!(phase, Phase::Offered | Phase::Accepted | Phase::Running) {
                    return out;
                }
                let connected = self.peers.get(&peer).is_some_and(|e| e.connected);
                let retry = role == Role::Out
                    && connected
                    && self
                        .xfers
                        .get(&offer)
                        .is_some_and(|x| x.retries < MAX_DATA_RETRIES);
                if retry {
                    self.xfers.get_mut(&offer).expect("ada").retries += 1;
                    self.renew_flags(offer);
                    self.resume_out(now, offer, &mut out);
                } else {
                    self.suspend(now, offer, &mut out);
                }
            }
            DataFailure::SourceChanged => {
                out.push(notice(
                    "source_changed",
                    "The source file changed during the transfer.",
                ));
                self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "source_changed".into(),
                    },
                    CleanupReason::SourceChanged,
                    Some(CancelReason::Error),
                    None,
                    &mut out,
                );
            }
            DataFailure::VerifyFailed => self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "verify_failed".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::VerifyFailed),
                None,
                &mut out,
            ),
            DataFailure::Fatal(why) => self.end(
                now,
                offer,
                TransferState::Failed { why },
                CleanupReason::Failed,
                Some(CancelReason::Error),
                None,
                &mut out,
            ),
        }
        out
    }

    /// Kewajiban M-2 untuk koneksi data masuk dari `peer` untuk `offer`: tawaran
    /// ada dan milik `peer`, status menerima koneksi (`Offered`/`Accepted`;
    /// `Suspended` yang belum dilanjutkan ditolak), belum kedaluwarsa, sekali
    /// pakai. Arah (`cx.data_dialer(peer).is_none()`) tetap diperiksa pemanggil.
    pub fn claim_data_connection(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
    ) -> Result<DataRole, DataReject> {
        let x = self.xfers.get_mut(&offer).ok_or(DataReject::Unknown)?;
        let leg = if x.peer == peer {
            0
        } else if x.peer2 == Some(peer) {
            1
        } else {
            return Err(DataReject::Unknown);
        };
        let ok = match x.role {
            Role::Out | Role::Relay => matches!(x.phase, Phase::Offered | Phase::Accepted),
            Role::In => x.phase == Phase::Accepted,
        };
        if !ok {
            return Err(DataReject::BadState);
        }
        if x.deadline.is_some_and(|d| now >= d) && x.phase == Phase::Offered {
            return Err(DataReject::Expired);
        }
        if x.claimed[leg] {
            return Err(DataReject::AlreadyClaimed);
        }
        x.claimed[leg] = true;
        Ok(match (x.role, leg) {
            (Role::Out, _) => DataRole::Send,
            (Role::In, _) => DataRole::Receive,
            (Role::Relay, 0) => DataRole::RelayFrom,
            (Role::Relay, _) => DataRole::RelayTo,
        })
    }

    // ---------------------------------------------------------- waktu

    /// Jam: lepas event progres tertahan, kedaluwarsakan `Suspended` (120 detik)
    /// dan tenggat jawaban, lupakan hasil terminal tersimpan dan tampilan lama.
    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        let retain = Duration::from_secs(self.limits.suspend_retain_secs);
        self.terminals
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < retain);
        self.xfers.retain(|_, x| {
            x.finished_at
                .is_none_or(|t| now.saturating_duration_since(t) < VIEW_RETAIN)
        });
        let mut expired: Vec<(OfferId, Phase, Role)> = self
            .xfers
            .values()
            .filter(|x| x.deadline.is_some_and(|d| now >= d) && !x.is_terminal())
            .map(|x| (x.offer, x.phase, x.role))
            .collect();
        expired.sort_by_key(|(o, _, _)| self.xfers[o].seq);
        for (offer, phase, role) in expired {
            match (role, phase) {
                (
                    _,
                    Phase::Accepted
                    | Phase::Running
                    | Phase::Preparing
                    | Phase::Verified
                    | Phase::Publishing
                    | Phase::Suspended,
                ) => self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "expired".into(),
                    },
                    CleanupReason::Expired,
                    Some(CancelReason::Timeout),
                    None,
                    &mut out,
                ),
                (Role::In, Phase::Conflict) => self.expire_conflict(now, offer, &mut out),
                (Role::In, Phase::AwaitUser) => self.decline_in(
                    now,
                    offer,
                    RejectReason::Declined,
                    CancelReason::Timeout,
                    &mut out,
                ),
                (_, Phase::Offered) => self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "no_answer".into(),
                    },
                    CleanupReason::Expired,
                    Some(CancelReason::Timeout),
                    None,
                    &mut out,
                ),
                _ => {
                    if let Some(x) = self.xfers.get_mut(&offer) {
                        x.deadline = None;
                    }
                }
            }
        }
        let dirty: Vec<OfferId> = self
            .xfers
            .values()
            .filter(|x| x.dirty && !x.is_terminal())
            .map(|x| x.offer)
            .collect();
        for o in dirty {
            self.emit(now, o, false, &mut out);
        }
        out
    }

    /// Waktu paling awal `tick` perlu dipanggil lagi (None = tidak ada).
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut best: Option<Instant> = None;
        let mut take = |t: Instant| best = Some(best.map_or(t, |b| b.min(t)));
        for x in self.xfers.values() {
            if let Some(d) = x.deadline.filter(|_| !x.is_terminal()) {
                take(d);
            }
            if x.dirty && !x.is_terminal() {
                if let Some(l) = x.last_emit {
                    take(l + PROGRESS_INTERVAL);
                }
            }
            if let Some(f) = x.finished_at {
                take(f + VIEW_RETAIN);
            }
        }
        let retain = Duration::from_secs(self.limits.suspend_retain_secs);
        for (_, at) in self.terminals.values() {
            take(*at + retain);
        }
        best
    }

    /// Peer pemilik tawaran dan apakah transfernya masih hidup, termasuk sebelum manifest.
    pub(crate) fn offer_record(&self, offer: &OfferId) -> Option<(DeviceId, bool)> {
        self.xfers.get(offer).map(|x| (x.peer, !x.is_terminal()))
    }

    // ---------------------------------------------------------- tampilan

    /// Snapshot untuk `AppState.transfers`, urut kedatangan.
    pub fn views(&self) -> Vec<TransferView> {
        let mut xs: Vec<&Xfer> = self.xfers.values().collect();
        xs.sort_by_key(|x| x.seq);
        xs.into_iter()
            .map(|x| TransferView {
                offer: x.offer,
                peer: x.peer,
                direction: if x.role == Role::In {
                    TransferDirection::Receive
                } else {
                    TransferDirection::Send
                },
                label: x.label.clone(),
                done: x.done,
                total: x.total,
                state: x.state(),
                partial: x.partial.clone(),
                // Pengisi origin/relay: WS-31 (G3).
                origin: None,
                relay: false,
                answer_in_ms: None,
                // Incoming offers and name conflicts use the same monotonic clock.
                answer_deadline: x.deadline.filter(|_| {
                    x.role == Role::In && matches!(x.phase, Phase::AwaitUser | Phase::Conflict)
                }),
                saved_dir: None,
                can_reveal: false,
            })
            .collect()
    }

    pub(crate) fn reserve_clipboard_slot(&mut self, offer: OfferId) -> bool {
        self.has_slot(None) && self.clipboard_slots.insert(offer)
    }

    pub(crate) fn release_clipboard_slot(&mut self, now: Instant, offer: OfferId) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.clipboard_slots.remove(&offer) {
            self.drain_queue(now, &mut out);
        }
        out
    }

    fn has_slot(&self, own_reservation: Option<OfferId>) -> bool {
        if own_reservation.is_some_and(|offer| self.clipboard_slots.contains(&offer)) {
            return true;
        }
        // Reservasi sebelum manifest dan selama retry publikasi ikut menempati slot.
        // Transfer aktif yang sudah memiliki reservasi hanya dihitung sekali.
        let reserved_only = self
            .clipboard_slots
            .iter()
            .filter(|offer| self.xfers.get(*offer).is_none_or(|x| !x.counted()))
            .count();
        self.active_count() + reserved_only < self.limits.max_concurrent_transfers as usize
    }

    /// Jumlah transfer aktif yang tercatat oleh manajer.
    pub fn active_count(&self) -> usize {
        self.xfers.values().filter(|x| x.counted()).count()
    }

    // ================================================================ privat

    fn bump(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    fn emit(&mut self, now: Instant, offer: OfferId, force: bool, out: &mut Vec<Effect>) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        let due = x
            .last_emit
            .is_none_or(|t| now.saturating_duration_since(t) >= PROGRESS_INTERVAL);
        if force || due {
            x.last_emit = Some(now);
            x.dirty = false;
            out.push(Effect::Emit(EngineEvent::Transfer {
                offer,
                done: x.done,
                total: x.total,
                state: x.state(),
            }));
        } else {
            x.dirty = true;
        }
    }

    /// Akhiri tawaran: pasang token batal, status akhir, `TransferCancel` ke tiap
    /// kaki (kecuali `skip`), `Cleanup`, event, lalu isi slot dari antrean.
    #[allow(clippy::too_many_arguments)]
    fn end(
        &mut self,
        now: Instant,
        offer: OfferId,
        term: TransferState,
        reason: CleanupReason,
        cancel: Option<CancelReason>,
        skip: Option<DeviceId>,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        if x.is_terminal() {
            return;
        }
        x.flags.cancel.store(true, Ordering::SeqCst);
        x.phase = Phase::Terminal;
        if matches!(term, TransferState::Done { .. }) {
            x.partial = None;
        }
        x.terminal = Some(term);
        x.finished_at = Some(now);
        x.deadline = None;
        x.conflict_deadline = None;
        // Catatan berakhir hanya dipakai tampilan (label/done/total/status):
        // buang manifest agar retensi `VIEW_RETAIN` tidak menahan memori.
        x.entries = Vec::new();
        x.hashes = Vec::new();
        x.top = Vec::new();
        x.paths = Vec::new();
        x.conflicts = Vec::new();
        x.outcomes = BTreeMap::new();
        let (peer, peer2, role) = (x.peer, x.peer2, x.role);
        if let Some(why) = cancel {
            for leg in [Some(peer), peer2].into_iter().flatten() {
                if Some(leg) != skip {
                    out.push(Effect::Send {
                        peer: leg,
                        msg: Message::TransferCancel { offer, why },
                    });
                }
            }
            if role == Role::In {
                self.terminals
                    .insert((peer, offer), (TerminalRecord::Cancelled(why), now));
            }
        }
        out.push(Effect::Cleanup {
            offer,
            peer,
            peer2,
            reason,
        });
        self.emit(now, offer, true, out);
        self.drain_queue(now, out);
    }

    fn drain_queue(&mut self, now: Instant, out: &mut Vec<Effect>) {
        loop {
            if !self.has_slot(None) {
                return;
            }
            let next = self
                .xfers
                .values()
                .filter(|x| x.phase == Phase::Queued)
                .min_by_key(|x| x.seq)
                .map(|x| (x.offer, x.peer));
            let Some((offer, peer)) = next else {
                return;
            };
            let live =
                self.peers.get(&peer).is_some_and(|e| e.connected) && self.out_allowed(offer);
            if !live {
                self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "peer_unavailable".into(),
                    },
                    CleanupReason::Failed,
                    None,
                    None,
                    out,
                );
                continue;
            }
            let x = self.xfers.get_mut(&offer).expect("ada");
            x.phase = Phase::Manifesting;
            out.push(Effect::BuildManifest {
                offer,
                paths: x.paths.clone(),
                cancel: x.flags.cancel.clone(),
            });
            self.emit(now, offer, true, out);
        }
    }

    fn renew_flags(&mut self, offer: OfferId) {
        if let Some(x) = self.xfers.get_mut(&offer) {
            x.flags.cancel.store(true, Ordering::SeqCst);
            x.flags = JobFlags {
                cancel: Arc::new(AtomicBool::new(false)),
                throttle: x.flags.throttle.clone(),
                attempt: x.flags.attempt + 1,
            };
            x.claimed = [false; 2];
        }
    }

    /// `Suspended` (transfer langsung): staging dan slot dipertahankan.
    fn suspend(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.renew_flags(offer);
        let retain = Duration::from_secs(self.limits.suspend_retain_secs);
        if let Some(x) = self.xfers.get_mut(&offer) {
            x.phase = Phase::Suspended;
            x.deadline = Some(now + retain);
        }
        self.emit(now, offer, true, out);
    }

    /// Pengirim mengirim ulang `TransferOffer` dengan OfferId yang sama.
    fn resume_out(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        if !self.out_allowed(offer) {
            self.revoke(now, offer, out);
            return;
        }
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Offered;
        x.deadline = Some(now + ANSWER_TIMEOUT);
        let (peer, msg) = (x.peer, offer_msg(x));
        out.push(Effect::Send { peer, msg });
        self.emit(now, offer, true, out);
    }

    fn on_disconnect(&mut self, now: Instant, peer: DeviceId, out: &mut Vec<Effect>) {
        let mut list: Vec<(u64, OfferId, Role, Phase)> = self
            .xfers
            .values()
            .filter(|x| !x.is_terminal() && x.involves(peer))
            .map(|x| (x.seq, x.offer, x.role, x.phase))
            .collect();
        list.sort_unstable_by_key(|t| t.0);
        for (_, offer, role, phase) in list {
            match (role, phase) {
                (Role::Relay, _) => self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "relay_broken".into(),
                    },
                    CleanupReason::Failed,
                    Some(CancelReason::PeerGone),
                    Some(peer),
                    out,
                ),
                (
                    Role::Out,
                    Phase::Offered | Phase::Accepted | Phase::Running | Phase::Verified,
                ) => self.suspend(now, offer, out),
                (Role::In, Phase::Accepted | Phase::Running) => self.suspend(now, offer, out),
                (Role::In, Phase::AwaitUser | Phase::Preparing) => self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "peer_gone".into(),
                    },
                    CleanupReason::Failed,
                    None,
                    None,
                    out,
                ),
                // Verified/Publishing/Conflict (penerima), Queued/Manifesting
                // (pengirim): berlanjut; hasil terminal tersimpan melayani resume.
                _ => {}
            }
        }
    }

    fn on_connect(&mut self, now: Instant, peer: DeviceId, out: &mut Vec<Effect>) {
        let mut list: Vec<(u64, OfferId)> = self
            .xfers
            .values()
            .filter(|x| x.role == Role::Out && x.peer == peer && x.phase == Phase::Suspended)
            .map(|x| (x.seq, x.offer))
            .collect();
        list.sort_unstable();
        for (_, offer) in list {
            self.resume_out(now, offer, out);
        }
    }

    fn enforce_perms(&mut self, now: Instant, peer: Option<DeviceId>, out: &mut Vec<Effect>) {
        let bad: Vec<OfferId> = self
            .xfers
            .values()
            .filter(|x| !x.is_terminal() && peer.is_none_or(|p| x.involves(p)))
            .filter(|x| !self.allowed(x))
            .map(|x| x.offer)
            .collect();
        for o in bad {
            self.revoke(now, o, out);
        }
    }

    fn revoke(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: "revoked".into(),
            },
            CleanupReason::Revoked,
            Some(CancelReason::Revoked),
            None,
            out,
        );
    }

    /// Cabut tanpa `TransferCancel` (peer sudah dijawab dengan penolakan).
    fn revoke_quiet(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: "revoked".into(),
            },
            CleanupReason::Revoked,
            None,
            None,
            out,
        );
    }

    fn allowed(&self, x: &Xfer) -> bool {
        let p = |d: DeviceId| self.peers.get(&d).map(|e| e.perms);
        match x.role {
            Role::Out => p(x.peer).is_some_and(|m| send_allowed(&m, x.purpose)),
            Role::In => p(x.peer).is_some_and(|m| receive_allowed(&m, x.purpose)),
            Role::Relay => {
                p(x.peer).is_some_and(|m| receive_allowed(&m, x.purpose))
                    && x.peer2
                        .and_then(p)
                        .is_some_and(|m| send_allowed(&m, x.purpose))
            }
        }
    }

    fn out_allowed(&self, offer: OfferId) -> bool {
        self.xfers.get(&offer).is_some_and(|x| self.allowed(x))
    }

    fn in_allowed(&self, offer: OfferId) -> bool {
        self.out_allowed(offer)
    }

    // ---------------------------------------------------------- penerima

    fn decline_in(
        &mut self,
        now: Instant,
        offer: OfferId,
        why: RejectReason,
        record: CancelReason,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let peer = x.peer;
        out.push(Effect::Send {
            peer,
            msg: answer(offer, false, None, Some(why)),
        });
        let term = match why {
            RejectReason::Declined => TransferState::Cancelled,
            other => TransferState::Failed {
                why: reject_text(other).into(),
            },
        };
        self.end(now, offer, term, CleanupReason::Cancelled, None, None, out);
        self.terminals
            .insert((peer, offer), (TerminalRecord::Cancelled(record), now));
    }

    fn accept_in(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Preparing;
        x.deadline = x.clipboard_deadline(now);
        out.push(Effect::StartReceive {
            offer,
            peer: x.peer,
            entries: x.entries.clone(),
            hashes: x.hashes.clone(),
            resume: false,
            flags: x.flags.clone(),
            route: self
                .peers
                .get(&x.peer)
                .map_or(RouteClass::Slow, |e| e.route),
        });
        self.emit(now, offer, true, out);
    }

    fn begin_publish(
        &mut self,
        now: Instant,
        offer: OfferId,
        actions: Vec<(u32, PublishAction)>,
        out: &mut Vec<Effect>,
    ) {
        if !self.out_allowed(offer) {
            self.revoke(now, offer, out);
            return;
        }
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Publishing;
        x.deadline = x.clipboard_deadline(now);
        out.push(Effect::Publish {
            offer,
            peer: x.peer,
            actions,
        });
        self.emit(now, offer, true, out);
    }

    fn finish_done(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let peer = x.peer;
        let wire: Vec<(u32, EntryOutcome)> =
            x.outcomes.iter().map(|(i, o)| (*i, o.clone())).collect();
        let results = entry_results(&x.top, &x.outcomes);
        let msg = transfer_done_bounded(offer, wire);
        self.terminals
            .insert((peer, offer), (TerminalRecord::Done(msg.clone()), now));
        out.push(Effect::Send { peer, msg });
        self.end(
            now,
            offer,
            TransferState::Done { entries: results },
            CleanupReason::Completed,
            None,
            None,
            out,
        );
    }

    // ---------------------------------------------------------- tawaran masuk

    #[allow(clippy::too_many_arguments)]
    fn on_offer(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        origin: &Origin,
        destination: DeviceId,
        purpose: Purpose,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let reject = |out: &mut Vec<Effect>, why: RejectReason| {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(why)),
            });
        };
        let Some(env) = self.peers.get(&peer).cloned() else {
            reject(out, RejectReason::NoPermission);
            return;
        };
        if origin.id != peer && !env.peer_is_controller {
            out.push(Effect::CloseConnection {
                peer,
                why: "transfer_origin_spoofed",
            });
            return;
        }
        if destination == self.me.id {
            self.offer_in(
                now, peer, &env, offer, origin, purpose, entries, hashes, out,
            );
        } else {
            self.offer_relay(
                now,
                peer,
                &env,
                offer,
                origin,
                destination,
                purpose,
                entries,
                hashes,
                out,
            );
        }
    }

    fn check_manifest(
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        limit: u64,
    ) -> Result<(), RejectReason> {
        if entries.is_empty() {
            return Err(RejectReason::InvalidManifest);
        }
        let list: Vec<ManifestEntry> = entries
            .iter()
            .map(|e| ManifestEntry {
                path: e.path.clone(),
                kind: match e.kind {
                    EntryKindWire::File => EntryKind::File,
                    EntryKindWire::Directory => EntryKind::Directory,
                },
                size: e.size,
            })
            .collect();
        transfer_manifest::validate(list).map_err(|_| RejectReason::InvalidManifest)?;
        let files = entries
            .iter()
            .filter(|e| e.kind == EntryKindWire::File)
            .count();
        if files != hashes.len() {
            return Err(RejectReason::InvalidManifest);
        }
        if entries
            .iter()
            .any(|e| e.kind == EntryKindWire::File && e.size > limit)
        {
            return Err(RejectReason::Unsupported);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn offer_in(
        &mut self,
        now: Instant,
        peer: DeviceId,
        env: &PeerEnv,
        offer: OfferId,
        origin: &Origin,
        purpose: Purpose,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let reject = |out: &mut Vec<Effect>, why: RejectReason| {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(why)),
            });
        };
        if !receive_allowed(&env.perms, purpose) {
            reject(out, RejectReason::NoPermission);
            return;
        }
        // Tawaran yang dikenal: lanjutan (Suspended) atau hasil terminal tersimpan.
        match self.terminals.get(&(peer, offer)).cloned() {
            Some((TerminalRecord::Done(msg), _)) => {
                out.push(Effect::Send { peer, msg });
                return;
            }
            Some((TerminalRecord::Cancelled(why), _)) => {
                out.push(Effect::Send {
                    peer,
                    msg: Message::TransferCancel { offer, why },
                });
                return;
            }
            None => {}
        }
        if let Some(x) = self.xfers.get(&offer) {
            if !x.is_terminal() {
                if x.role != Role::In || x.peer != peer {
                    reject(out, RejectReason::Declined);
                    return;
                }
                match x.phase {
                    Phase::Accepted | Phase::Running | Phase::Suspended => {
                        self.resume_in(now, offer, entries, hashes, out)
                    }
                    Phase::Verified | Phase::Publishing | Phase::Conflict => {
                        out.push(Effect::Send {
                            peer,
                            msg: Message::TransferVerified { offer },
                        })
                    }
                    _ => {}
                }
                return;
            }
        }
        // Tawaran baru.
        let limit = self.limits.max_file_bytes(env.route);
        if let Err(why) = Self::check_manifest(entries, hashes, limit) {
            reject(out, why);
            return;
        }
        let prompts = self
            .xfers
            .values()
            .filter(|x| x.phase == Phase::AwaitUser)
            .count();
        let full = !self.has_slot((purpose == Purpose::Clipboard).then_some(offer));
        if full
            || (!self.auto_accept && prompts >= MAX_PENDING_PROMPTS)
            || !self.make_room(peer, offer)
        {
            reject(out, RejectReason::Busy);
            return;
        }
        let top = top_level(entries);
        let names: Vec<String> = top.iter().map(|(_, n)| n.clone()).collect();
        let seq = self.bump();
        self.xfers.insert(
            offer,
            Xfer {
                seq,
                offer,
                role: Role::In,
                peer,
                peer2: None,
                destination: self.me.id,
                origin: origin.clone(),
                purpose,
                phase: Phase::AwaitUser,
                terminal: None,
                paths: Vec::new(),
                entries: entries.to_vec(),
                hashes: hashes.to_vec(),
                top,
                label: label_of(&names),
                total: file_total(entries),
                done: 0,
                flags: JobFlags::new(false),
                deadline: Some(now + ANSWER_TIMEOUT),
                conflict_deadline: None,
                claimed: [false; 2],
                retries: 0,
                conflicts: Vec::new(),
                outcomes: BTreeMap::new(),
                partial: None,
                last_emit: None,
                dirty: false,
                finished_at: None,
            },
        );
        if self.auto_accept {
            self.accept_in(now, offer, out);
        } else {
            self.emit(now, offer, true, out);
        }
    }

    /// Pastikan ada tempat untuk catatan tawaran baru `offer` dari `peer`
    /// (`MAX_XFERS_PER_PEER`): gusur catatan berakhir tertua milik peer itu bila
    /// perlu. `false` = semua catatan peer itu masih aktif.
    fn make_room(&mut self, peer: DeviceId, offer: OfferId) -> bool {
        if self.xfers.contains_key(&offer) {
            return true; // menimpa catatan berakhir dengan id sama
        }
        let mine = |x: &&Xfer| x.peer == peer && x.role != Role::Out;
        if self.xfers.values().filter(mine).count() < MAX_XFERS_PER_PEER {
            return true;
        }
        let oldest = self
            .xfers
            .values()
            .filter(mine)
            .filter(|x| x.is_terminal())
            .min_by_key(|x| (x.finished_at, x.seq))
            .map(|x| x.offer);
        match oldest {
            Some(o) => {
                self.xfers.remove(&o);
                true
            }
            None => false,
        }
    }

    fn resume_in(
        &mut self,
        now: Instant,
        offer: OfferId,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let peer = x.peer;
        if x.entries != entries || x.hashes != hashes {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(RejectReason::InvalidManifest)),
            });
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "manifest_changed".into(),
                },
                CleanupReason::Failed,
                None,
                None,
                out,
            );
            return;
        }
        self.renew_flags(offer);
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        x.phase = Phase::Preparing;
        x.deadline = x.clipboard_deadline(now);
        out.push(Effect::StartReceive {
            offer,
            peer,
            entries: x.entries.clone(),
            hashes: x.hashes.clone(),
            resume: true,
            flags: x.flags.clone(),
            route: self.peers.get(&peer).map_or(RouteClass::Slow, |e| e.route),
        });
        self.emit(now, offer, true, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn offer_relay(
        &mut self,
        now: Instant,
        peer: DeviceId,
        env: &PeerEnv,
        offer: OfferId,
        origin: &Origin,
        destination: DeviceId,
        purpose: Purpose,
        entries: &[EntryWire],
        hashes: &[[u8; 32]],
        out: &mut Vec<Effect>,
    ) {
        let reject = |out: &mut Vec<Effect>, why: RejectReason| {
            out.push(Effect::Send {
                peer,
                msg: answer(offer, false, None, Some(why)),
            });
        };
        let envc = self.peers.get(&destination).cloned();
        let Some(envc) =
            envc.filter(|e| e.connected && destination != peer && !env.peer_is_controller)
        else {
            reject(out, RejectReason::Unsupported);
            return;
        };
        if !receive_allowed(&env.perms, purpose) || !send_allowed(&envc.perms, purpose) {
            reject(out, RejectReason::NoPermission);
            return;
        }
        if let Some(x) = self.xfers.get(&offer) {
            if !x.is_terminal() {
                if !(x.role == Role::Relay && x.peer == peer) {
                    reject(out, RejectReason::Declined);
                }
                return;
            }
        }
        let limit = self
            .limits
            .max_file_bytes(env.route)
            .min(self.limits.max_file_bytes(envc.route));
        if let Err(why) = Self::check_manifest(entries, hashes, limit) {
            reject(out, why);
            return;
        }
        if !self.has_slot((purpose == Purpose::Clipboard).then_some(offer))
            || !self.make_room(peer, offer)
        {
            reject(out, RejectReason::Busy);
            return;
        }
        let top = top_level(entries);
        let names: Vec<String> = top.iter().map(|(_, n)| n.clone()).collect();
        let seq = self.bump();
        self.xfers.insert(
            offer,
            Xfer {
                seq,
                offer,
                role: Role::Relay,
                peer,
                peer2: Some(destination),
                destination,
                origin: origin.clone(),
                purpose,
                phase: Phase::Offered,
                terminal: None,
                paths: Vec::new(),
                entries: entries.to_vec(),
                hashes: hashes.to_vec(),
                top,
                label: label_of(&names),
                total: file_total(entries),
                done: 0,
                flags: JobFlags::new(envc.lease_active),
                deadline: Some(now + ANSWER_TIMEOUT),
                conflict_deadline: None,
                claimed: [false; 2],
                retries: 0,
                conflicts: Vec::new(),
                outcomes: BTreeMap::new(),
                partial: None,
                last_emit: None,
                dirty: false,
                finished_at: None,
            },
        );
        let msg = offer_msg(&self.xfers[&offer]);
        out.push(Effect::Send {
            peer: destination,
            msg,
        });
        self.emit(now, offer, true, out);
    }

    // ---------------------------------------------------------- jawaban dst.

    #[allow(clippy::too_many_arguments)]
    fn on_answer(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        accept: bool,
        resume: Option<(u32, u64)>,
        why: Option<RejectReason>,
        raw: &Message,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        let (role, from_ok) = match x.role {
            Role::Out => (Role::Out, x.peer == peer),
            Role::Relay => (Role::Relay, x.peer2 == Some(peer)),
            Role::In => return,
        };
        if !from_ok || x.phase != Phase::Offered {
            return;
        }
        let first = x.peer;
        if !accept {
            let why = why.unwrap_or(RejectReason::Declined);
            let term = if why == RejectReason::Declined {
                TransferState::Cancelled
            } else {
                TransferState::Failed {
                    why: reject_text(why).into(),
                }
            };
            if role == Role::Relay {
                out.push(Effect::Send {
                    peer: first,
                    msg: raw.clone(),
                });
            }
            self.end(now, offer, term, CleanupReason::Cancelled, None, None, out);
            return;
        }
        if !self.out_allowed(offer) {
            if role == Role::Relay {
                out.push(Effect::Send {
                    peer: first,
                    msg: answer(offer, false, None, Some(RejectReason::NoPermission)),
                });
                self.revoke_quiet(now, offer, out);
                return;
            }
            self.revoke(now, offer, out);
            return;
        }
        let Some(done) = done_from(&x.entries, x.total, resume) else {
            self.end(
                now,
                offer,
                TransferState::Failed {
                    why: "bad_resume".into(),
                },
                CleanupReason::Failed,
                Some(CancelReason::Error),
                None,
                out,
            );
            return;
        };
        let x = self.xfers.get_mut(&offer).expect("ada");
        x.done = done;
        x.phase = Phase::Accepted;
        x.deadline = x.clipboard_deadline(now);
        let flags = x.flags.clone();
        match role {
            Role::Out => {
                let route = self.peers.get(&peer).map_or(RouteClass::Slow, |e| e.route);
                out.push(Effect::StartSend {
                    offer,
                    peer,
                    resume,
                    flags,
                    route,
                });
            }
            _ => {
                let rt = |d: DeviceId| self.peers.get(&d).map_or(RouteClass::Slow, |e| e.route);
                out.push(Effect::Send {
                    peer: first,
                    msg: raw.clone(),
                });
                out.push(Effect::StartRelay {
                    offer,
                    from: first,
                    to: peer,
                    resume,
                    flags,
                    route_from: rt(first),
                    route_to: rt(peer),
                });
            }
        }
        self.emit(now, offer, true, out);
    }

    fn on_peer_cancel(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        why: CancelReason,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        if x.is_terminal() || !x.involves(peer) {
            return;
        }
        let term = if why == CancelReason::User {
            TransferState::Cancelled
        } else {
            TransferState::Failed {
                why: cancel_text(why).into(),
            }
        };
        let relay_forward = x.role == Role::Relay;
        // Relay meneruskan alasan asli ke kaki lain; selain itu tidak ada pesan.
        self.end(
            now,
            offer,
            term,
            CleanupReason::Cancelled,
            relay_forward.then_some(why),
            Some(peer),
            out,
        );
    }

    fn on_verified(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        raw: &Message,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get_mut(&offer) else {
            return;
        };
        let live = matches!(
            x.phase,
            Phase::Offered | Phase::Accepted | Phase::Running | Phase::Suspended
        );
        match x.role {
            Role::Out if x.peer == peer && live => {}
            Role::Relay if x.peer2 == Some(peer) && live => {
                out.push(Effect::Send {
                    peer: x.peer,
                    msg: raw.clone(),
                });
            }
            _ => return,
        }
        x.phase = Phase::Verified;
        x.deadline = x.clipboard_deadline(now);
        x.done = x.total;
        self.emit(now, offer, true, out);
    }

    fn on_done(
        &mut self,
        now: Instant,
        peer: DeviceId,
        offer: OfferId,
        entries: &[(u32, EntryOutcome)],
        raw: &Message,
        out: &mut Vec<Effect>,
    ) {
        let Some(x) = self.xfers.get(&offer) else {
            return;
        };
        if x.is_terminal() || x.phase == Phase::Queued || x.phase == Phase::Manifesting {
            return;
        }
        let sender_ok = match x.role {
            Role::Out => x.peer == peer,
            Role::Relay => x.peer2 == Some(peer),
            Role::In => false,
        };
        if !sender_ok {
            return;
        }
        if x.purpose == Purpose::Clipboard {
            if x.phase != Phase::Verified {
                return;
            }
            if entries.len() != x.top.len()
                || !entries
                    .iter()
                    .zip(&x.top)
                    .all(|((id, outcome), (expected, _))| {
                        id == expected && matches!(outcome, EntryOutcome::Published { .. })
                    })
            {
                self.end(
                    now,
                    offer,
                    TransferState::Failed {
                        why: "verify_failed".into(),
                    },
                    CleanupReason::Failed,
                    Some(CancelReason::VerifyFailed),
                    None,
                    out,
                );
                return;
            }
        }
        if x.role == Role::Relay {
            out.push(Effect::Send {
                peer: x.peer,
                msg: raw.clone(),
            });
        }
        let results: Vec<EntryResult> = entries
            .iter()
            .filter_map(|(i, o)| {
                x.name_of(*i).map(|n| EntryResult {
                    entry: n.to_owned(),
                    outcome: o.into(),
                })
            })
            .collect();
        if let Some(x) = self.xfers.get_mut(&offer) {
            x.done = x.total;
        }
        self.end(
            now,
            offer,
            TransferState::Done { entries: results },
            CleanupReason::Completed,
            None,
            None,
            out,
        );
    }
}

fn offer_msg(x: &Xfer) -> Message {
    Message::TransferOffer {
        offer: x.offer,
        origin: x.origin.clone(),
        destination: x.destination,
        purpose: x.purpose,
        entries: x.entries.clone(),
        hashes: x.hashes.clone(),
    }
}

fn notice(code: &'static str, message: &str) -> Effect {
    Effect::Emit(EngineEvent::Notice {
        code,
        message: message.to_owned(),
    })
}

/// Mengirim: `files_send`; clipboard-file juga butuh `clip_read`.
fn send_allowed(p: &Perms, purpose: Purpose) -> bool {
    p.files_send && (purpose != Purpose::Clipboard || p.clip_read)
}

/// Menerima: `files_receive`; clipboard-file juga butuh `clip_write`.
fn receive_allowed(p: &Perms, purpose: Purpose) -> bool {
    p.files_receive && (purpose != Purpose::Clipboard || p.clip_write)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{decode, encode, MAX_MSG_BYTES};

    const ME: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];
    const C: DeviceId = [3; 32];
    const OFFER: OfferId = [7; 16];

    fn all_perms() -> Perms {
        Perms {
            control: true,
            broadcast: true,
            clip_read: true,
            clip_write: true,
            files_send: true,
            files_receive: true,
        }
    }

    fn env(perms: Perms, route: RouteClass, controller: bool) -> PeerEnv {
        PeerEnv {
            connected: true,
            perms,
            route,
            peer_is_controller: controller,
            lease_active: false,
        }
    }

    fn mgr() -> TransferMgr {
        TransferMgr::new(
            Origin {
                id: ME,
                name: "me".into(),
            },
            Limits::default(),
        )
    }

    /// Mgr dengan B (pengendali/hub bagi kita) dan C tersambung, semua izin.
    fn mgr_with(peers: &[(DeviceId, bool)]) -> (TransferMgr, Instant) {
        let now = Instant::now();
        let mut m = mgr();
        for (p, controller) in peers {
            m.set_peer(now, *p, env(all_perms(), RouteClass::Fast, *controller));
        }
        (m, now)
    }

    fn fw(path: &str, size: u64) -> EntryWire {
        EntryWire {
            path: path.into(),
            kind: EntryKindWire::File,
            size,
        }
    }

    fn dw(path: &str) -> EntryWire {
        EntryWire {
            path: path.into(),
            kind: EntryKindWire::Directory,
            size: 0,
        }
    }

    fn offer_to(dest: DeviceId, origin: DeviceId, entries: Vec<EntryWire>) -> Message {
        let files = entries
            .iter()
            .filter(|e| e.kind == EntryKindWire::File)
            .count();
        Message::TransferOffer {
            offer: OFFER,
            origin: Origin {
                id: origin,
                name: "o".into(),
            },
            destination: dest,
            purpose: Purpose::Drop,
            entries,
            hashes: vec![[9; 32]; files],
        }
    }

    fn msgs(effects: &[Effect], peer: DeviceId) -> Vec<Message> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Send { peer: p, msg } if *p == peer => Some(msg.clone()),
                _ => None,
            })
            .collect()
    }

    fn states(effects: &[Effect]) -> Vec<TransferState> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Emit(EngineEvent::Transfer { state, .. }) => Some(state.clone()),
                _ => None,
            })
            .collect()
    }

    fn count(effects: &[Effect], f: impl Fn(&Effect) -> bool) -> usize {
        effects.iter().filter(|e| f(e)).count()
    }

    fn is_cleanup(e: &Effect) -> bool {
        matches!(e, Effect::Cleanup { .. })
    }

    /// Generasi percobaan terkini tawaran `OFFER` (yang dilaporkan pekerja terkini).
    fn cur(m: &TransferMgr) -> u64 {
        m.xfers.get(&OFFER).expect("ada").flags.attempt
    }

    fn view(m: &TransferMgr) -> TransferView {
        m.views().into_iter().next().expect("ada tampilan")
    }

    fn state_of(m: &TransferMgr, offer: OfferId) -> TransferState {
        m.views()
            .into_iter()
            .find(|v| v.offer == offer)
            .expect("ada")
            .state
    }

    fn start_receive(effects: &[Effect]) -> Option<(bool, JobFlags)> {
        effects.iter().find_map(|e| match e {
            Effect::StartReceive { resume, flags, .. } => Some((*resume, flags.clone())),
            _ => None,
        })
    }

    fn publish_of(effects: &[Effect]) -> Option<Vec<(u32, PublishAction)>> {
        effects.iter().find_map(|e| match e {
            Effect::Publish { actions, .. } => Some(actions.clone()),
            _ => None,
        })
    }

    /// Terima tawaran masuk dari B sampai `Accepted`; kembalikan efek akhir.
    fn receive_until_accepted(
        m: &mut TransferMgr,
        now: Instant,
        entries: Vec<EntryWire>,
        pos: Option<(u32, u64)>,
    ) {
        m.set_auto_accept(true);
        let e = m.on_message(now, B, &offer_to(ME, B, entries));
        assert!(start_receive(&e).is_some(), "{e:?}");
        let e = m.receiver_ready(now, OFFER, cur(m), Ok(pos));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer { accept: true, .. }]
        ));
    }

    fn validated(entries: &[(&str, EntryKind, u64)]) -> ValidatedManifest {
        transfer_manifest::validate(
            entries
                .iter()
                .map(|(p, k, s)| ManifestEntry {
                    path: (*p).into(),
                    kind: *k,
                    size: *s,
                })
                .collect(),
        )
        .unwrap()
    }

    /// Keluar: SendFiles sampai `Offered` terkirim.
    fn send_until_offered(m: &mut TransferMgr, now: Instant, size: u64) -> Vec<Effect> {
        let e = m.send_files(
            now,
            OFFER,
            B,
            B,
            vec![PathBuf::from("/x/a.txt")],
            Purpose::Drop,
        );
        assert!(matches!(e[0], Effect::BuildManifest { .. }), "{e:?}");
        m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[("a.txt", EntryKind::File, size)]),
                hashes: vec![[9; 32]],
            },
        )
    }

    // ------------------------------------------------------------ alur keluar

    #[test]
    fn alur_keluar_lengkap_sampai_done() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        let e = send_until_offered(&mut m, now, 100);
        let sent = msgs(&e, B);
        let Message::TransferOffer {
            origin,
            destination,
            entries,
            hashes,
            ..
        } = &sent[0]
        else {
            panic!("{sent:?}")
        };
        assert_eq!((origin.id, *destination), (ME, B));
        assert_eq!((entries.len(), hashes.len()), (1, 1));
        assert_eq!(state_of(&m, OFFER), TransferState::Offered);
        // Data boleh tiba sebelum jawaban (parkir), sekali pakai.
        assert_eq!(m.claim_data_connection(now, B, OFFER), Ok(DataRole::Send));
        assert_eq!(
            m.claim_data_connection(now, B, OFFER),
            Err(DataReject::AlreadyClaimed)
        );
        let e = m.on_message(
            now,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 40)),
                why: None,
            },
        );
        let Some(Effect::StartSend { resume, route, .. }) =
            e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
        else {
            panic!("{e:?}")
        };
        assert_eq!((*resume, *route), (Some((0, 40)), RouteClass::Fast));
        assert_eq!(view(&m).done, 40);
        let e = m.progress(now, OFFER, cur(&m), 100);
        assert_eq!(states(&e), vec![TransferState::Running]);
        let e = m.on_message(now, B, &Message::TransferVerified { offer: OFFER });
        assert_eq!(states(&e), vec![TransferState::Verified]);
        let done = Message::TransferDone {
            offer: OFFER,
            entries: vec![(
                0,
                EntryOutcome::Published {
                    renamed: Some("a (2).txt".into()),
                },
            )],
        };
        let e = m.on_message(now, B, &done);
        assert_eq!(count(&e, is_cleanup), 1);
        let TransferState::Done { entries } = state_of(&m, OFFER) else {
            panic!()
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].entry, "a.txt");
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn keluar_tanpa_izin_atau_peer_mati_hanya_notice() {
        let now = Instant::now();
        let mut m = mgr();
        let e = m.send_files(now, OFFER, B, B, vec!["/a".into()], Purpose::Drop);
        assert!(matches!(
            &e[..],
            [Effect::Emit(EngineEvent::Notice {
                code: "files_peer_offline",
                ..
            })]
        ));
        let perms = Perms {
            files_send: false,
            ..all_perms()
        };
        m.set_peer(now, B, env(perms, RouteClass::Fast, false));
        let e = m.send_files(now, OFFER, B, B, vec!["/a".into()], Purpose::Drop);
        assert!(matches!(
            &e[..],
            [Effect::Emit(EngineEvent::Notice {
                code: "files_no_permission",
                ..
            })]
        ));
        assert!(m.views().is_empty());
    }

    #[test]
    fn jawaban_menolak_mengakhiri_dengan_cleanup() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 10);
        let e = m.on_message(
            now,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: false,
                resume: None,
                why: Some(RejectReason::NoSpace),
            },
        );
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "no_space".into()
            }
        );
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn sumber_berubah_membatalkan_dengan_alasan_error() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 10);
        m.on_message(
            now,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 0)),
                why: None,
            },
        );
        let e = m.data_failed(now, OFFER, cur(&m), DataFailure::SourceChanged);
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::Error
            }]
        );
        assert!(matches!(
            e.iter().find(|e| is_cleanup(e)),
            Some(Effect::Cleanup {
                reason: CleanupReason::SourceChanged,
                ..
            })
        ));
        assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
        // Hasil pekerja manifest dengan sumber berubah: tidak pernah ditawarkan.
        let e = m.send_files(now, [8; 16], B, B, vec!["/b".into()], Purpose::Drop);
        assert!(matches!(e[0], Effect::BuildManifest { .. }));
        let e = m.manifest_ready(now, [8; 16], ManifestOutcome::SourceChanged);
        assert!(msgs(&e, B).is_empty());
        assert_eq!(count(&e, is_cleanup), 1);
    }

    // ------------------------------------------------------------ alur masuk

    #[test]
    fn ws4_k2_data_idle_only_advancing_bytes_refresh_deadline() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.set_auto_accept(true);
        let mut manifest = offer_to(ME, B, vec![fw("a.txt", 100)]);
        if let Message::TransferOffer { purpose, .. } = &mut manifest {
            *purpose = Purpose::Clipboard;
        }
        let effects = m.on_message(now, B, &manifest);
        let flags = start_receive(&effects).unwrap().1;
        m.receiver_ready(now, OFFER, flags.attempt, Ok(Some((0, 0))));
        let at = |s| now + Duration::from_secs(s);
        m.progress(at(40), OFFER, flags.attempt, 20);
        m.tick(at(65));
        assert_eq!(state_of(&m, OFFER), TransferState::Running);
        m.progress(at(75), OFFER, flags.attempt, 10);
        m.progress(at(90), OFFER, flags.attempt, 20);
        m.tick(at(100));
        assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn ws4_k2_verified_or_publishing_clipboard_releases_slot_at_deadline() {
        for outgoing in [false, true] {
            let (mut m, now) = mgr_with(&[(B, true)]);
            m.limits.max_concurrent_transfers = 1;
            let path = PathBuf::from("/x/a.txt");
            if outgoing {
                m.send_files(now, OFFER, B, B, vec![path.clone()], Purpose::Clipboard);
                m.manifest_ready(
                    now,
                    OFFER,
                    ManifestOutcome::Ready {
                        manifest: validated(&[("a.txt", EntryKind::File, 100)]),
                        hashes: vec![[9; 32]],
                    },
                );
                m.on_message(
                    now,
                    B,
                    &Message::TransferAnswer {
                        offer: OFFER,
                        accept: true,
                        resume: Some((0, 0)),
                        why: None,
                    },
                );
                m.on_message(now, B, &Message::TransferVerified { offer: OFFER });
            } else {
                m.set_auto_accept(true);
                let mut manifest = offer_to(ME, B, vec![fw("a.txt", 100)]);
                if let Message::TransferOffer { purpose, .. } = &mut manifest {
                    *purpose = Purpose::Clipboard;
                }
                m.on_message(now, B, &manifest);
                m.receiver_ready(now, OFFER, cur(&m), Ok(Some((0, 0))));
                assert!(publish_of(&m.receive_complete(now, OFFER, cur(&m))).is_some());
            }
            m.tick(now + Duration::from_secs(59));
            assert_eq!(state_of(&m, OFFER), TransferState::Verified);
            let expired_at = now + crate::clip_sync::FILE_IDLE;
            let expired = m.tick(expired_at);
            assert_eq!(count(&expired, is_cleanup), 1);
            assert!(msgs(&expired, B).contains(&Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::Timeout,
            }));
            assert_eq!(m.active_count(), 0);
            assert!(m
                .send_files(expired_at, [8; 16], B, B, vec![path], Purpose::Clipboard)
                .iter()
                .any(|effect| matches!(effect, Effect::BuildManifest { .. })));
        }
    }

    #[test]
    fn alur_masuk_manual_lengkap_sampai_done() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        let entries = vec![fw("a.txt", 10), fw("b.txt", 20)];
        let e = m.on_message(now, B, &offer_to(ME, B, entries));
        // Manual: tidak ada StartReceive sampai pengguna menjawab.
        assert!(start_receive(&e).is_none());
        assert_eq!(state_of(&m, OFFER), TransferState::Offered);
        assert_eq!(view(&m).direction, TransferDirection::Receive);
        assert_eq!(m.active_count(), 0);
        // Koneksi data sebelum jawaban pengguna ditolak (bukan Accepted).
        assert_eq!(
            m.claim_data_connection(now, B, OFFER),
            Err(DataReject::BadState)
        );
        let e = m.answer(now, OFFER, true);
        assert!(start_receive(&e).is_some());
        assert_eq!(m.active_count(), 1);
        let e = m.receiver_ready(now, OFFER, cur(&m), Ok(Some((0, 0))));
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 0)),
                why: None
            }]
        );
        assert_eq!(
            m.claim_data_connection(now, B, OFFER),
            Ok(DataRole::Receive)
        );
        m.progress(now, OFFER, cur(&m), 5);
        let e = m.receive_complete(now, OFFER, cur(&m));
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferVerified { offer: OFFER }]
        );
        assert_eq!(
            publish_of(&e).unwrap(),
            vec![(0, PublishAction::Keep), (1, PublishAction::Keep)]
        );
        let e = m.publish_finished(
            now,
            OFFER,
            vec![
                (0, PublishOutcome::Published { renamed: None }),
                (1, PublishOutcome::Published { renamed: None }),
            ],
        );
        let sent = msgs(&e, B);
        assert!(matches!(&sent[0], Message::TransferDone { entries, .. } if entries.len() == 2));
        assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn terima_otomatis_langsung_start_receive() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.set_auto_accept(true);
        let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
        let (resume, _) = start_receive(&e).expect("StartReceive");
        assert!(!resume);
        assert_eq!(state_of(&m, OFFER), TransferState::Accepted);
    }

    #[test]
    fn tolak_pengguna_dan_tolak_tanpa_izin() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
        let e = m.answer(now, OFFER, false);
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferAnswer {
                offer: OFFER,
                accept: false,
                resume: None,
                why: Some(RejectReason::Declined)
            }]
        );
        assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
        // Tanpa izin files_receive: NoPermission, tidak ada transfer.
        let (mut m, now) = mgr_with(&[]);
        let perms = Perms {
            files_receive: false,
            ..all_perms()
        };
        m.set_peer(now, B, env(perms, RouteClass::Fast, true));
        let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferAnswer {
                offer: OFFER,
                accept: false,
                resume: None,
                why: Some(RejectReason::NoPermission)
            }]
        );
        assert!(m.views().is_empty());
        // Peer tak dikenal: NoPermission juga.
        let mut m = mgr();
        let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::NoPermission),
                ..
            }]
        ));
    }

    #[test]
    fn clipboard_file_butuh_clip_write() {
        let (mut m, now) = mgr_with(&[]);
        let perms = Perms {
            clip_write: false,
            ..all_perms()
        };
        m.set_peer(now, B, env(perms, RouteClass::Fast, true));
        let mut offer = offer_to(ME, B, vec![fw("a", 1)]);
        if let Message::TransferOffer { purpose, .. } = &mut offer {
            *purpose = Purpose::Clipboard;
        }
        let e = m.on_message(now, B, &offer);
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::NoPermission),
                ..
            }]
        ));
    }

    #[test]
    fn manifest_tak_sah_dan_hash_salah_jumlah_ditolak() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        let bad_path = offer_to(ME, B, vec![fw("../x", 1)]);
        let e = m.on_message(now, B, &bad_path);
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::InvalidManifest),
                ..
            }]
        ));
        let mut few = offer_to(ME, B, vec![fw("a", 1), fw("b", 1)]);
        if let Message::TransferOffer { hashes, .. } = &mut few {
            hashes.pop();
        }
        let e = m.on_message(now, B, &few);
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::InvalidManifest),
                ..
            }]
        ));
        let e = m.on_message(now, B, &offer_to(ME, B, vec![]));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::InvalidManifest),
                ..
            }]
        ));
        assert!(m.views().is_empty());
    }

    // ------------------------------------------------------------ batas

    #[test]
    fn batas_bersamaan_masuk_busy_keluar_antre() {
        let (mut m, now) = mgr_with(&[(B, true), (C, true)]);
        m.set_auto_accept(true);
        let offer_n = |n: u8| {
            let mut o = offer_to(ME, B, vec![fw("a", 1)]);
            if let Message::TransferOffer { offer, .. } = &mut o {
                *offer = [n; 16];
            }
            o
        };
        assert!(start_receive(&m.on_message(now, B, &offer_n(1))).is_some());
        assert!(start_receive(&m.on_message(now, B, &offer_n(2))).is_some());
        assert_eq!(m.active_count(), 2);
        // Ketiga: Busy.
        let e = m.on_message(now, B, &offer_n(3));
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferAnswer {
                offer: [3; 16],
                accept: false,
                resume: None,
                why: Some(RejectReason::Busy)
            }]
        );
        // SendFiles ketiga: antre lokal (tanpa BuildManifest), jalan setelah slot bebas.
        let e = m.send_files(now, [4; 16], C, C, vec!["/z".into()], Purpose::Drop);
        assert_eq!(count(&e, |e| matches!(e, Effect::BuildManifest { .. })), 0);
        assert_eq!(state_of(&m, [4; 16]), TransferState::Queued);
        assert_eq!(states(&e), vec![TransferState::Queued]);
        let e = m.cancel(now, [1; 16]);
        assert_eq!(state_of(&m, [4; 16]), TransferState::Preparing);
        assert!(states(&e).contains(&TransferState::Preparing));
        assert!(!states(&e).contains(&TransferState::Offered));
        assert!(matches!(
            e.iter().find(|e| matches!(e, Effect::BuildManifest { .. })),
            Some(Effect::BuildManifest { offer, .. }) if *offer == [4; 16]
        ));
        assert_eq!(m.active_count(), 2);
    }

    /// C-2 (review akhir): offer+cancel berulang dari satu peer tidak boleh
    /// menumpuk catatan (dan manifest) tanpa batas.
    #[test]
    fn offer_cancel_berulang_catatan_dan_memori_terbatas() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        let entries: Vec<EntryWire> = (0..200).map(|i| fw(&format!("f{i}"), 1)).collect();
        for n in 0..1000u32 {
            let id = {
                let mut id = [0u8; 16];
                id[..4].copy_from_slice(&n.to_be_bytes());
                id
            };
            let mut o = offer_to(ME, B, entries.clone());
            if let Message::TransferOffer { offer, .. } = &mut o {
                *offer = id;
            }
            m.on_message(now, B, &o);
            m.on_message(
                now,
                B,
                &Message::TransferCancel {
                    offer: id,
                    why: CancelReason::User,
                },
            );
            assert!(m.xfers.len() <= MAX_XFERS_PER_PEER, "putaran {n}");
        }
        assert!(m
            .xfers
            .values()
            .all(|x| x.is_terminal() && x.entries.is_empty() && x.hashes.is_empty()));
        assert_eq!(m.views().len(), MAX_XFERS_PER_PEER);
    }

    #[test]
    fn catatan_peer_penuh_aktif_semua_ditolak_busy() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.set_limits(Limits {
            max_concurrent_transfers: 100,
            ..Limits::default()
        });
        m.set_auto_accept(true);
        for n in 0..=MAX_XFERS_PER_PEER as u8 {
            let mut o = offer_to(ME, B, vec![fw("a", 1)]);
            if let Message::TransferOffer { offer, .. } = &mut o {
                *offer = [n; 16];
            }
            let e = m.on_message(now, B, &o);
            let busy = matches!(
                msgs(&e, B).as_slice(),
                [Message::TransferAnswer {
                    why: Some(RejectReason::Busy),
                    ..
                }]
            );
            assert_eq!(busy, n as usize == MAX_XFERS_PER_PEER, "tawaran {n}");
        }
        assert_eq!(m.active_count(), MAX_XFERS_PER_PEER);
    }

    /// C-2 jalur relay: batas catatan per peer juga berlaku di `offer_relay`.
    #[test]
    fn relay_catatan_per_peer_terbatas() {
        let relay = |n: u32| {
            let mut o = offer_to(C, B, (0..200).map(|i| fw(&format!("f{i}"), 1)).collect());
            if let Message::TransferOffer { offer, .. } = &mut o {
                offer[..4].copy_from_slice(&n.to_be_bytes());
            }
            o
        };
        // Tawaran relay berulang yang berakhir: catatan dan manifest tetap terbatas.
        let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
        for n in 0..1000u32 {
            let o = relay(n);
            let Message::TransferOffer { offer, .. } = o else {
                unreachable!()
            };
            m.on_message(now, B, &o);
            m.on_message(
                now,
                B,
                &Message::TransferCancel {
                    offer,
                    why: CancelReason::User,
                },
            );
            assert!(m.xfers.len() <= MAX_XFERS_PER_PEER, "putaran {n}");
        }
        assert!(m
            .xfers
            .values()
            .all(|x| x.role == Role::Relay && x.is_terminal() && x.entries.is_empty()));
        // Semua catatan relay aktif: tawaran berikutnya ditolak Busy.
        let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
        m.set_limits(Limits {
            max_concurrent_transfers: 100,
            ..Limits::default()
        });
        for n in 0..=MAX_XFERS_PER_PEER as u32 {
            let e = m.on_message(now, B, &relay(n));
            let busy = matches!(
                msgs(&e, B).as_slice(),
                [Message::TransferAnswer {
                    why: Some(RejectReason::Busy),
                    ..
                }]
            );
            assert_eq!(busy, n as usize == MAX_XFERS_PER_PEER, "tawaran {n}");
        }
    }

    #[test]
    fn manual_menjawab_terima_saat_penuh_busy() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.set_limits(Limits {
            max_concurrent_transfers: 1,
            ..Limits::default()
        });
        m.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
        // Tawaran kedua datang saat pertama masih menunggu pengguna: diterima
        // (belum memakai slot), tapi hanya satu yang bisa diterima.
        let mut second = offer_to(ME, B, vec![fw("b", 1)]);
        if let Message::TransferOffer { offer, .. } = &mut second {
            *offer = [5; 16];
        }
        m.on_message(now, B, &second);
        assert!(start_receive(&m.answer(now, OFFER, true)).is_some());
        let e = m.answer(now, [5; 16], true);
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::Busy),
                ..
            }]
        ));
    }

    #[test]
    fn batas_ukuran_rute_cepat_vs_lambat_masuk() {
        let limits = Limits::default();
        let now = Instant::now();
        let big = limits.max_file_bytes_slow + 1;
        for (route, expect_reject) in [(RouteClass::Slow, true), (RouteClass::Fast, false)] {
            let mut m = mgr();
            m.set_peer(now, B, env(all_perms(), route, true));
            let e = m.on_message(now, B, &offer_to(ME, B, vec![fw("big", big)]));
            let rejected = matches!(
                msgs(&e, B).as_slice(),
                [Message::TransferAnswer {
                    accept: false,
                    why: Some(RejectReason::Unsupported),
                    ..
                }]
            );
            assert_eq!(rejected, expect_reject, "{route:?}");
            assert_eq!(m.views().len(), usize::from(!expect_reject));
        }
        // Tepat di batas lolos di rute lambat.
        let mut m = mgr();
        m.set_peer(now, B, env(all_perms(), RouteClass::Slow, true));
        m.on_message(
            now,
            B,
            &offer_to(ME, B, vec![fw("ok", limits.max_file_bytes_slow)]),
        );
        assert_eq!(m.views().len(), 1);
    }

    #[test]
    fn batas_ukuran_keluar_tidak_ditawarkan_dengan_notice() {
        let now = Instant::now();
        let big = Limits::default().max_file_bytes_slow + 1;
        let mut m = mgr();
        m.set_peer(now, B, env(all_perms(), RouteClass::Slow, false));
        m.send_files(now, OFFER, B, B, vec!["/big".into()], Purpose::Drop);
        let e = m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[("big", EntryKind::File, big)]),
                hashes: vec![[0; 32]],
            },
        );
        assert!(msgs(&e, B).is_empty(), "tidak boleh ditawarkan");
        let notice_msg = e.iter().find_map(|e| match e {
            Effect::Emit(EngineEvent::Notice { code, message }) => Some((*code, message.clone())),
            _ => None,
        });
        let (code, message) = notice_msg.expect("Notice");
        assert_eq!(code, "file_too_large");
        assert!(message.contains("IP route"), "{message}");
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
        // Rute cepat: berkas sama lolos.
        m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
        m.send_files(now, [2; 16], B, B, vec!["/big".into()], Purpose::Drop);
        let e = m.manifest_ready(
            now,
            [2; 16],
            ManifestOutcome::Ready {
                manifest: validated(&[("big", EntryKind::File, big)]),
                hashes: vec![[0; 32]],
            },
        );
        assert_eq!(msgs(&e, B).len(), 1);
    }

    // ------------------------------------------------------------ konflik

    fn to_conflict(m: &mut TransferMgr, now: Instant) {
        receive_until_accepted(m, now, vec![fw("a.txt", 1), fw("b.txt", 1)], Some((0, 0)));
        m.receive_complete(now, OFFER, cur(m));
        let e = m.publish_finished(
            now,
            OFFER,
            vec![
                (0, PublishOutcome::Published { renamed: None }),
                (1, PublishOutcome::Conflict),
            ],
        );
        assert!(msgs(&e, B).is_empty(), "Done belum boleh dikirim");
        assert_eq!(
            state_of(m, OFFER),
            TransferState::Conflict {
                entries: vec!["b.txt".into()]
            }
        );
    }

    #[test]
    fn retries_share_the_first_conflict_deadline_even_after_a_slow_initial_save() {
        for retry_seconds in [291, 301] {
            let (mut m, now) = mgr_with(&[(B, true)]);
            receive_until_accepted(
                &mut m,
                now,
                vec![fw("a.txt", 1), fw("b.txt", 1)],
                Some((0, 0)),
            );
            m.receive_complete(now, OFFER, cur(&m));
            let first = now + Duration::from_secs(119);
            let deadline = first + CONFLICT_TIMEOUT;
            m.publish_finished(
                first,
                OFFER,
                vec![
                    (0, PublishOutcome::Published { renamed: None }),
                    (1, PublishOutcome::Conflict),
                ],
            );
            assert_eq!(view(&m).answer_deadline, Some(deadline));
            let retry = first + Duration::from_secs(290);
            let effects = m.resolve(retry, OFFER, vec![("b.txt".into(), EntryAction::Retry)]);
            assert!(publish_of(&effects).is_some());
            assert_eq!(view(&m).answer_deadline, None);
            let result_at = first + Duration::from_secs(retry_seconds);
            let effects = m.publish_finished(result_at, OFFER, vec![(1, PublishOutcome::Conflict)]);
            if result_at < deadline {
                assert_eq!(view(&m).answer_deadline, Some(deadline));
                assert!(m.tick(deadline - Duration::from_millis(1)).is_empty());
                assert_eq!(count(&m.tick(deadline), is_cleanup), 1);
            } else {
                assert_eq!(count(&effects, is_cleanup), 1);
            }
            let stopped = view(&m);
            assert_eq!(
                stopped.state,
                TransferState::Failed {
                    why: "conflict_timeout".into()
                }
            );
            assert_eq!(stopped.received_results().unwrap()[0].entry, "a.txt");
            assert_eq!(stopped.answer_deadline, None);
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn mixed_conflict_choices_keep_omitted_entries_staged_until_explicitly_resolved() {
        use crate::transfer_storage::Receiver;
        use sha2::{Digest, Sha256};
        use std::fs;

        for finish in ["skip", "rename", "cancel", "expire", "late_apply"] {
            let (mut m, now) = mgr_with(&[(B, true)]);
            receive_until_accepted(
                &mut m,
                now,
                vec![fw("a.txt", 1), fw("b.txt", 1)],
                Some((0, 0)),
            );
            let initial = m.receive_complete(now, OFFER, cur(&m));
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().canonicalize().unwrap();
            let manifest =
                validated(&[("a.txt", EntryKind::File, 1), ("b.txt", EntryKind::File, 1)]);
            let mut rx =
                Receiver::begin(&dir, manifest, vec![Sha256::digest(b"x").into(); 2], 2).unwrap();
            for _ in 0..2 {
                rx.write_chunk(rx.position().unwrap(), b"x").unwrap();
            }
            fs::write(dir.join("a.txt"), b"first").unwrap();
            fs::write(dir.join("b.txt"), b"second").unwrap();
            let result = rx
                .publish_entries(&publish_of(&initial).unwrap(), || Ok(()))
                .unwrap();
            m.publish_finished(now, OFFER, result);
            fs::rename(dir.join("a.txt"), dir.join("moved.txt")).unwrap();
            let choices = m.resolve(
                now,
                OFFER,
                vec![
                    ("a.txt".into(), EntryAction::Rename(".tetituts-x".into())),
                    ("b.txt".into(), EntryAction::Rename("b2.txt".into())),
                ],
            );
            assert!(choices.iter().any(|e| matches!(e,
                Effect::Emit(EngineEvent::Notice { code: "invalid_name", message })
                if message.contains("a.txt"))));
            let result = rx
                .publish_entries(&publish_of(&choices).unwrap(), || Ok(()))
                .unwrap();
            assert_eq!(result.len(), 1);
            m.publish_finished(now, OFFER, result);
            let v = view(&m);
            assert_eq!(
                v.state,
                TransferState::Conflict {
                    entries: vec!["a.txt".into()]
                }
            );
            assert_eq!(v.answer_deadline, Some(now + CONFLICT_TIMEOUT));
            assert_eq!(v.partial.as_ref().unwrap().total, 2);
            assert_eq!(
                v.received_results().unwrap(),
                [EntryResult {
                    entry: "b.txt".into(),
                    outcome: EntryOutcome::Published {
                        renamed: Some("b2.txt".into())
                    }
                    .into(),
                }]
            );
            assert_eq!(rx.pending(), vec![0]);
            assert!(rx
                .publish_entries(&[], || panic!("no choice"))
                .unwrap()
                .is_empty());
            assert!(!dir.join("a.txt").exists());
            let after = now + CONFLICT_TIMEOUT + Duration::from_secs(1);
            if matches!(finish, "cancel" | "expire" | "late_apply") {
                let effects = match finish {
                    "cancel" => m.cancel(now, OFFER),
                    "expire" => m.tick(after),
                    _ => m.resolve(after, OFFER, vec![("a.txt".into(), EntryAction::Retry)]),
                };
                assert_eq!(count(&effects, is_cleanup), 1);
                assert!(publish_of(&effects).is_none());
                let final_view = view(&m);
                assert_eq!(final_view.answer_deadline, None);
                assert_eq!(final_view.partial, v.partial);
                assert_eq!(
                    final_view.state,
                    if finish == "cancel" {
                        TransferState::Cancelled
                    } else {
                        TransferState::Failed {
                            why: "conflict_timeout".into(),
                        }
                    }
                );
                rx.cancel().unwrap();
            } else {
                let action = if finish == "skip" {
                    EntryAction::Skip
                } else {
                    EntryAction::Rename("a2.txt".into())
                };
                let e = m.resolve(now, OFFER, vec![("a.txt".into(), action)]);
                let result = rx
                    .publish_entries(&publish_of(&e).unwrap(), || Ok(()))
                    .unwrap();
                m.publish_finished(now, OFFER, result);
                let done = view(&m);
                assert!(done.partial.is_none());
                assert!(
                    matches!(done.state, TransferState::Done { entries } if entries.len() == 2)
                );
            }
            assert!(!dir.join("a.txt").exists());
            assert_eq!(dir.join("a2.txt").exists(), finish == "rename");
            assert_eq!(fs::read(dir.join("b2.txt")).unwrap(), b"x");
            assert_eq!(fs::read(dir.join("moved.txt")).unwrap(), b"first");
            assert_eq!(fs::read(dir.join("b.txt")).unwrap(), b"second");
            assert_eq!(
                fs::read_dir(&dir).unwrap().count(),
                if finish == "rename" { 4 } else { 3 }
            );
        }
    }

    #[test]
    fn konflik_resolve_rename_skip_retry_dan_batal() {
        // Rename.
        let (mut m, now) = mgr_with(&[(B, true)]);
        to_conflict(&mut m, now);
        let e = m.resolve(
            now,
            OFFER,
            vec![
                ("b.txt".into(), EntryAction::Rename("b (2).txt".into())),
                ("a.txt".into(), EntryAction::Skip), // bukan konflik: diabaikan
                ("zzz".into(), EntryAction::Skip),   // tak dikenal: diabaikan
            ],
        );
        assert_eq!(
            publish_of(&e).unwrap(),
            vec![(1, PublishAction::Rename("b (2).txt".into()))]
        );
        let e = m.publish_finished(
            now,
            OFFER,
            vec![(
                1,
                PublishOutcome::Published {
                    renamed: Some("b (2).txt".into()),
                },
            )],
        );
        let Message::TransferDone { entries, .. } = &msgs(&e, B)[0] else {
            panic!()
        };
        assert_eq!(
            entries,
            &vec![
                (0, EntryOutcome::Published { renamed: None }),
                (
                    1,
                    EntryOutcome::Published {
                        renamed: Some("b (2).txt".into())
                    }
                )
            ]
        );
        // Skip.
        let (mut m, now) = mgr_with(&[(B, true)]);
        to_conflict(&mut m, now);
        let e = m.resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Skip)]);
        assert_eq!(publish_of(&e).unwrap(), vec![(1, PublishAction::Skip)]);
        let e = m.publish_finished(now, OFFER, vec![(1, PublishOutcome::Skipped)]);
        let Message::TransferDone { entries, .. } = &msgs(&e, B)[0] else {
            panic!()
        };
        assert_eq!(entries[1], (1, EntryOutcome::Skipped));
        // Retry -> Keep; konflik lagi -> tetap Conflict, lalu batal.
        let (mut m, now) = mgr_with(&[(B, true)]);
        to_conflict(&mut m, now);
        let e = m.resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Retry)]);
        assert_eq!(publish_of(&e).unwrap(), vec![(1, PublishAction::Keep)]);
        let e = m.publish_finished(now, OFFER, vec![(1, PublishOutcome::Conflict)]);
        assert!(matches!(
            states(&e).last(),
            Some(TransferState::Conflict { .. })
        ));
        let e = m.cancel(now, OFFER);
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::User
            }]
        );
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
        // Resolve setelah batal: tidak ada efek.
        assert!(m
            .resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Skip)])
            .is_empty());
    }

    #[test]
    fn pencabutan_izin_sebelum_penerbitan_memblokir_publish() {
        // Dicabut sebelum receive_complete (di Running).
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
        let (_, flags) = {
            let mut last = None;
            for v in m.xfers.values() {
                last = Some((0, v.flags.clone()));
            }
            last.unwrap()
        };
        let perms = Perms {
            files_receive: false,
            ..all_perms()
        };
        let e = m.set_peer(now, B, env(perms, RouteClass::Fast, true));
        assert!(flags.is_cancelled(), "token pembatalan dipasang");
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::Revoked
            }]
        );
        assert!(m.receive_complete(now, OFFER, cur(&m)).is_empty());

        // Dicabut saat Conflict: Resolve tidak menghasilkan Publish.
        let (mut m, now) = mgr_with(&[(B, true)]);
        to_conflict(&mut m, now);
        m.set_peer(now, B, env(perms, RouteClass::Fast, true));
        let e = m.resolve(now, OFFER, vec![("b.txt".into(), EntryAction::Retry)]);
        assert!(publish_of(&e).is_none());
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "revoked".into()
            }
        );

        // Dicabut tepat di antara verifikasi dan penerbitan: pemeriksaan di
        // begin_publish menahan efek Publish (izin dicabut diam-diam tanpa set_peer).
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
        m.peers.get_mut(&B).unwrap().perms.files_receive = false;
        let e = m.receive_complete(now, OFFER, cur(&m));
        assert!(publish_of(&e).is_none());
        assert_eq!(count(&e, is_cleanup), 1);
    }

    // ------------------------------------------------------------ penangguhan

    #[test]
    fn putus_suspended_lanjut_dengan_resume_positif_penerima() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a.bin", 1000)], Some((0, 0)));
        m.progress(t0, OFFER, cur(&m), 400);
        let e = m.peer_gone(t0, B);
        assert_eq!(states(&e), vec![TransferState::Suspended]);
        assert_eq!(m.active_count(), 1, "kuota tetap dipegang");
        assert_eq!(count(&e, is_cleanup), 0);
        // Koneksi data lama ditolak selama belum dilanjutkan.
        assert_eq!(
            m.claim_data_connection(t0, B, OFFER),
            Err(DataReject::BadState)
        );
        // Sesi baru: pengirim mengirim ulang TransferOffer yang sama.
        let t1 = t0 + Duration::from_secs(5);
        m.set_peer(t1, B, env(all_perms(), RouteClass::Fast, true));
        let e = m.on_message(t1, B, &offer_to(ME, B, vec![fw("a.bin", 1000)]));
        let (resume, flags) = start_receive(&e).expect("StartReceive kedua");
        assert!(resume);
        assert!(!flags.is_cancelled());
        // Tanpa bertanya pengguna: langsung jawab accept dengan posisi terbaru.
        let e = m.receiver_ready(t1, OFFER, cur(&m), Ok(Some((0, 400))));
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 400)),
                why: None
            }]
        );
        assert_eq!(view(&m).done, 400);
        // Koneksi data baru diterima sekali.
        assert_eq!(m.claim_data_connection(t1, B, OFFER), Ok(DataRole::Receive));
        assert_eq!(
            m.claim_data_connection(t1, B, OFFER),
            Err(DataReject::AlreadyClaimed)
        );
    }

    #[test]
    fn putus_suspended_lanjut_pengirim_mengirim_ulang_dan_start_send_kedua() {
        let (mut m, t0) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, t0, 1000);
        let answer_msg = |resume| Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume,
            why: None,
        };
        let e = m.on_message(t0, B, &answer_msg(Some((0, 0))));
        let Some(Effect::StartSend { flags: old, .. }) =
            e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
        else {
            panic!()
        };
        let old = old.clone();
        m.progress(t0, OFFER, cur(&m), 600);
        let e = m.peer_gone(t0, B);
        assert_eq!(states(&e), vec![TransferState::Suspended]);
        assert!(old.is_cancelled(), "pekerja lama diminta berhenti");
        // Tersambung kembali: TransferOffer yang sama dikirim ulang (offer id sama).
        let t1 = t0 + Duration::from_secs(3);
        let e = m.set_peer(t1, B, env(all_perms(), RouteClass::Fast, false));
        let sent = msgs(&e, B);
        assert!(matches!(&sent[0], Message::TransferOffer { offer, .. } if *offer == OFFER));
        assert_eq!(state_of(&m, OFFER), TransferState::Offered);
        // Jawaban dengan posisi positif -> StartSend kedua dengan resume apa adanya.
        let e = m.on_message(t1, B, &answer_msg(Some((0, 600))));
        let Some(Effect::StartSend { resume, flags, .. }) =
            e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
        else {
            panic!("{e:?}")
        };
        assert_eq!(*resume, Some((0, 600)));
        assert!(!flags.is_cancelled());
        assert_eq!(view(&m).done, 600);
    }

    #[test]
    fn data_putus_saja_pengirim_langsung_mengirim_ulang_terbatas() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 1000);
        let ans = Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        };
        m.on_message(now, B, &ans);
        let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
        assert!(matches!(&msgs(&e, B)[0], Message::TransferOffer { .. }));
        for _ in 1..MAX_DATA_RETRIES {
            m.on_message(now, B, &ans);
            m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
        }
        m.on_message(now, B, &ans);
        let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
        assert!(msgs(&e, B).is_empty());
        assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
    }

    #[test]
    fn pencabutan_saat_tertangguh_membersihkan() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
        m.peer_gone(t0, B);
        assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
        // Izin dicabut saat tertangguh (peer masih offline).
        let mut perms = all_perms();
        perms.files_receive = false;
        let mut offline = env(perms, RouteClass::Fast, true);
        offline.connected = false;
        let e = m.set_peer(t0, B, offline);
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "revoked".into()
            }
        );
        assert_eq!(m.active_count(), 0);
        // Kepercayaan dicabut saat tertangguh (peer_revoked).
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
        m.peer_gone(t0, B);
        let e = m.peer_revoked(t0, B);
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
    }

    #[test]
    fn kedaluwarsa_120_detik_failed_cleanup() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
        m.peer_gone(t0, B);
        assert_eq!(m.next_deadline(), Some(t0 + Duration::from_secs(120)));
        let e = m.tick(t0 + Duration::from_secs(119));
        assert!(e.is_empty(), "{e:?}");
        assert_eq!(state_of(&m, OFFER), TransferState::Suspended);
        let e = m.tick(t0 + Duration::from_secs(120));
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(matches!(
            e.iter().find(|e| is_cleanup(e)),
            Some(Effect::Cleanup {
                reason: CleanupReason::Expired,
                ..
            })
        ));
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "expired".into()
            }
        );
        assert_eq!(m.active_count(), 0);
        // Pengirim juga kedaluwarsa.
        let (mut m, t0) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, t0, 10);
        m.peer_gone(t0, B);
        assert!(m.tick(t0 + Duration::from_secs(119)).is_empty());
        let e = m.tick(t0 + Duration::from_secs(120));
        assert_eq!(count(&e, is_cleanup), 1);
    }

    #[test]
    fn putus_setelah_penerbitan_terakhir_kirim_ulang_done_identik_tanpa_receive_baru() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a", 1)], Some((0, 0)));
        m.receive_complete(t0, OFFER, cur(&m));
        // Peer hilang tepat sebelum Done terkirim: hasil tetap tersimpan.
        m.peer_gone(t0, B);
        let e = m.publish_finished(
            t0,
            OFFER,
            vec![(
                0,
                PublishOutcome::Published {
                    renamed: Some("a (2)".into()),
                },
            )],
        );
        let first = msgs(&e, B).remove(0);
        assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
        // Pengirim melanjutkan di sesi baru.
        let t1 = t0 + Duration::from_secs(10);
        m.set_peer(t1, B, env(all_perms(), RouteClass::Fast, true));
        let e = m.on_message(t1, B, &offer_to(ME, B, vec![fw("a", 1)]));
        assert!(start_receive(&e).is_none(), "tidak ada StartReceive baru");
        assert_eq!(count(&e, |e| matches!(e, Effect::Publish { .. })), 0);
        let again = msgs(&e, B);
        assert_eq!(again.len(), 1);
        assert_eq!(encode(&again[0]), encode(&first), "byte identik");
        assert_eq!(m.views().len(), 1);
        // Setelah jendela habis, dilupakan.
        m.tick(t1 + Duration::from_secs(121));
        let e = m.on_message(
            t1 + Duration::from_secs(121),
            B,
            &offer_to(ME, B, vec![fw("a", 1)]),
        );
        assert!(m.terminals.is_empty());
        assert!(
            start_receive(&e).is_some(),
            "dilupakan: diperlakukan tawaran baru"
        );
    }

    #[test]
    fn pengirim_menerima_done_saat_melanjutkan() {
        let (mut m, t0) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, t0, 10);
        m.on_message(
            t0,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 0)),
                why: None,
            },
        );
        m.peer_gone(t0, B);
        m.set_peer(t0, B, env(all_perms(), RouteClass::Fast, false));
        // Penerima membalas tawaran ulang dengan TransferDone yang sama.
        let e = m.on_message(
            t0,
            B,
            &Message::TransferDone {
                offer: OFFER,
                entries: vec![(0, EntryOutcome::Published { renamed: None })],
            },
        );
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
    }

    #[test]
    fn penerima_dalam_conflict_menjawab_verified_saat_tawaran_diulang() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        to_conflict(&mut m, now);
        let e = m.on_message(
            now,
            B,
            &offer_to(ME, B, vec![fw("a.txt", 1), fw("b.txt", 1)]),
        );
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferVerified { offer: OFFER }]
        );
        assert!(start_receive(&e).is_none());
    }

    #[test]
    fn hanya_direktori_atau_berkas_kosong_resume_none() {
        // Penerima: posisi None -> TransferAnswer.resume None.
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.set_auto_accept(true);
        m.on_message(now, B, &offer_to(ME, B, vec![dw("d"), fw("d/e", 0)]));
        let e = m.receiver_ready(now, OFFER, cur(&m), Ok(None));
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: None,
                why: None
            }]
        );
        // Pengirim: jawaban resume None -> StartSend resume None.
        let (mut m, now) = mgr_with(&[(B, false)]);
        m.send_files(now, OFFER, B, B, vec!["/d".into()], Purpose::Drop);
        m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[("d", EntryKind::Directory, 0), ("d/e", EntryKind::File, 0)]),
                hashes: vec![[1; 32]],
            },
        );
        let e = m.on_message(
            now,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: None,
                why: None,
            },
        );
        assert!(matches!(
            e.iter().find(|e| matches!(e, Effect::StartSend { .. })),
            Some(Effect::StartSend { resume: None, .. })
        ));
        assert_eq!(view(&m).done, view(&m).total);
        // Posisi pada direktori/berkas kosong ditolak pengirim.
        let (mut m, now) = mgr_with(&[(B, false)]);
        m.send_files(now, OFFER, B, B, vec!["/d".into()], Purpose::Drop);
        m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[("d", EntryKind::Directory, 0), ("d/e", EntryKind::File, 0)]),
                hashes: vec![[1; 32]],
            },
        );
        let e = m.on_message(
            now,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((1, 0)),
                why: None,
            },
        );
        assert_eq!(count(&e, |e| matches!(e, Effect::StartSend { .. })), 0);
        assert!(matches!(state_of(&m, OFFER), TransferState::Failed { .. }));
    }

    #[test]
    fn transfer_done_10000_entri_lolos_validate_dan_batas() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        let entries: Vec<EntryWire> = (0..10_000).map(|i| fw(&format!("f{i:05}"), 0)).collect();
        m.set_auto_accept(true);
        m.on_message(now, B, &offer_to(ME, B, entries));
        m.receiver_ready(now, OFFER, cur(&m), Ok(None));
        m.receive_complete(now, OFFER, cur(&m));
        let long = "n".repeat(255);
        let results: Vec<(u32, PublishOutcome)> = (0..10_000u32)
            .map(|i| {
                (
                    i,
                    PublishOutcome::Published {
                        renamed: Some(long.clone()),
                    },
                )
            })
            .collect();
        let e = m.publish_finished(now, OFFER, results);
        let msg = msgs(&e, B).remove(0);
        msg.validate().expect("lolos validate");
        let bytes = encode(&msg);
        assert!(bytes.len() <= MAX_MSG_BYTES, "{}", bytes.len());
        assert_eq!(decode(&bytes).unwrap(), msg);
        let Message::TransferDone { entries, .. } = &msg else {
            panic!()
        };
        assert_eq!(entries.len(), 10_000);
        // Tampilan UI tetap memuat nama penuh.
        let TransferState::Done { entries } = state_of(&m, OFFER) else {
            panic!()
        };
        assert_eq!(entries.len(), 10_000);
    }

    // ------------------------------------------------------------ relay

    fn relay_start() -> (TransferMgr, Instant, JobFlags) {
        let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
        let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 10)]));
        let fwd = msgs(&e, C);
        assert!(
            matches!(&fwd[0], Message::TransferOffer { origin, destination, .. }
                if origin.id == B && *destination == C),
            "{fwd:?}"
        );
        assert!(msgs(&e, B).is_empty());
        let e = m.on_message(
            now,
            C,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 0)),
                why: None,
            },
        );
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                accept: true,
                resume: Some((0, 0)),
                ..
            }]
        ));
        let flags = e
            .iter()
            .find_map(|e| match e {
                Effect::StartRelay {
                    from,
                    to,
                    flags,
                    resume,
                    ..
                } => {
                    assert_eq!((*from, *to, *resume), (B, C, Some((0, 0))));
                    Some(flags.clone())
                }
                _ => None,
            })
            .expect("StartRelay");
        (m, now, flags)
    }

    #[test]
    fn relay_alur_sukses_b_hub_c() {
        let (mut m, now, flags) = relay_start();
        assert!(!flags.is_throttled());
        assert_eq!(
            m.claim_data_connection(now, B, OFFER),
            Ok(DataRole::RelayFrom)
        );
        assert_eq!(
            m.claim_data_connection(now, C, OFFER),
            Ok(DataRole::RelayTo)
        );
        m.progress(now, OFFER, cur(&m), 10);
        let e = m.on_message(now, C, &Message::TransferVerified { offer: OFFER });
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferVerified { offer: OFFER }]
        );
        let done = Message::TransferDone {
            offer: OFFER,
            entries: vec![(0, EntryOutcome::Published { renamed: None })],
        };
        let e = m.on_message(now, C, &done);
        assert_eq!(msgs(&e, B), vec![done]);
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(matches!(state_of(&m, OFFER), TransferState::Done { .. }));
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn relay_putus_di_kaki_masuk_dan_keluar_gagal_bersih_tanpa_suspended() {
        for gone in [B, C] {
            let other = if gone == B { C } else { B };
            let (mut m, now, flags) = relay_start();
            m.progress(now, OFFER, cur(&m), 5);
            let e = m.peer_gone(now, gone);
            assert!(flags.is_cancelled());
            assert_eq!(count(&e, is_cleanup), 1);
            assert_eq!(
                msgs(&e, other),
                vec![Message::TransferCancel {
                    offer: OFFER,
                    why: CancelReason::PeerGone
                }]
            );
            assert!(msgs(&e, gone).is_empty());
            assert!(!states(&e).contains(&TransferState::Suspended));
            assert_eq!(
                state_of(&m, OFFER),
                TransferState::Failed {
                    why: "relay_broken".into()
                }
            );
            assert_eq!(m.active_count(), 0);
            // Lanjut ditolak: tidak ada status terminal tersimpan yang dilayani;
            // tawaran ulang diperlakukan baru dan tidak pernah Suspended.
            m.set_peer(now, gone, env(all_perms(), RouteClass::Fast, false));
        }
        // Data gagal di kaki mana pun: sama.
        let (mut m, now, _) = relay_start();
        let e = m.data_failed(now, OFFER, cur(&m), DataFailure::Disconnected);
        assert_eq!(
            count(&e, |e| matches!(
                e,
                Effect::Send {
                    msg: Message::TransferCancel { .. },
                    ..
                }
            )),
            2
        );
        assert_eq!(count(&e, is_cleanup), 1);
    }

    #[test]
    fn relay_izin_dan_tujuan_ditegakkan_hub() {
        // Izin terima B dicabut / izin kirim C tidak ada: NoPermission.
        let now = Instant::now();
        let mut m = mgr();
        let no_recv = Perms {
            files_receive: false,
            ..all_perms()
        };
        m.set_peer(now, B, env(no_recv, RouteClass::Fast, false));
        m.set_peer(now, C, env(all_perms(), RouteClass::Fast, false));
        let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 1)]));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::NoPermission),
                ..
            }]
        ));
        let no_send = Perms {
            files_send: false,
            ..all_perms()
        };
        m.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
        m.set_peer(now, C, env(no_send, RouteClass::Fast, false));
        let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 1)]));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::NoPermission),
                ..
            }]
        ));
        assert!(msgs(&e, C).is_empty());
        // Tujuan tak dikenal / bukan hub (peer adalah pengendali kita): Unsupported.
        m.set_peer(now, C, env(all_perms(), RouteClass::Fast, false));
        let e = m.on_message(now, B, &offer_to([9; 32], B, vec![fw("a", 1)]));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::Unsupported),
                ..
            }]
        ));
        m.set_peer(now, B, env(all_perms(), RouteClass::Fast, true));
        let e = m.on_message(now, B, &offer_to(C, B, vec![fw("a", 1)]));
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer {
                why: Some(RejectReason::Unsupported),
                ..
            }]
        ));
        // Pencabutan di tengah relay membatalkan kedua kaki.
        let (mut m, now, flags) = relay_start();
        let e = m.set_peer(now, C, env(no_send, RouteClass::Fast, false));
        assert!(flags.is_cancelled());
        assert_eq!(
            count(&e, |e| matches!(
                e,
                Effect::Send {
                    msg: Message::TransferCancel {
                        why: CancelReason::Revoked,
                        ..
                    },
                    ..
                }
            )),
            2
        );
    }

    #[test]
    fn relay_cancel_diteruskan_dan_throttle_mengikuti_lease_tujuan() {
        let (mut m, now, flags) = relay_start();
        let mut with_lease = env(all_perms(), RouteClass::Fast, false);
        with_lease.lease_active = true;
        m.set_peer(now, C, with_lease);
        assert!(
            flags.is_throttled(),
            "lease C aktif -> token bucket berlaku"
        );
        let e = m.on_message(
            now,
            C,
            &Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::User,
            },
        );
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::User
            }]
        );
        assert!(msgs(&e, C).is_empty());
        assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
    }

    // ------------------------------------------------------------ origin

    #[test]
    fn origin_palsu_dari_bukan_pengendali_menutup_koneksi() {
        let (mut m, now) = mgr_with(&[(B, false), (C, true)]);
        // B bukan pengendali dan mengaku asal C.
        let e = m.on_message(now, B, &offer_to(ME, C, vec![fw("a", 1)]));
        assert!(matches!(
            e.as_slice(),
            [Effect::CloseConnection { peer, .. }] if *peer == B
        ));
        assert!(m.views().is_empty());
        // Relay dengan origin palsu: juga ditolak.
        let e = m.on_message(now, B, &offer_to(C, ME, vec![fw("a", 1)]));
        assert!(matches!(e.as_slice(), [Effect::CloseConnection { .. }]));
        // Pengendali boleh membawa origin perangkat lain; B sendiri tentu boleh.
        let e = m.on_message(now, C, &offer_to(ME, B, vec![fw("a", 1)]));
        assert!(!matches!(e.first(), Some(Effect::CloseConnection { .. })));
        assert_eq!(m.views().len(), 1);
        let mut m2 = mgr();
        m2.set_peer(now, B, env(all_perms(), RouteClass::Fast, false));
        m2.on_message(now, B, &offer_to(ME, B, vec![fw("a", 1)]));
        assert_eq!(m2.views().len(), 1);
    }

    #[test]
    fn pesan_dari_peer_lain_diabaikan() {
        let (mut m, now) = mgr_with(&[(B, false), (C, false)]);
        send_until_offered(&mut m, now, 10);
        // Jawaban/Done/Cancel dari C untuk tawaran milik B: diabaikan.
        assert!(m
            .on_message(
                now,
                C,
                &Message::TransferAnswer {
                    offer: OFFER,
                    accept: true,
                    resume: None,
                    why: None
                }
            )
            .is_empty());
        assert!(m
            .on_message(
                now,
                C,
                &Message::TransferCancel {
                    offer: OFFER,
                    why: CancelReason::User
                }
            )
            .is_empty());
        assert_eq!(
            m.claim_data_connection(now, C, OFFER),
            Err(DataReject::Unknown)
        );
        assert_eq!(
            m.claim_data_connection(now, B, [0; 16]),
            Err(DataReject::Unknown)
        );
    }

    // ------------------------------------------------------------ progres & bucket

    #[test]
    fn progres_dibatasi_4hz_dan_status_langsung() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a", 1_000_000)], Some((0, 0)));
        let mut emitted = 0usize;
        let mut t = t0;
        // 1 detik progres setiap 10 ms: paling banyak 4-5 event (selang 250 ms).
        for i in 1..=100u64 {
            t = t0 + Duration::from_millis(10 * i);
            let e = m.progress(t, OFFER, cur(&m), i * 1000);
            emitted += count(&e, |e| {
                matches!(e, Effect::Emit(EngineEvent::Transfer { .. }))
            });
            emitted += count(&m.tick(t), |e| {
                matches!(e, Effect::Emit(EngineEvent::Transfer { .. }))
            });
        }
        assert!(emitted <= 5, "emitted={emitted}");
        assert!(emitted >= 4, "emitted={emitted}");
        // Perubahan status selalu langsung, walau baru saja emit.
        let e = m.receive_complete(t, OFFER, cur(&m));
        assert!(states(&e).contains(&TransferState::Verified));
        // Progres tertahan dilepas di tick berikutnya (dirty), nilai terakhir.
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a", 1000)], Some((0, 0)));
        m.progress(t0, OFFER, cur(&m), 100); // Accepted -> Running (langsung)
        let e = m.progress(t0 + Duration::from_millis(10), OFFER, cur(&m), 500);
        assert!(e.is_empty());
        assert_eq!(m.next_deadline(), Some(t0 + PROGRESS_INTERVAL));
        let e = m.tick(t0 + PROGRESS_INTERVAL);
        assert!(matches!(
            e.as_slice(),
            [Effect::Emit(EngineEvent::Transfer { done: 500, .. })]
        ));
    }

    #[test]
    fn token_bucket_laju_burst_dan_tanpa_lease() {
        let t0 = Instant::now();
        let mut b = TokenBucket::default();
        assert_eq!((b.rate(), b.burst()), (8 * 1024 * 1024, 1024 * 1024));
        // Burst awal gratis.
        assert_eq!(b.reserve(t0, 1024 * 1024, true), Duration::ZERO);
        // Berikutnya 1 MiB harus menunggu 1 MiB / 8 MiB/s = 125 ms.
        let w = b.reserve(t0, 1024 * 1024, true);
        assert_eq!(w, Duration::from_millis(125));
        // Setelah menunggu selama itu, token cukup untuk 0 byte tambahan.
        let t1 = t0 + w;
        assert_eq!(b.reserve(t1, 0, true), Duration::ZERO);
        // Laju jangka panjang: 16 MiB dalam potongan 64 KiB ~ 2 detik (setelah burst).
        let mut b = TokenBucket::default();
        let mut now = t0;
        let mut waited = Duration::ZERO;
        for _ in 0..256 {
            let w = b.reserve(now, 64 * 1024, true);
            waited += w;
            now += w;
        }
        // 16 MiB - burst 1 MiB = 15 MiB pada 8 MiB/s.
        let expect = 15.0 / 8.0;
        assert!((waited.as_secs_f64() - expect).abs() < 0.01, "{waited:?}");
        // Isi ulang dibatasi burst: diam 10 detik tidak menabung lebih dari burst.
        let later = now + Duration::from_secs(10);
        assert_eq!(b.reserve(later, 1024 * 1024, true), Duration::ZERO);
        assert!(b.reserve(later, 1024 * 1024, true) > Duration::ZERO);
        // Tanpa lease tidak membatasi sama sekali dan bucket diisi penuh.
        let mut b = TokenBucket::new(1000, 1000);
        assert_eq!(b.reserve(t0, 10_000_000, false), Duration::ZERO);
        assert_eq!(b.reserve(t0, 1000, true), Duration::ZERO);
        // n lebih besar dari burst sah (berutang) dan jam mundur tidak panik.
        let w = b.reserve(t0 - Duration::from_secs(1), 5000, true);
        assert!(w >= Duration::from_secs(5));
    }

    #[test]
    fn flag_throttle_mengikuti_lease_peer() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 10);
        let e = m.on_message(
            now,
            B,
            &Message::TransferAnswer {
                offer: OFFER,
                accept: true,
                resume: Some((0, 0)),
                why: None,
            },
        );
        let Some(Effect::StartSend { flags, .. }) =
            e.iter().find(|e| matches!(e, Effect::StartSend { .. }))
        else {
            panic!()
        };
        assert!(!flags.is_throttled());
        let mut leased = env(all_perms(), RouteClass::Fast, false);
        leased.lease_active = true;
        m.set_peer(now, B, leased.clone());
        assert!(flags.is_throttled());
        leased.lease_active = false;
        m.set_peer(now, B, leased);
        assert!(!flags.is_throttled());
    }

    #[test]
    fn batal_pengguna_dan_batal_lawan_membersihkan() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, now, vec![fw("a", 10)], Some((0, 0)));
        let flags = m.xfers.values().next().unwrap().flags.clone();
        let e = m.on_message(
            now,
            B,
            &Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::User,
            },
        );
        assert!(flags.is_cancelled());
        assert_eq!(count(&e, is_cleanup), 1);
        assert!(msgs(&e, B).is_empty(), "tidak membalas pembatalan lawan");
        assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
        // Gagal verifikasi di penerima.
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, now, vec![fw("a", 10)], Some((0, 0)));
        let e = m.data_failed(now, OFFER, cur(&m), DataFailure::VerifyFailed);
        assert_eq!(
            msgs(&e, B),
            vec![Message::TransferCancel {
                offer: OFFER,
                why: CancelReason::VerifyFailed
            }]
        );
    }

    #[test]
    fn tawaran_menunggu_pengguna_kedaluwarsa_dan_ditolak() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        m.on_message(t0, B, &offer_to(ME, B, vec![fw("a", 1)]));
        let e = m.tick(t0 + ANSWER_TIMEOUT);
        assert!(matches!(
            msgs(&e, B).as_slice(),
            [Message::TransferAnswer { accept: false, .. }]
        ));
        assert_eq!(state_of(&m, OFFER), TransferState::Cancelled);
    }

    #[test]
    fn tampilan_label_dan_arah() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        m.on_message(
            now,
            B,
            &offer_to(ME, B, vec![dw("dir"), fw("dir/x", 3), fw("solo.txt", 4)]),
        );
        let v = view(&m);
        assert_eq!((v.label.as_str(), v.total), ("2 files", 7));
        assert_eq!((v.peer, v.direction), (B, TransferDirection::Receive));
    }

    // ------------------------------------------- P1M: generasi, publish, kosong

    #[test]
    fn laporan_pekerja_basi_penerima_diabaikan_setelah_resume() {
        let (mut m, t0) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, t0, vec![fw("a.bin", 1000)], Some((0, 0)));
        let old = cur(&m);
        assert_eq!(m.claim_data_connection(t0, B, OFFER), Ok(DataRole::Receive));
        m.progress(t0, OFFER, old, 400);
        let t1 = t0 + Duration::from_secs(5);
        let e = m.on_message(t1, B, &offer_to(ME, B, vec![fw("a.bin", 1000)]));
        let (_, flags) = start_receive(&e).expect("StartReceive baru");
        assert_eq!(flags.attempt, old + 1, "generasi naik");
        assert!(!flags.is_cancelled());
        m.receiver_ready(t1, OFFER, flags.attempt, Ok(Some((0, 400))));
        assert_eq!(m.claim_data_connection(t1, B, OFFER), Ok(DataRole::Receive));
        // Laporan pekerja lama: semuanya basi.
        assert!(m
            .data_failed(t1, OFFER, old, DataFailure::Disconnected)
            .is_empty());
        assert!(m.progress(t1, OFFER, old, 999).is_empty());
        assert!(m.receive_complete(t1, OFFER, old).is_empty());
        assert!(m
            .receiver_ready(t1, OFFER, old, Ok(Some((0, 0))))
            .is_empty());
        assert_ne!(state_of(&m, OFFER), TransferState::Suspended);
        assert_eq!(state_of(&m, OFFER), TransferState::Accepted);
        assert!(!flags.is_cancelled(), "pekerja baru tidak dibatalkan");
        assert_eq!(view(&m).done, 400);
        // Laporan terkini (c) tetap bekerja: menangguhkan percobaan.
        let e = m.data_failed(t1, OFFER, flags.attempt, DataFailure::Disconnected);
        assert_eq!(states(&e), vec![TransferState::Suspended]);
    }

    #[test]
    fn laporan_disconnected_basi_pengirim_tidak_menawarkan_dua_kali() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 1000);
        let ans = Message::TransferAnswer {
            offer: OFFER,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        };
        let e = m.on_message(now, B, &ans);
        let Some(Effect::StartSend { flags, .. }) = e
            .iter()
            .find(|e| matches!(e, Effect::StartSend { .. }))
            .cloned()
        else {
            panic!("StartSend: {e:?}");
        };
        let old = flags.attempt;
        let e = m.data_failed(now, OFFER, old, DataFailure::Disconnected);
        assert_eq!(msgs(&e, B).len(), 1, "tawaran ulang pertama");
        assert_eq!(state_of(&m, OFFER), TransferState::Offered);
        assert!(flags.is_cancelled());
        assert_eq!(cur(&m), old + 1);
        let retries = m.xfers.get(&OFFER).unwrap().retries;
        // Laporan basi (generasi lama) tidak memicu TransferOffer kedua.
        let e = m.data_failed(now, OFFER, old, DataFailure::Disconnected);
        assert!(e.is_empty(), "{e:?}");
        assert_eq!(m.xfers.get(&OFFER).unwrap().retries, retries);
        assert_eq!(state_of(&m, OFFER), TransferState::Offered);
    }

    #[test]
    fn resolve_rename_tak_sah_diabaikan_dengan_notice_tetap_conflict() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        to_conflict(&mut m, now);
        let conflict = TransferState::Conflict {
            entries: vec!["b.txt".into()],
        };
        for bad in ["a/b", "..", ".tetituts-x", "x."] {
            let e = m.resolve(
                now,
                OFFER,
                vec![("b.txt".into(), EntryAction::Rename(bad.into()))],
            );
            assert!(publish_of(&e).is_none(), "{bad}");
            let codes: Vec<&str> = e
                .iter()
                .filter_map(|e| match e {
                    Effect::Emit(EngineEvent::Notice { code, .. }) => Some(*code),
                    _ => None,
                })
                .collect();
            assert_eq!(codes, vec!["invalid_name"], "{bad}");
            assert_eq!(state_of(&m, OFFER), conflict, "{bad}");
        }
        // Nama sah tetap diteruskan.
        let e = m.resolve(
            now,
            OFFER,
            vec![("b.txt".into(), EntryAction::Rename("b2.txt".into()))],
        );
        assert_eq!(
            publish_of(&e),
            Some(vec![(1, PublishAction::Rename("b2.txt".into()))])
        );
    }

    #[test]
    fn resolve_campuran_sah_dan_tak_sah_hanya_meneruskan_yang_sah() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(
            &mut m,
            now,
            vec![fw("a.txt", 1), fw("b.txt", 1)],
            Some((0, 0)),
        );
        m.receive_complete(now, OFFER, cur(&m));
        m.publish_finished(
            now,
            OFFER,
            vec![(0, PublishOutcome::Conflict), (1, PublishOutcome::Conflict)],
        );
        let e = m.resolve(
            now,
            OFFER,
            vec![
                ("a.txt".into(), EntryAction::Rename("../x".into())),
                ("b.txt".into(), EntryAction::Rename("b2.txt".into())),
            ],
        );
        assert_eq!(
            publish_of(&e),
            Some(vec![(1, PublishAction::Rename("b2.txt".into()))])
        );
        assert_eq!(
            count(&e, |e| matches!(
                e,
                Effect::Emit(EngineEvent::Notice {
                    code: "invalid_name",
                    ..
                })
            )),
            1
        );
    }

    #[test]
    fn publish_failed_gagal_cancel_error_cleanup_dan_slot_dilepas() {
        let (mut m, now) = mgr_with(&[(B, true)]);
        receive_until_accepted(&mut m, now, vec![fw("a", 1)], Some((0, 0)));
        // Di luar Publishing: diabaikan.
        assert!(m.publish_failed(now, OFFER, "x".into()).is_empty());
        let e = m.receive_complete(now, OFFER, cur(&m));
        assert!(publish_of(&e).is_some());
        assert_eq!(m.active_count(), 1);
        let e = m.publish_failed(now, OFFER, "io".into());
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed { why: "io".into() }
        );
        assert!(msgs(&e, B).contains(&Message::TransferCancel {
            offer: OFFER,
            why: CancelReason::Error
        }));
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(m.active_count(), 0);
        // Sudah terminal: diabaikan.
        assert!(m.publish_failed(now, OFFER, "lagi".into()).is_empty());
        // Peran keluar tidak terpengaruh.
        let (mut m, now) = mgr_with(&[(B, false)]);
        send_until_offered(&mut m, now, 10);
        assert!(m.publish_failed(now, OFFER, "x".into()).is_empty());
    }

    #[test]
    fn manifest_kosong_gagal_lokal_tanpa_tawaran() {
        let (mut m, now) = mgr_with(&[(B, false)]);
        m.send_files(now, OFFER, B, B, vec!["/x/link".into()], Purpose::Drop);
        let e = m.manifest_ready(
            now,
            OFFER,
            ManifestOutcome::Ready {
                manifest: validated(&[]),
                hashes: vec![],
            },
        );
        assert!(msgs(&e, B).is_empty(), "tidak ada TransferOffer");
        assert_eq!(
            count(&e, |e| matches!(
                e,
                Effect::Emit(EngineEvent::Notice {
                    code: "nothing_to_send",
                    ..
                })
            )),
            1
        );
        assert_eq!(count(&e, is_cleanup), 1);
        assert_eq!(
            state_of(&m, OFFER),
            TransferState::Failed {
                why: "nothing_to_send".into()
            }
        );
    }
}
