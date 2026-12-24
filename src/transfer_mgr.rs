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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
use crate::transfer_manifest::ValidatedManifest;
use crate::transfer_storage::{PublishAction, PublishOutcome};

mod incoming;
mod messages;
mod offers;
mod outgoing;
mod peers;

pub(crate) use offers::ReceivedOffer;
pub(crate) use outgoing::FileLimitError;

/// Selang minimum antar event progres per tawaran (4 Hz).
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// Time to receive a decision or an initial destination preparation report.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Only newly staged entries extend the inactivity timer. Even a progressing
/// transfer must finish setup within four minutes of the first acknowledgment.
const SETUP_IDLE: Duration = Duration::from_secs(60);
const SETUP_LIMIT: Duration = Duration::from_secs(240);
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
    Rejected(RejectReason),
    Cancelled(CancelReason),
}

struct RetainedReply {
    purpose: Purpose,
    record: TerminalRecord,
    at: Instant,
}

struct DestinationSetup {
    prepared: u32,
    limit: Instant,
    last_report: Instant,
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
    setup: Option<DestinationSetup>,
    // A reconnect may replay verification or a final receipt. A retry of
    // an unanswered offer has no earlier data phase to replay.
    data_accepted: bool,
    // Fixed once the first conflict appears. While a retry is publishing, the
    // worker has its own I/O timeout and the choice timer is not scheduled.
    conflict_deadline: Option<Instant>,
    claimed: [bool; 2],
    retries: u32,
    retry_high_water: u64,
    conflicts: BTreeSet<u32>,
    outcomes: BTreeMap<u32, EntryOutcome>,
    partial: Option<PartialTransfer>,
    last_emit: Option<Instant>,
    dirty: bool,
    finished_at: Option<Instant>,
}

impl Xfer {
    /// Enter the preparation phase or record actual progress. A hub receives
    /// counts from the destination and forwards a bounded stream upstream.
    fn prepare_destination(&mut self, now: Instant, prepared: u32, out: &mut Vec<Effect>) -> bool {
        if self.purpose == Purpose::Clipboard || prepared as usize > self.entries.len() {
            return false;
        }
        let first = self.setup.is_none();
        let setup = self.setup.get_or_insert_with(|| DestinationSetup {
            prepared,
            limit: now + SETUP_LIMIT,
            last_report: now,
        });
        if !first && prepared <= setup.prepared {
            return false;
        }
        setup.prepared = prepared;
        self.phase = Phase::Preparing;
        self.deadline = Some((now + SETUP_IDLE).min(setup.limit));
        if self.role != Role::Out
            && (first || now.saturating_duration_since(setup.last_report) >= PROGRESS_INTERVAL)
        {
            setup.last_report = now;
            out.push(Effect::Send {
                peer: self.peer,
                msg: Message::TransferPreparing {
                    offer: self.offer,
                    prepared,
                },
            });
        }
        true
    }

    /// A relay has no resumable data channel at the hub or either endpoint.
    fn relayed(&self) -> bool {
        match self.role {
            Role::Out => self.destination != self.peer,
            Role::In => self.origin.id != self.peer,
            Role::Relay => true,
        }
    }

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
            .binary_search_by_key(&idx, |(index, _)| *index)
            .ok()
            .map(|i| self.top[i].1.as_str())
    }
    fn direction(&self) -> TransferDirection {
        match self.role {
            Role::In => TransferDirection::Receive,
            Role::Out | Role::Relay => TransferDirection::Send,
        }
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

fn top_level(entries: &[EntryWire]) -> Vec<(u32, String)> {
    crate::transfer_manifest::top_level_entries(entries.iter().map(|e| e.path.as_str()))
}

fn unfinished_names(
    tops: Vec<(u32, String)>,
    outcomes: &BTreeMap<u32, EntryOutcome>,
) -> Vec<String> {
    tops.into_iter()
        .filter_map(|(idx, name)| (!outcomes.contains_key(&idx)).then_some(name))
        .collect()
}

fn label_of<T>(items: &[T], name: impl FnOnce(&T) -> String) -> String {
    match items {
        [] => String::new(),
        [one] => name(one),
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

fn rejection_state(why: RejectReason) -> TransferState {
    let code = match why {
        RejectReason::Declined => return TransferState::Declined,
        RejectReason::NoPermission => "no_permission",
        RejectReason::Busy => "busy",
        RejectReason::NoSpace => "no_space",
        RejectReason::InvalidManifest => "invalid_manifest",
        RejectReason::Unsupported => "unsupported",
    };
    TransferState::Failed { why: code.into() }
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
    terminals: HashMap<(DeviceId, OfferId), RetainedReply>,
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
        if matches!(
            x.phase,
            Phase::Offered | Phase::AwaitUser | Phase::Preparing | Phase::Conflict
        ) && x.deadline.is_some_and(|d| now >= d)
        {
            return self.tick(now);
        }
        if x.role == Role::In && x.phase == Phase::AwaitUser {
            self.decline_in(now, offer, RejectReason::Declined, &mut out);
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
        if x.purpose == Purpose::Clipboard && done > x.done {
            x.deadline = x.clipboard_deadline(now);
        }
        // A resume can rewind done. Only progress beyond all previous attempts
        // restores the retry budget, not retransmission of the same bytes.
        if done > x.retry_high_water {
            x.retry_high_water = done;
            x.retries = 0;
        }
        x.done = done;
        let force = x.phase == Phase::Accepted;
        x.phase = Phase::Running;
        self.emit(now, offer, force, &mut out);
        out
    }

    /// After the data ACK there is no worker left to detect a missing control
    /// reply. Bound that wait without retransmitting a possibly saved copy.
    pub(crate) fn data_sent(&mut self, offer: OfferId, attempt: u64, deadline: Instant) {
        if let Some(x) = self.xfers.get_mut(&offer) {
            if x.flags.attempt == attempt
                && x.role != Role::In
                && x.purpose != Purpose::Clipboard
                && matches!(x.phase, Phase::Accepted | Phase::Running)
            {
                x.deadline.get_or_insert(deadline);
            }
        }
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
        if role == Role::Relay
            || (x.relayed()
                && failure == DataFailure::Disconnected
                && matches!(phase, Phase::Accepted | Phase::Running))
        {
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
                    Some(CancelReason::SourceChanged),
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
    /// ada dan milik `peer`, status menerima koneksi (`Offered`/`Preparing`/`Accepted`;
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
            Role::Out | Role::Relay => {
                matches!(x.phase, Phase::Offered | Phase::Preparing | Phase::Accepted)
            }
            Role::In => x.phase == Phase::Accepted,
        };
        if !ok {
            return Err(DataReject::BadState);
        }
        if x.deadline.is_some_and(|d| now >= d)
            && matches!(x.phase, Phase::Offered | Phase::Preparing)
        {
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

    /// The engine observes local save progress. If its deadline expires, use
    /// the same timeout result on both endpoints as for a stalled data stream.
    pub(crate) fn expire_verified(&mut self, now: Instant, offer: OfferId) -> Vec<Effect> {
        let mut out = Vec::new();
        if self
            .xfers
            .get(&offer)
            .is_some_and(|x| matches!(x.phase, Phase::Verified | Phase::Publishing))
        {
            self.expire_active(now, offer, &mut out);
        }
        out
    }

    fn expire_active(&mut self, now: Instant, offer: OfferId, out: &mut Vec<Effect>) {
        let setup = self
            .xfers
            .get(&offer)
            .is_some_and(|x| x.phase == Phase::Preparing && x.setup.is_some());
        self.end(
            now,
            offer,
            TransferState::Failed {
                why: if setup { "setup_timeout" } else { "expired" }.into(),
            },
            CleanupReason::Expired,
            Some(CancelReason::Timeout),
            None,
            out,
        );
    }

    /// Jam: lepas event progres tertahan, kedaluwarsakan `Suspended` (120 detik)
    /// dan tenggat jawaban, lupakan hasil terminal tersimpan dan tampilan lama.
    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        let retain = Duration::from_secs(self.limits.suspend_retain_secs);
        self.terminals
            .retain(|_, reply| now.saturating_duration_since(reply.at) < retain);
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
                ) => self.expire_active(now, offer, &mut out),
                (Role::In, Phase::Conflict) => self.expire_conflict(now, offer, &mut out),
                (Role::In, Phase::AwaitUser) | (_, Phase::Offered) => self.end(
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
        for reply in self.terminals.values() {
            take(reply.at + retain);
        }
        best
    }

    /// Peer pemilik tawaran dan apakah transfernya masih hidup, termasuk sebelum manifest.
    pub(crate) fn offer_record(&self, offer: &OfferId) -> Option<(DeviceId, bool)> {
        self.xfers.get(offer).map(|x| (x.peer, !x.is_terminal()))
    }

    // ---------------------------------------------------------- tampilan

    pub(crate) fn review_matches(&self, offer: OfferId, token: &str) -> bool {
        self.xfers.get(&offer).is_some_and(|x| {
            x.role == Role::In && x.phase == Phase::AwaitUser && x.seq.to_string() == token
        })
    }

    fn in_order(&self, include: impl Fn(&Xfer) -> bool) -> impl Iterator<Item = &Xfer> {
        let mut xs: Vec<_> = self.xfers.values().filter(|x| include(x)).collect();
        xs.sort_by_key(|x| x.seq);
        xs.into_iter()
    }

    /// The engine checks these deadlines every tick. Keep the same order as
    /// views() without copying pending manifests, conflicts or saved filenames.
    pub(crate) fn verified_offers(
        &self,
    ) -> impl Iterator<Item = (OfferId, TransferDirection)> + '_ {
        self.in_order(|x| matches!(x.phase, Phase::Verified | Phase::Publishing))
            .map(|x| (x.offer, x.direction()))
    }

    /// Snapshot untuk `AppState.transfers`, urut kedatangan.
    pub fn views(&self) -> Vec<TransferView> {
        self.in_order(|_| true)
            .map(|x| TransferView {
                preparation: None,
                destination_progress: x
                    .setup
                    .as_ref()
                    .filter(|_| x.phase == Phase::Preparing)
                    .map(|setup| crate::engine::api::DestinationProgress {
                        prepared: setup.prepared,
                        total: x.entries.len() as u32,
                    }),
                saving: None,
                review: (x.role == Role::In && x.phase == Phase::AwaitUser).then(|| {
                    crate::engine::api::OfferReview {
                        drop_folder: None,
                        token: x.seq.to_string(),
                        entries: x.entries.iter().map(|e| (e.path.clone(), e.size)).collect(),
                    }
                }),
                offer: x.offer,
                peer: x.peer,
                counterparty: Some(match x.role {
                    Role::In => x.origin.id,
                    Role::Out | Role::Relay => x.destination,
                }),
                direction: x.direction(),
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
                can_drag: false,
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
        // A full volume can surface while writing data or while publishing
        // verified files. Never send OS error text, a path, or a byte count.
        let cancel = match (&term, cancel) {
            (TransferState::Failed { why }, Some(CancelReason::Error))
                if x.role == Role::In && why == "no_space" =>
            {
                Some(CancelReason::NoSpace)
            }
            _ => cancel,
        };
        x.flags.cancel.store(true, Ordering::SeqCst);
        // An open conflict already displays pending names. Keep them in the
        // receipt summary once the conflict editor disappears.
        if x.phase == Phase::Conflict {
            if let Some(partial) = &mut x.partial {
                partial.unfinished = unfinished_names(std::mem::take(&mut x.top), &x.outcomes);
            }
        }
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
        x.conflicts.clear();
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
                self.terminals.insert(
                    (peer, offer),
                    RetainedReply {
                        purpose: x.purpose,
                        record: TerminalRecord::Cancelled(why),
                        at: now,
                    },
                );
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
                self.peers.get(&peer).is_some_and(|e| e.connected) && self.offer_allowed(offer);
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
mod tests;
