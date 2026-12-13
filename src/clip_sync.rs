//! Sinkronisasi clipboard antarperangkat (K-2 `Clip*`, K-3 `ports::ClipboardBackend`, D-12).
//!
//! Modul ini murni: tanpa I/O, tanpa thread, tanpa jam dinding (waktu masuk lewat
//! [`Env::now`]). Engine memanggil metode [`ClipSync`] dari kait dan
//! menjalankan [`Output`] yang dikembalikan (kirim pesan, baca/tulis clipboard OS,
//! transfer berkas). Hasil operasi OS dikembalikan lewat `on_local_read`,
//! `publish_result`, `files_offered` dan `files_ready`.
//!
//! # Peran
//! - **Sumber** (perangkat yang disalin penggunanya, `Role::Controller` bagi hub):
//!   mengumumkan metadata (`ClipAnnounce`) ke pengendalinya hanya bila izin
//!   `clip_read` diberikan, lalu melayani `ClipFetch` dengan membaca isi saat
//!   diminta (`ReadLocal` -> `on_local_read` -> `ClipData`). Isi tidak pernah dibaca
//!   atau dikirim tanpa diminta.
//! - **Hub** (pengendali; peer `Role::Target` berarti hub mengendalikan peer itu):
//!   menyimpan `latest` (isi terbaru yang diumumkan), mengambil teksnya (satu
//!   cache, hasil fetch lama dibuang), lalu menawarkannya (`ClipOffer`) ke tujuan
//!   sesuai fokus: otomatis hanya saat fokus `Local` atau `Peer` (tidak saat
//!   `Broadcast`), atau eksplisit lewat [`ClipSync::send_to`]. Izin diperiksa
//!   per kaki: sumber -> hub dan hub -> tujuan.
//! - **Tujuan** (`ClipOffer` dari pengendali): menerima hanya dari `Role::Controller`;
//!   tawaran non-eksplisit butuh lease `Focus` aktif. Penerimaan dibakukan oleh
//!   [`crate::clipboard::Clipboard`] (`prepare` -> `apply` -> `Publish`), lalu
//!   engine menulis ke OS dengan `expect_token` dan melapor lewat `publish_result`.
//!   Salinan lokal baru di tengah jalan tidak pernah ditimpa.
//!
//! # Tanpa hub (`Caps::CLIP_MESH`)
//! Antarpeer yang sama-sama mengiklankan `CLIP_MESH`, peran tidak membatasi teks:
//! salinan teks diumumkan ke semua peer mesh berizin (`clip_read` saya, `clip_write`
//! mereka), dan penerimanya langsung mengambil lalu menerapkannya tanpa menunggu
//! fokus. `ClipOffer` eksplisit diterima dari peer berizin mana pun; tawaran otomatis
//! tetap hanya dari pengendali pemegang lease `Focus`, dan hanya pengendali yang
//! mengirimnya. Berkas tidak disebar: tetap target -> hub atau Kirim eksplisit.
//! Isi tertahan (`announce = false`) tidak diumumkan dan tidak dilayani `ClipFetch`.
//! ponytail: dua salinan di dua perangkat dalam selang satu RTT bisa berakhir
//! tertukar sampai salinan berikutnya; pemutus seri butuh jam/urutan bersama.
//!
//! # Alur pesan (teks)
//! `S: ClipAnnounce` -> hub `latest` -> (pemicu fokus) `ClipFetch` -> `S: ClipData`
//! -> hub `ClipOffer` -> `D: Publish` -> `ClipResult` ke hub. Berkas memakai
//! `NeedFiles` / `files_offered` / `files_ready` sebagai ganti fetch/ClipData.
//!
//! Teks clipboard tidak pernah masuk keluaran `Debug` apa pun (`Output`, galat,
//! `ClipSync`).
//!
//! # Pelepasan
//! Isi Tetituts dilepas (`Release{token}`, hanya bila token masih milik kita) saat
//! kepercayaan atau izin `clip_write` dicabut, termasuk saat peer terputus
//! (`peer_updated` untuk peer tak terhubung, atau `peer_up` dengan izin terbaru).
//! Tulisan yang ditarik (jeda, izin/kepercayaan dicabut) dibedakan menurut keadaannya.
//! Tulisan OS yang masih berjalan ditandai `withdrawn` dan hasilnya tetap ditunggu;
//! bila berhasil, isinya langsung dilepas dan hub menerima `ClipResult{applied:false}`,
//! juga bila jeda sudah dimatikan sebelum hasil tiba. Entri yang sedang menunggu ulang
//! Busy (tidak ada tulisan OS yang berjalan) langsung digagalkan dan dibuang
//! (digagalkan hanya bila sesi sumbernya masih hidup; selain itu dibuang tanpa pesan).
//!
//! # Caps
//! `ClipCaps` lokal dibaca sekali di [`ClipSync::new`]. Bila kemampuan backend
//! berubah (mis. sesi Wayland), engine membuat ulang `ClipSync` dan menyambung
//! ulang peer agar `Hello.caps` dan penyaringan lokal memakai nilai baru.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::{Duration, Instant};

use crate::clipboard::{Clipboard, Focus, Offer, Payload, Prepared, Publication, MAX_TEXT_BYTES};
use crate::ports::{ClipCaps, ClipContent, ClipMeta, ClipRead};
use crate::proto::{
    Caps, ClipKind, ClipPayload, DeviceId, FocusView, LeasePurpose, Message, OfferId, Origin,
    Perms, MAX_CLIP_TEXT_BYTES, MAX_NAME_BYTES,
};

/// Batas diam persiapan berkas dan penantian hasil publikasi.
pub const FILE_IDLE: Duration = Duration::from_secs(60);
/// Fetch teks tak berbalas lebih lama dari ini dibuang (`tick`).
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Jumlah maksimum percobaan tulis (tulis awal + ulang) saat clipboard OS sibuk.
pub const MAX_BUSY_RETRIES: u8 = 8;
/// Give a slow link time to deliver a full text offer. Never resend on timeout.
pub const TEXT_RESULT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTSTANDING: usize = 64;

/// Status clipboard untuk AppState. Sama dengan `engine::api::ClipboardStatus`
/// (yang digerbangi fitur `net`); konversi `From` tersedia saat `net` aktif.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardStatus {
    Idle,
    Sending,
    /// Text was queued, but the receiver did not confirm the result in time.
    Unconfirmed,
    Receiving,
    Applied,
    TooLarge,
    Failed,
}

#[cfg(feature = "net")]
impl From<ClipboardStatus> for crate::engine::api::ClipboardStatus {
    fn from(s: ClipboardStatus) -> Self {
        use crate::engine::api::ClipboardStatus as A;
        match s {
            ClipboardStatus::Idle => A::Idle,
            ClipboardStatus::Sending => A::Sending,
            ClipboardStatus::Unconfirmed => A::Unconfirmed,
            ClipboardStatus::Receiving => A::Receiving,
            ClipboardStatus::Applied => A::Applied,
            ClipboardStatus::TooLarge => A::TooLarge,
            ClipboardStatus::Failed => A::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Peer ini mengendalikan perangkat saya (peer = hub saya).
    Controller,
    /// Saya mengendalikan peer ini (saya = hub peer itu).
    Target,
}

#[derive(Clone, Debug)]
pub struct PeerInfo {
    pub name: String,
    pub role: Role,
    /// Generasi sesi kendali (buram).
    pub session: u64,
    /// Yang saya izinkan untuk peer.
    pub mine: Perms,
    /// Yang peer izinkan untuk saya.
    pub theirs: Perms,
    /// `Hello.caps` lawan.
    pub caps: Caps,
}

#[derive(Clone, Copy, Debug)]
pub struct Env {
    pub now: Instant,
    /// `backend.change_token()` saat ini.
    pub token: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Endpoint {
    Local,
    Peer(DeviceId),
}

#[derive(Clone, PartialEq)]
pub enum Output {
    Send(DeviceId, Message),
    /// Engine: `backend.read()` lalu `on_local_read(version, ..)`.
    ReadLocal {
        version: u64,
    },
    /// Engine: `write_text`/`write_files(.., expect_token)` lalu `publish_result`.
    Publish(Publication),
    /// Hub: jalankan transfer berkas; lalu panggil `files_offered`.
    NeedFiles {
        source: Endpoint,
        version: u64,
        dst: Endpoint,
    },
    /// Hub: `TransferCancel` ke tujuan; tujuan: buang staging.
    CancelFiles {
        peer: Endpoint,
        offer: OfferId,
    },
    /// Engine: `clear_if_token(token)`.
    Release {
        token: u64,
    },
    Status(ClipboardStatus),
}

/// Pesan untuk log: teks clipboard disensor.
pub fn redacted(msg: &Message) -> String {
    match msg {
        Message::ClipData { version, text } => {
            format!(
                "ClipData {{ version: {version}, text: <{} bytes> }}",
                text.len()
            )
        }
        Message::ClipOffer {
            version,
            origin,
            explicit,
            payload,
        } => {
            let p = match payload {
                ClipPayload::Text(t) => format!("Text(<{} bytes>)", t.len()),
                ClipPayload::Files { offer } => format!("Files({offer:?})"),
            };
            format!(
                "ClipOffer {{ version: {version}, origin: {origin:?}, explicit: {explicit}, payload: {p} }}"
            )
        }
        other => format!("{other:?}"),
    }
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Output::Send(to, msg) => write!(f, "Send({to:?}, {})", redacted(msg)),
            Output::ReadLocal { version } => write!(f, "ReadLocal {{ version: {version} }}"),
            Output::Publish(p) => write!(f, "Publish({p:?})"),
            Output::NeedFiles {
                source,
                version,
                dst,
            } => write!(
                f,
                "NeedFiles {{ source: {source:?}, version: {version}, dst: {dst:?} }}"
            ),
            Output::CancelFiles { peer, offer } => {
                write!(f, "CancelFiles {{ peer: {peer:?}, offer: {offer:?} }}")
            }
            Output::Release { token } => write!(f, "Release {{ token: {token} }}"),
            Output::Status(s) => write!(f, "Status({s:?})"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    NotController,
    UnknownPeer,
    NothingToSend,
    Permission,
    Paused,
    Unsupported,
}

/// Dari `ClipWriteError::{Changed, Io(WouldBlock), Io(_)}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishFailure {
    Changed,
    Busy,
    Failed,
}

// ------------------------------------------------------------ keadaan internal

struct PeerState {
    info: PeerInfo,
    /// Batas versi announce dari peer ini pada sesi ini (hub).
    announce_limit: Option<u64>,
}

#[derive(Clone, Copy)]
struct PendingResult {
    peer: DeviceId,
    session: u64,
    version: u64,
    text_deadline: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Announced {
    version: u64,
    token: u64,
    /// false: isi tertahan hanya boleh dikirim ke tujuan yang dipilih secara eksplisit.
    shared: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Waiter {
    Peer(DeviceId),
    Hub,
}

#[derive(Clone, Copy)]
struct Latest {
    source: Endpoint,
    session: u64,
    version: u64,
    kind: ClipKind,
}

struct Cache {
    source: Endpoint,
    session: u64,
    version: u64,
    text: String,
}

struct Fetch {
    source: Endpoint,
    session: u64,
    version: u64,
    since: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    WaitText,
    WaitFiles,
}

/// Identitas lokal. Versi ini milik sumber, bukan versi ClipOffer tujuan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileJob {
    pub id: u64,
    pub source: Endpoint,
    pub source_generation: u64,
    pub version: u64,
    pub token: Option<u64>,
    pub dst: Endpoint,
    pub dst_generation: u64,
    pub explicit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileKey {
    Job(u64, OfferId),
    Received {
        peer: DeviceId,
        generation: u64,
        version: u64,
        offer: OfferId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileProgress {
    Preparing { entries: u32, bytes: u64 },
    Manifest,
    TransferDone,
}

#[derive(Clone, Copy)]
struct FileClock {
    start: Instant,
    last: Instant,
    phase: FileProgress,
}

impl FileClock {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            last: now,
            phase: FileProgress::Preparing {
                entries: 0,
                bytes: 0,
            },
        }
    }

    fn expired(&self, now: Instant) -> bool {
        match self.phase {
            FileProgress::Manifest => false, // TransferManager owns the data timer.
            phase => {
                now.saturating_duration_since(self.last) >= FILE_IDLE
                    || (matches!(phase, FileProgress::Preparing { .. })
                        && now.saturating_duration_since(self.start)
                            >= Duration::from_secs(24 * 3600))
            }
        }
    }

    fn advance(&mut self, next: FileProgress, now: Instant) -> bool {
        if self.expired(now) {
            return false;
        }
        let valid = match (self.phase, next) {
            (
                FileProgress::Preparing {
                    entries: a,
                    bytes: b,
                },
                FileProgress::Preparing { entries, bytes },
            ) => {
                bytes <= crate::transfer_manifest::MAX_TOTAL_BYTES
                    && entries as usize <= crate::proto::MAX_TRANSFER_ENTRIES
                    && entries >= a
                    && bytes >= b
                    && (entries > a || bytes > b)
            }
            (FileProgress::Preparing { .. }, FileProgress::Manifest)
            | (FileProgress::Manifest, FileProgress::TransferDone) => true,
            _ => false,
        };
        if valid {
            self.phase = next;
            self.last = now;
        }
        valid
    }
}

#[derive(Clone, Copy)]
struct Job {
    file: Option<(FileJob, FileClock)>,
    dest: Endpoint,
    explicit: bool,
    stage: Stage,
}

/// Tawaran berkas ke tujuan yang `ClipResult`-nya belum tiba.
struct Outstanding {
    file: FileJob,
    clock: FileClock,
    dest: DeviceId,
    out_version: u64,
    offer: OfferId,
    explicit: bool,
}

/// Berkas diterima (staging) menunggu `files_ready`.
struct Staging {
    key: FileKey,
    clock: FileClock,
    prepared: Prepared,
    peer: DeviceId,
    offer: OfferId,
    version: u64,
    /// Kirim `ClipResult` ke `peer` (jalur tujuan); hub lokal tidak.
    reply: bool,
}

impl Staging {
    fn peer_endpoint_matches(
        &self,
        leg: Endpoint,
        generation: u64,
        peers: &BTreeMap<DeviceId, PeerState>,
    ) -> bool {
        leg == Endpoint::Peer(self.peer)
            && peers
                .get(&self.peer)
                .is_some_and(|p| p.info.session == generation)
    }
}

struct Inflight {
    file_key: Option<FileKey>,
    publication: Publication,
    reply: Option<DeviceId>,
    local_gen: u64,
    busy: u8,
    retry: bool,
    /// Ditarik (jeda, kepercayaan/izin dicabut); hasil `Ok` dilepas, bukan diterapkan.
    withdrawn: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PermissionIssue {
    pub source: Endpoint,
    pub generation: u64,
    pub version: u64,
    pub dest: Endpoint,
    pub dest_generation: u64,
    pub files: bool,
    pub reason: &'static str,
}

fn missing_permission(sender: Perms, receiver: Perms, files: bool) -> Option<&'static str> {
    if !sender.clip_read {
        Some("The sending device needs clipboard read permission")
    } else if !receiver.clip_write {
        Some("The receiving device needs clipboard write permission")
    } else if files && !sender.files_send {
        Some("The sending device needs permission to send files")
    } else if files && !receiver.files_receive {
        Some("The receiving device needs permission to receive files")
    } else {
        None
    }
}

type Handled = (Endpoint, Endpoint, u64, u64);

pub struct ClipSync {
    self_id: DeviceId,
    self_name: String,
    caps: ClipCaps,
    clip: Clipboard,
    paused: bool,
    peers: BTreeMap<DeviceId, PeerState>,
    revoked: BTreeSet<DeviceId>,
    // sumber
    last_token: Option<u64>,
    local_version: u64,
    local_gen: u64,
    announced: Option<Announced>,
    waiters: Vec<(u64, Waiter)>,
    // hub
    focus: FocusView,
    latest: Option<Latest>,
    cache: Option<Cache>,
    fetch: Option<Fetch>,
    jobs: Vec<Job>,
    next_job: u64,
    visible_file_job: Option<u64>,
    handled: Option<Handled>,
    /// (sumber, sesi, versi) teks peer mesh yang sudah diterapkan di sini.
    mesh_handled: Option<(DeviceId, u64, u64)>,
    /// Perangkat ini pengendali (`Settings.controller`). Tawaran otomatis yang
    /// mengikuti fokus hanya milik pengendali.
    controller: bool,
    pub(crate) permission_issue: Option<PermissionIssue>,
    outstanding: Vec<Outstanding>,
    /// Jalur yang ditampilkan di UI. Hanya jawaban tawaran ini boleh mengubah status kirim.
    pending_result: Option<PendingResult>,
    // Keep offer versions unique across reconnects, including the first offer of a new session.
    out_version: u64,
    // tujuan
    lease: Option<(DeviceId, LeasePurpose)>,
    staging: Vec<Staging>,
    inflight: Vec<Inflight>,
}

impl fmt::Debug for ClipSync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClipSync")
            .field("peers", &self.peers.len())
            .field("paused", &self.paused)
            .field("local_version", &self.local_version)
            .finish_non_exhaustive()
    }
}

fn truncate_name(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name.to_owned();
    }
    let mut end = MAX_NAME_BYTES;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_owned()
}

fn kind_matches(kind: ClipKind, caps: Caps) -> bool {
    match kind {
        ClipKind::Text { .. } => caps.contains(Caps::CLIP_TEXT),
        ClipKind::Files { .. } => caps.contains(Caps::CLIP_FILES),
    }
}

fn local_kind_ok(kind: ClipKind, caps: ClipCaps) -> bool {
    match kind {
        ClipKind::Text { .. } => caps.text,
        ClipKind::Files { .. } => caps.files,
    }
}

impl ClipSync {
    pub fn new(self_id: DeviceId, self_name: String, caps: ClipCaps) -> Self {
        Self {
            self_id,
            self_name,
            caps,
            clip: Clipboard::new([], MAX_TEXT_BYTES).expect("MAX_TEXT_BYTES sah"),
            paused: false,
            peers: BTreeMap::new(),
            revoked: BTreeSet::new(),
            last_token: None,
            local_version: 0,
            local_gen: 0,
            announced: None,
            waiters: Vec::new(),
            focus: FocusView::Local,
            latest: None,
            cache: None,
            fetch: None,
            jobs: Vec::new(),
            next_job: 0,
            visible_file_job: None,
            handled: None,
            mesh_handled: None,
            controller: false,
            permission_issue: None,
            outstanding: Vec::new(),
            pending_result: None,
            out_version: 0,
            lease: None,
            staging: Vec::new(),
            inflight: Vec::new(),
        }
    }

    /// Bit `Hello.caps` untuk clipboard.
    pub fn hello_caps(caps: ClipCaps) -> Caps {
        let mut c = Caps::empty();
        if caps.text {
            c |= Caps::CLIP_TEXT;
        }
        if caps.files {
            c |= Caps::CLIP_FILES;
        }
        c
    }

    /// Keadaan awal: isi yang sudah ada saat start tidak diumumkan.
    pub fn prime(&mut self, meta: ClipMeta) {
        self.last_token = Some(meta.token);
    }

    #[cfg(feature = "net")]
    pub(crate) fn has_latest(&self) -> bool {
        self.latest.is_some()
    }

    pub fn set_controller(&mut self, on: bool) {
        self.controller = on;
    }

    /// `Settings.name` berubah (berlaku untuk pengumuman/tawaran keluar berikutnya).
    pub fn set_name(&mut self, name: String) {
        self.self_name = name;
    }

    // ------------------------------------------------------------ peer

    pub fn peer_up(&mut self, peer: DeviceId, info: PeerInfo, env: Env) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        self.revoked.remove(&peer);
        self.drop_peer_work(peer, true, &mut out);
        // Sesi lama (bila tanpa peer_down) tidak lagi hidup: berkas tertundanya
        // yang dibuang `begin_session` tidak boleh dijawab ke sesi baru.
        self.peers.remove(&peer);
        self.clip.trust(peer);
        self.clip.begin_session(peer, info.session);
        self.drain(&mut out);
        // Izin bisa dicabut saat peer terputus; isi lama miliknya dilepas di sini.
        if let Some(token) = self.clip.set_permission(peer, info.mine.clip_write) {
            out.push(Output::Release { token });
        }
        // Izin tulis mati yang baru terlihat di sini juga menarik tulisan berjalan;
        // harus sebelum `insert` supaya entri retry dibuang tanpa pesan.
        if !info.mine.clip_write {
            self.withdraw_inflight(Some(peer), &mut out);
        }
        self.peers.insert(
            peer,
            PeerState {
                info,
                announce_limit: None,
            },
        );
        self.drain(&mut out);
        self.refresh_focus(&mut out);
        out
    }

    pub fn peer_updated(
        &mut self,
        peer: DeviceId,
        mine: Perms,
        theirs: Perms,
        env: Env,
    ) -> Vec<Output> {
        let mut out = Vec::new();
        let Some(ps) = self.peers.get_mut(&peer) else {
            // Peer terputus: pencabutan izin tetap melepas isi miliknya sekarang.
            if !mine.clip_write {
                if let Some(token) = self.clip.set_permission(peer, false) {
                    out.push(Output::Release { token });
                }
                self.withdraw_inflight(Some(peer), &mut out);
            }
            return out;
        };
        let old_perms = (ps.info.mine, ps.info.theirs);
        let role = ps.info.role;
        let old = ps.info.mine.clip_write;
        ps.info.mine = mine;
        ps.info.theirs = theirs;
        if old != mine.clip_write {
            if let Some(token) = self.clip.set_permission(peer, mine.clip_write) {
                out.push(Output::Release { token });
            }
            if !mine.clip_write {
                self.withdraw_inflight(Some(peer), &mut out);
            }
        }
        if !(mine.clip_write && theirs.clip_read)
            && self
                .latest
                .is_some_and(|l| l.source == Endpoint::Peer(peer))
        {
            self.cancel_outstanding(|o| o.file.source == Endpoint::Peer(peer), &mut out);
            self.clear_latest();
        }
        if !(mine.clip_read && theirs.clip_write) {
            self.fail_pending_result(peer, &mut out);
            self.jobs.retain(|j| j.dest != Endpoint::Peer(peer));
            self.cancel_outstanding_to(peer, |_| true, &mut out);
        }
        if !mine.clip_read {
            self.waiters.retain(|(_, w)| *w != Waiter::Peer(peer));
        }
        if let Some(reason) = missing_permission(theirs, mine, true) {
            let staged: Vec<_> = self
                .staging
                .iter()
                .filter(|s| s.peer == peer)
                .map(|s| (s.offer, s.version))
                .collect();
            for (offer, version) in staged {
                self.permission_issue = Some(PermissionIssue {
                    source: Endpoint::Peer(peer),
                    generation: self.generation(Endpoint::Peer(peer)),
                    version,
                    dest: Endpoint::Local,
                    dest_generation: 0,
                    files: true,
                    reason,
                });
                out.extend(self.files_failed(peer, offer, env));
                out.push(Output::CancelFiles {
                    peer: Endpoint::Peer(peer),
                    offer,
                });
            }
        }
        if old_perms != (mine, theirs) {
            if let Some(l) = self.latest {
                if role == Role::Controller
                    && l.source == Endpoint::Local
                    && self
                        .announced
                        .is_some_and(|a| a.shared && a.token == env.token)
                    && (!old_perms.0.clip_read
                        || (matches!(l.kind, ClipKind::Files { .. }) && !old_perms.0.files_send))
                {
                    self.announce_local(peer, l.kind, l.version, &mut out);
                }
                if matches!(l.kind, ClipKind::Files { .. }) {
                    let e = Endpoint::Peer(peer);
                    if missing_permission(mine, theirs, true).is_some() {
                        self.cancel_outstanding_to(peer, |_| true, &mut out);
                        self.jobs.retain(|j| j.dest != e);
                    }
                    if l.source == e && missing_permission(theirs, mine, true).is_some() {
                        self.cancel_outstanding(|o| o.file.source == e, &mut out);
                        self.jobs.clear();
                    }
                    if self.handled.is_some_and(|k| {
                        (k.0 == e && missing_permission(mine, theirs, true).is_some())
                            || (k.1 == e && missing_permission(theirs, mine, true).is_some())
                    }) {
                        self.handled = None;
                    }
                }
                self.evaluate(env, &mut out);
            }
        }
        self.drain(&mut out);
        self.refresh_focus(&mut out);
        out
    }

    pub fn peer_down(&mut self, peer: DeviceId, env: Env) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        self.clip.end_session(peer);
        self.drop_peer_work(peer, false, &mut out);
        self.peers.remove(&peer);
        if self.lease.is_some_and(|(p, _)| p == peer) {
            self.lease = None;
        }
        self.drain(&mut out);
        self.refresh_focus(&mut out);
        out
    }

    /// Hapus kepercayaan peer.
    pub fn revoke(&mut self, peer: DeviceId, env: Env) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        if let Some(token) = self.clip.revoke(peer) {
            out.push(Output::Release { token });
        }
        self.revoked.insert(peer);
        self.drop_peer_work(peer, true, &mut out);
        self.peers.remove(&peer);
        self.withdraw_inflight(Some(peer), &mut out);
        if self.lease.is_some_and(|(p, _)| p == peer) {
            self.lease = None;
        }
        self.drain(&mut out);
        self.refresh_focus(&mut out);
        out
    }

    pub fn set_paused(&mut self, paused: bool, env: Env) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        if self.paused == paused {
            return out;
        }
        self.paused = paused;
        self.clip.set_paused(paused);
        if paused {
            if self.pending_result.take().is_some() {
                out.push(Output::Status(ClipboardStatus::Idle));
            }
            self.clear_latest();
            self.waiters.clear();
            self.announced = None;
            self.cancel_outstanding(|_| true, &mut out);
            self.withdraw_inflight(None, &mut out);
        } else {
            // Isi yang disalin selama jeda boleh dicatat ulang oleh Kirim eksplisit.
            self.last_token = None;
        }
        self.drain(&mut out);
        out
    }

    // ------------------------------------------------------------ sumber

    pub fn on_local_change(&mut self, meta: ClipMeta, env: Env) -> Vec<Output> {
        self.record_local_change(meta, Some(env), true)
    }

    /// Tanpa `focus_env`, pemanggil memilih tujuan setelah salinan tercatat.
    pub(crate) fn record_local_change(
        &mut self,
        meta: ClipMeta,
        focus_env: Option<Env>,
        announce: bool,
    ) -> Vec<Output> {
        let mut out = Vec::new();
        if self.last_token == Some(meta.token) {
            return out;
        }
        self.last_token = Some(meta.token);
        // Gema dari tulisan kita sendiri bukan salinan pengguna.
        if meta.ours && self.clip.owned_token() == Some(meta.token) {
            return out;
        }
        self.pending_result = None;
        self.local_gen += 1;
        // Salinan baru membatalkan semua yang tertunda dan membatalkan layanan fetch lama.
        let _ = self.clip.local_copy(meta.token);
        self.announced = None;
        self.waiters.clear();
        self.drain(&mut out);
        let announce_kind = match meta.kind {
            Some(k)
                if !meta.ours && !meta.sensitive && !self.paused && local_kind_ok(k, self.caps) =>
            {
                Some(k)
            }
            _ => None,
        };
        let Some(kind) = announce_kind else {
            if !meta.ours {
                // Isi baru yang tidak boleh dibagikan: isi lama bukan lagi isi clipboard.
                self.cancel_outstanding(|_| true, &mut out);
                self.clear_latest();
            }
            return out;
        };
        if let ClipKind::Text { bytes } = kind {
            if bytes as usize > MAX_CLIP_TEXT_BYTES {
                self.clear_latest();
                out.push(Output::Status(ClipboardStatus::TooLarge));
                return out;
            }
        }
        // Satu deret versi untuk pengumuman dan tawaran: penerima mesh memakai satu
        // batas basi per (sumber, sesi) untuk keduanya.
        self.out_version += 1;
        self.local_version = self.out_version;
        let version = self.local_version;
        self.announced = Some(Announced {
            version,
            token: meta.token,
            shared: announce,
        });
        // Pengendali menerima semua jenis. Peer mesh lain hanya teks, dan hanya bila
        // izin kedua arah sudah ada.
        // ponytail: berkas tidak disebar ke semua peer (bisa ber-GiB per salinan);
        // berkas mengikuti fokus hub atau Kirim eksplisit.
        let text = matches!(kind, ClipKind::Text { .. });
        let controllers: Vec<_> = self
            .peers
            .iter()
            .filter(|(_, p)| {
                announce
                    && (p.info.role == Role::Controller
                        || (text
                            && p.info.caps.contains(Caps::CLIP_MESH)
                            && p.info.mine.clip_read
                            && p.info.theirs.clip_write))
            })
            .map(|(&id, _)| id)
            .collect();
        for peer in controllers {
            self.announce_local(peer, kind, version, &mut out);
        }
        self.cancel_outstanding(|_| true, &mut out);
        self.set_latest(Latest {
            source: Endpoint::Local,
            session: 0,
            version,
            kind,
        });
        if let Some(env) = focus_env {
            self.evaluate(env, &mut out);
        }
        out
    }

    fn announce_local(
        &mut self,
        peer: DeviceId,
        kind: ClipKind,
        version: u64,
        out: &mut Vec<Output>,
    ) {
        let info = &self.peers[&peer].info;
        if !kind_matches(kind, info.caps) {
            return;
        }
        let files = matches!(kind, ClipKind::Files { .. });
        if !info.mine.clip_read || (files && !info.mine.files_send) {
            let reason = if !info.mine.clip_read {
                "This device needs clipboard read permission"
            } else {
                "This device needs permission to send files"
            };
            self.permission_issue = Some(PermissionIssue {
                source: Endpoint::Local,
                generation: 0,
                version,
                dest: Endpoint::Peer(peer),
                dest_generation: info.session,
                files,
                reason,
            });
            out.push(Output::Status(ClipboardStatus::Failed));
        } else {
            self.send(out, peer, Message::ClipAnnounce { version, kind });
        }
    }

    pub fn on_local_read(&mut self, version: u64, read: ClipRead, env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        let Some(a) = self.announced else {
            return out;
        };
        if a.version != version {
            return out;
        }
        let waiters: Vec<Waiter> = self
            .waiters
            .iter()
            .filter(|(v, _)| *v == version)
            .map(|(_, w)| *w)
            .collect();
        self.waiters.retain(|(v, _)| *v != version);
        if self.paused || read.token != a.token || read.sensitive || read.ours {
            return out;
        }
        let ClipContent::Text(text) = read.content else {
            return out;
        };
        if text.is_empty() {
            return out;
        }
        if text.len() > MAX_CLIP_TEXT_BYTES {
            out.push(Output::Status(ClipboardStatus::TooLarge));
            return out;
        }
        let mut sent = false;
        for w in waiters {
            match w {
                Waiter::Peer(p) => {
                    let ok = self.peers.get(&p).is_some_and(|s| {
                        (s.info.role == Role::Controller || s.info.caps.contains(Caps::CLIP_MESH))
                            && s.info.mine.clip_read
                    });
                    if ok {
                        self.send(
                            &mut out,
                            p,
                            Message::ClipData {
                                version,
                                text: text.clone(),
                            },
                        );
                        // Peer mesh menerapkan sendiri dan tidak membalas ClipResult.
                        sent |= !self.peers[&p].info.caps.contains(Caps::CLIP_MESH);
                    }
                }
                Waiter::Hub => self.accept_fetched(Endpoint::Local, 0, version, text.clone()),
            }
        }
        if sent {
            out.push(Output::Status(ClipboardStatus::Sending));
        }
        self.run_text_jobs(env, &mut out);
        out
    }

    /// Pembacaan clipboard OS gagal untuk `ReadLocal`: lepaskan waiters & fetch versi ini.
    pub fn on_local_read_failed(&mut self, version: u64, _env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        self.waiters.retain(|(v, _)| *v != version);
        if self
            .fetch
            .as_ref()
            .is_some_and(|f| f.source == Endpoint::Local && f.version == version)
        {
            self.fetch = None;
            self.jobs.retain(|j| j.stage != Stage::WaitText);
            out.push(Output::Status(ClipboardStatus::Failed));
        }
        out
    }

    // ------------------------------------------------------------ pesan masuk

    pub fn on_message(&mut self, peer: DeviceId, msg: &Message, env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        let Some(ps) = self.peers.get(&peer) else {
            return out;
        };
        let role = ps.info.role;
        // Peer mesh setara: boleh menjadi sumber maupun tujuan apa pun perannya.
        let mesh = ps.info.caps.contains(Caps::CLIP_MESH);
        match msg {
            // Berkas hanya diumumkan target ke hubnya; mesh hanya menyebar teks.
            Message::ClipAnnounce { version, kind }
                if role == Role::Target || (mesh && matches!(kind, ClipKind::Text { .. })) =>
            {
                self.handle_announce(peer, *version, *kind, env, &mut out);
            }
            Message::ClipFetch { version } if role == Role::Controller || mesh => {
                self.handle_fetch(peer, *version, &mut out);
            }
            Message::ClipData { version, text } if role == Role::Target || mesh => {
                self.handle_data(peer, *version, text, env, &mut out);
            }
            Message::ClipOffer {
                version,
                explicit,
                payload,
                ..
            } => self.handle_offer(peer, *version, *explicit, payload, env, &mut out),
            Message::ClipResult { version, applied } if role == Role::Target || mesh => {
                self.expire_text_result(env.now, &mut out);
                self.handle_result(peer, *version, *applied, &mut out);
            }
            _ => {}
        }
        out
    }

    fn handle_announce(
        &mut self,
        peer: DeviceId,
        version: u64,
        kind: ClipKind,
        env: Env,
        out: &mut Vec<Output>,
    ) {
        if self.paused {
            return;
        }
        let Some(ps) = self.peers.get_mut(&peer) else {
            return;
        };
        if !kind_matches(kind, ps.info.caps) || ps.announce_limit.is_some_and(|v| version <= v) {
            return;
        }
        if !(ps.info.mine.clip_write && ps.info.theirs.clip_read) {
            self.permission_issue = Some(PermissionIssue {
                source: Endpoint::Peer(peer),
                generation: ps.info.session,
                version,
                dest: Endpoint::Local,
                dest_generation: 0,
                files: matches!(kind, ClipKind::Files { .. }),
                reason: if ps.info.mine.clip_write {
                    "The source device needs clipboard read permission"
                } else {
                    "The controller needs clipboard write permission"
                },
            });
            out.push(Output::Status(ClipboardStatus::Failed));
            return;
        }
        if matches!(kind, ClipKind::Text { bytes } if bytes as usize > MAX_CLIP_TEXT_BYTES) {
            return;
        }
        ps.announce_limit = Some(version);
        let session = ps.info.session;
        self.cancel_outstanding(|_| true, out);
        self.set_latest(Latest {
            source: Endpoint::Peer(peer),
            session,
            version,
            kind,
        });
        self.evaluate(env, out);
    }

    fn handle_fetch(&mut self, peer: DeviceId, version: u64, out: &mut Vec<Output>) {
        let Some(ps) = self.peers.get(&peer) else {
            return;
        };
        if self.paused || !ps.info.mine.clip_read {
            return;
        }
        if !self
            .announced
            .is_some_and(|a| a.shared && a.version == version)
        {
            return;
        }
        // Selalu baca ulang: bila baca sebelumnya gagal tanpa laporan, penanti lama
        // tidak boleh membuat permintaan berikutnya diam selamanya.
        self.add_waiter(version, Waiter::Peer(peer));
        out.push(Output::ReadLocal { version });
    }

    fn handle_data(
        &mut self,
        peer: DeviceId,
        version: u64,
        text: &str,
        env: Env,
        out: &mut Vec<Output>,
    ) {
        let Some(ps) = self.peers.get(&peer) else {
            return;
        };
        let session = ps.info.session;
        let (Some(l), Some(f)) = (self.latest, self.fetch.as_ref()) else {
            return;
        };
        let src = Endpoint::Peer(peer);
        if f.source != src
            || f.session != session
            || f.version != version
            || l.source != src
            || l.session != session
            || l.version != version
            || text.len() > MAX_CLIP_TEXT_BYTES
        {
            return;
        }
        if !self.source_leg_ok(peer) {
            self.clear_latest();
            return;
        }
        self.accept_fetched(src, session, version, text.to_owned());
        self.run_text_jobs(env, out);
    }

    fn handle_result(
        &mut self,
        peer: DeviceId,
        version: u64,
        applied: bool,
        out: &mut Vec<Output>,
    ) {
        self.outstanding
            .retain(|o| !(o.dest == peer && o.out_version == version));
        if self.pending_matches(peer, version) {
            self.pending_result = None;
            out.push(Output::Status(if applied {
                ClipboardStatus::Applied
            } else {
                ClipboardStatus::Failed
            }));
        }
    }

    fn handle_offer(
        &mut self,
        peer: DeviceId,
        version: u64,
        explicit: bool,
        payload: &ClipPayload,
        env: Env,
        out: &mut Vec<Output>,
    ) {
        let Some(ps) = self.peers.get(&peer) else {
            return;
        };
        let session = ps.info.session;
        let role = ps.info.role;
        let supported = match payload {
            ClipPayload::Text(_) => self.caps.text,
            ClipPayload::Files { .. } => self.caps.files,
        };
        let lease_ok = matches!(self.lease, Some((p, LeasePurpose::Focus)) if p == peer);
        // Eksplisit: dari peer berizin mana pun. Otomatis: hanya dari pengendali
        // yang memegang lease Focus.
        if !supported || (!explicit && (role != Role::Controller || !lease_ok)) {
            self.reject_offer(peer, version, payload, out);
            return;
        }
        let files = matches!(payload, ClipPayload::Files { .. });
        if let Some(reason) = missing_permission(ps.info.theirs, ps.info.mine, files) {
            self.permission_issue = Some(PermissionIssue {
                source: Endpoint::Peer(peer),
                generation: session,
                version,
                dest: Endpoint::Local,
                dest_generation: 0,
                files,
                reason,
            });
            self.reject_offer(peer, version, payload, out);
            out.push(Output::Status(ClipboardStatus::Failed));
            return;
        }
        let p_payload = match payload {
            ClipPayload::Text(t) => Payload::Text(t.clone()),
            ClipPayload::Files { offer } => Payload::Files(*offer),
        };
        let offer = Offer {
            source: peer,
            session,
            version,
            explicit,
            payload: p_payload,
        };
        let prepared = match self.prepare(offer, env.token, out) {
            Ok(p) => p,
            Err(_) => {
                self.drain(out);
                self.reject_offer(peer, version, payload, out);
                return;
            }
        };
        self.drain(out);
        // Clipboard lokal akan berisi tawaran ini: isi peer yang tercatat sebagai
        // `latest` bukan lagi isi clipboard, jadi tidak boleh dikirim ulang.
        if self.latest.is_some_and(|l| l.source != Endpoint::Local) {
            self.cancel_outstanding(|_| true, out);
            self.clear_latest();
        }
        match payload {
            ClipPayload::Text(_) => {
                self.apply_prepared(prepared, Some(peer), version, None, out);
            }
            ClipPayload::Files { offer } => {
                self.pending_result = None;
                self.staging.push(Staging {
                    key: FileKey::Received {
                        peer,
                        generation: self.peers[&peer].info.session,
                        version,
                        offer: *offer,
                    },
                    clock: FileClock::new(env.now),
                    prepared,
                    peer,
                    offer: *offer,
                    version,
                    reply: true,
                });
                out.push(Output::Status(ClipboardStatus::Receiving));
            }
        }
    }

    fn reject_offer(
        &mut self,
        peer: DeviceId,
        version: u64,
        payload: &ClipPayload,
        out: &mut Vec<Output>,
    ) {
        self.send(
            out,
            peer,
            Message::ClipResult {
                version,
                applied: false,
            },
        );
        if let ClipPayload::Files { offer } = payload {
            out.push(Output::CancelFiles {
                peer: Endpoint::Peer(peer),
                offer: *offer,
            });
        }
    }

    fn prepare(
        &mut self,
        offer: Offer,
        token: u64,
        out: &mut Vec<Output>,
    ) -> Result<Prepared, crate::clipboard::Reject> {
        let prepared = self.clip.prepare(offer, token)?;
        // Retry Busy tidak lagi berada di staging. Tawaran baru yang diterima
        // mengambil alih sebelum tick dapat menulis berkas lama ke clipboard.
        while let Some(pos) = self
            .inflight
            .iter()
            .position(|i| i.retry && i.file_key.is_some())
        {
            let old = self.inflight.remove(pos);
            if self.inflight_live(&old.publication) {
                self.fail_inflight(old, false, out);
            }
        }
        Ok(prepared)
    }

    /// `Clipboard::apply` lalu `Publish`; gagal -> `ClipResult` false bila `reply`.
    fn apply_prepared(
        &mut self,
        prepared: Prepared,
        reply: Option<DeviceId>,
        version: u64,
        file_key: Option<FileKey>,
        out: &mut Vec<Output>,
    ) {
        match self.clip.apply(prepared) {
            Some(publication) => {
                self.pending_result = None;
                self.inflight.push(Inflight {
                    file_key,
                    publication: publication.clone(),
                    reply,
                    local_gen: self.local_gen,
                    busy: 0,
                    retry: false,
                    withdrawn: false,
                });
                out.push(Output::Publish(publication));
            }
            None => {
                self.drain(out);
                if let Some(p) = reply {
                    self.send(
                        out,
                        p,
                        Message::ClipResult {
                            version,
                            applied: false,
                        },
                    );
                }
            }
        }
    }

    // ------------------------------------------------------------ fokus dan lease

    /// Hub: fokus router berubah.
    pub fn on_focus_changed(&mut self, new: FocusView, env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        if self.focus == new {
            return out;
        }
        self.focus = new;
        self.refresh_focus(&mut out);
        let nd = self.focus_dest();
        if self.jobs.iter().any(|j| {
            !j.explicit
                && Some(j.dest) != nd
                && j.file
                    .is_some_and(|(f, _)| Some(f.id) == self.visible_file_job)
        }) {
            self.visible_file_job = None;
            out.push(Output::Status(ClipboardStatus::Idle));
        }
        self.jobs.retain(|j| j.explicit || Some(j.dest) == nd);
        self.cancel_outstanding(
            |o| !o.explicit && Some(Endpoint::Peer(o.dest)) != nd,
            &mut out,
        );
        self.handled = None;
        self.drain(&mut out);
        self.evaluate(env, &mut out);
        out
    }

    /// Tujuan: lease aktif dari pengendali berubah.
    pub fn on_target_lease_changed(
        &mut self,
        active: Option<(DeviceId, LeasePurpose)>,
        env: Env,
    ) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        self.lease = active;
        self.refresh_focus(&mut out);
        out
    }

    /// A new explicit send owns the visible status, even if reading the OS
    /// clipboard fails before we can start a job. Keep file cleanup independent.
    pub(crate) fn supersede_send_status(&mut self) {
        self.pending_result = None;
        self.visible_file_job = None;
    }

    /// Hub: kirim eksplisit isi terbaru ke satu peer (berlaku juga saat Broadcast).
    pub fn send_to(&mut self, peer: DeviceId, env: Env) -> Result<Vec<Output>, SendError> {
        self.supersede_send_status();
        let ps = self.peers.get(&peer).ok_or(SendError::UnknownPeer)?;
        // Peer versi lama hanya menerima dari pengendalinya.
        if !ps.info.caps.contains(Caps::CLIP_MESH)
            && !(self.controller && ps.info.role == Role::Target)
        {
            return Err(SendError::NotController);
        }
        if self.paused {
            return Err(SendError::Paused);
        }
        let mut out = Vec::new();
        self.start_job(Endpoint::Peer(peer), true, env, &mut out)?;
        Ok(out)
    }

    // ------------------------------------------------------------ berkas

    fn generation(&self, endpoint: Endpoint) -> u64 {
        match endpoint {
            Endpoint::Local => 0,
            Endpoint::Peer(p) => self.peers[&p].info.session,
        }
    }

    pub(crate) fn waiting_file(&self, dst: Endpoint) -> Option<FileJob> {
        self.jobs
            .iter()
            .find(|j| j.dest == dst)?
            .file
            .map(|(job, _)| job)
    }

    pub(crate) fn waiting_id(&self, id: u64) -> Option<FileJob> {
        self.jobs
            .iter()
            .filter_map(|j| j.file)
            .map(|(job, _)| job)
            .find(|job| job.id == id)
    }

    pub(crate) fn fail_start(&mut self, id: u64) -> Vec<Output> {
        let Some(pos) = self
            .jobs
            .iter()
            .position(|j| j.file.is_some_and(|(f, _)| f.id == id))
        else {
            return vec![];
        };
        self.jobs.remove(pos);
        if self.visible_file_job == Some(id) {
            self.visible_file_job = None;
            vec![Output::Status(ClipboardStatus::Failed)]
        } else {
            vec![]
        }
    }

    pub(crate) fn file_progress(
        &mut self,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
        next: FileProgress,
        now: Instant,
    ) -> bool {
        if let Some(o) = self.outstanding.iter_mut().find(|o| {
            key == FileKey::Job(o.file.id, o.offer)
                && leg == Endpoint::Peer(o.dest)
                && generation == o.file.dst_generation
        }) {
            return o.clock.advance(next, now);
        }
        self.staging
            .iter_mut()
            .find(|s| s.key == key && s.peer_endpoint_matches(leg, generation, &self.peers))
            .is_some_and(|s| s.clock.advance(next, now))
    }

    pub(crate) fn staging_key(
        &self,
        peer: DeviceId,
        generation: u64,
        offer: OfferId,
    ) -> Option<FileKey> {
        self.staging
            .iter()
            .find(|s| {
                s.offer == offer
                    && s.peer_endpoint_matches(Endpoint::Peer(peer), generation, &self.peers)
            })
            .map(|s| s.key)
    }

    pub(crate) fn staging_offer(
        &self,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
    ) -> Option<(DeviceId, OfferId)> {
        self.staging
            .iter()
            .find(|s| s.key == key && s.peer_endpoint_matches(leg, generation, &self.peers))
            .map(|s| (s.peer, s.offer))
    }

    pub(crate) fn file_terminal(
        &mut self,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
        env: Env,
    ) -> Vec<Output> {
        if let Some(pos) = self.outstanding.iter().position(|o| {
            key == FileKey::Job(o.file.id, o.offer)
                && ((o.file.source == leg && o.file.source_generation == generation)
                    || (o.file.dst == leg && o.file.dst_generation == generation))
        }) {
            let o = self.outstanding.remove(pos);
            let mut out = vec![Output::CancelFiles {
                peer: Endpoint::Peer(o.dest),
                offer: o.offer,
            }];
            if self.pending_matches(o.dest, o.out_version) {
                self.pending_result = None;
                out.push(Output::Status(ClipboardStatus::Failed));
            }
            return out;
        }
        if let Some(s) = self
            .staging
            .iter()
            .find(|s| s.key == key && s.peer_endpoint_matches(leg, generation, &self.peers))
        {
            let (peer, offer) = (s.peer, s.offer);
            let mut out = self.files_failed(peer, offer, env);
            out.push(Output::CancelFiles {
                peer: Endpoint::Peer(peer),
                offer,
            });
            return out;
        }
        if let Some(pos) = self.inflight.iter().position(|i| {
            i.retry
                && i.file_key == Some(key)
                && leg == Endpoint::Peer(i.publication.source)
                && generation == i.publication.session
        }) {
            let inf = self.inflight.remove(pos);
            let mut out = Vec::new();
            if self.inflight_live(&inf.publication) {
                let current =
                    inf.publication.expect_token == env.token && inf.local_gen == self.local_gen;
                self.fail_inflight(inf, current, &mut out);
            }
            return out;
        }
        vec![]
    }

    pub(crate) fn expire_files(&mut self, env: Env) -> Vec<Output> {
        let waiting: Vec<_> = self
            .jobs
            .iter()
            .filter_map(|j| j.file)
            .filter(|(_, c)| c.expired(env.now))
            .collect();
        let mut out = Vec::new();
        for (job, _) in waiting {
            out.extend(self.fail_start(job.id));
        }
        let mut expired: Vec<_> = self
            .outstanding
            .iter()
            .filter(|o| o.clock.expired(env.now))
            .map(|o| {
                (
                    FileKey::Job(o.file.id, o.offer),
                    Endpoint::Peer(o.dest),
                    o.file.dst_generation,
                )
            })
            .collect();
        expired.extend(
            self.staging
                .iter()
                .filter(|s| s.clock.expired(env.now))
                .filter_map(|s| {
                    Some((
                        s.key,
                        Endpoint::Peer(s.peer),
                        self.peers.get(&s.peer)?.info.session,
                    ))
                }),
        );
        for (key, leg, generation) in expired {
            out.extend(self.file_terminal(key, leg, generation, env));
        }
        out
    }

    /// Hub: transfer berkas siap ditawarkan (`NeedFiles` terpenuhi).
    pub fn files_offered(
        &mut self,
        dst: Endpoint,
        source: Endpoint,
        version: u64,
        offer: OfferId,
        env: Env,
    ) -> Vec<Output> {
        let mut out = Vec::new();
        let cancel_peer = match (dst, source) {
            (Endpoint::Local, s) => s,
            (d, _) => d,
        };
        let valid_latest = self
            .latest
            .filter(|l| l.source == source && l.version == version);
        let pos = self
            .jobs
            .iter()
            .position(|j| j.dest == dst && j.stage == Stage::WaitFiles);
        let (Some(l), Some(pos)) = (valid_latest, pos) else {
            out.push(Output::CancelFiles {
                peer: cancel_peer,
                offer,
            });
            return out;
        };
        let job = self.jobs.remove(pos);
        let (file, clock) = job.file.expect("WaitFiles");
        if !self.job_valid(&job, &l)
            || clock.expired(env.now)
            || file.token.is_some_and(|t| t != env.token)
        {
            if self.visible_file_job == Some(file.id) {
                self.visible_file_job = None;
                out.push(Output::Status(ClipboardStatus::Failed));
            }
            out.push(Output::CancelFiles {
                peer: cancel_peer,
                offer,
            });
            return out;
        }
        match dst {
            Endpoint::Peer(d) => {
                let v = self.next_out(d, None);
                let msg = Message::ClipOffer {
                    version: v,
                    origin: self.origin(l.source),
                    explicit: job.explicit,
                    payload: ClipPayload::Files { offer },
                };
                self.send(&mut out, d, msg);
                self.outstanding.push(Outstanding {
                    file,
                    clock,
                    dest: d,
                    out_version: v,
                    offer,
                    explicit: job.explicit,
                });
                if self.outstanding.len() > MAX_OUTSTANDING {
                    let old = self.outstanding.remove(0);
                    out.push(Output::CancelFiles {
                        peer: Endpoint::Peer(old.dest),
                        offer: old.offer,
                    });
                }
                out.push(Output::Status(ClipboardStatus::Sending));
            }
            Endpoint::Local => {
                let Endpoint::Peer(s) = l.source else {
                    out.push(Output::CancelFiles {
                        peer: cancel_peer,
                        offer,
                    });
                    return out;
                };
                let session = self
                    .peers
                    .get(&s)
                    .map(|p| p.info.session)
                    .unwrap_or(l.session);
                let o = Offer {
                    source: s,
                    session,
                    version: l.version,
                    explicit: job.explicit,
                    payload: Payload::Files(offer),
                };
                match self.prepare(o, env.token, &mut out) {
                    Ok(prepared) => {
                        self.drain(&mut out);
                        self.staging.push(Staging {
                            key: FileKey::Job(file.id, offer),
                            clock,
                            prepared,
                            peer: s,
                            offer,
                            version: l.version,
                            reply: false,
                        });
                    }
                    Err(_) => {
                        self.drain(&mut out);
                        // Ditolak (mis. basi karena isinya sudah diterapkan): jangan
                        // biarkan status "menyiapkan berkas" menggantung.
                        if self.visible_file_job == Some(file.id) {
                            self.visible_file_job = None;
                            out.push(Output::Status(ClipboardStatus::Idle));
                        }
                        out.push(Output::CancelFiles {
                            peer: Endpoint::Peer(s),
                            offer,
                        });
                    }
                }
            }
        }
        out
    }

    /// Berkas dari `from` untuk `offer` sudah tiba di staging.
    pub fn files_ready(&mut self, from: DeviceId, offer: OfferId, env: Env) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        let Some(pos) = self
            .staging
            .iter()
            .position(|s| s.peer == from && s.offer == offer)
        else {
            return out;
        };
        let live = self.peers.contains_key(&from);
        let s = self.staging.remove(pos);
        if !live {
            return out;
        }
        let reply = s.reply.then_some(from);
        self.apply_prepared(s.prepared, reply, s.version, Some(s.key), &mut out);
        out
    }

    /// Transfer berkas dari `from` untuk `offer` gagal/dibatalkan sebelum siap.
    pub fn files_failed(&mut self, from: DeviceId, offer: OfferId, _env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        if let Some(pos) = self
            .staging
            .iter()
            .position(|s| s.peer == from && s.offer == offer)
        {
            let live = self.peers.contains_key(&from);
            let s = self.staging.remove(pos);
            self.clip.drop_pending_files(offer);
            if live && s.reply {
                self.send(
                    &mut out,
                    from,
                    Message::ClipResult {
                        version: s.version,
                        applied: false,
                    },
                );
            }
            out.push(Output::Status(ClipboardStatus::Failed));
        }
        out
    }

    pub fn expects_files(&self, peer: DeviceId, offer: OfferId) -> bool {
        self.staging
            .iter()
            .any(|s| s.peer == peer && s.offer == offer)
    }

    pub fn has_inflight_files(&self, offer: OfferId) -> bool {
        self.inflight.iter().any(|i| {
            i.retry
                && matches!(
                    i.publication.payload,
                    crate::clipboard::Payload::Files(id) if id == offer
                )
        })
    }

    // ------------------------------------------------------------ hasil tulis dan waktu

    pub fn publish_result(
        &mut self,
        prepared: Prepared,
        result: Result<u64, PublishFailure>,
        env: Env,
    ) -> Vec<Output> {
        let _ = env;
        let mut out = Vec::new();
        let Some(pos) = self
            .inflight
            .iter()
            .position(|i| i.publication.prepared == prepared)
        else {
            return out;
        };
        let src = self.inflight[pos].publication.source;
        let live = self.inflight_live(&self.inflight[pos].publication);
        let withdrawn = self.inflight[pos].withdrawn;
        match result {
            Ok(token) => {
                let inf = self.inflight.remove(pos);
                // Kepercayaan/izin dicabut atau jeda selama tulisan berjalan:
                // lepaskan isinya dan laporkan tidak diterapkan.
                if withdrawn
                    || self.paused
                    || self.revoked.contains(&src)
                    || !self.clip.is_permitted(src)
                {
                    out.push(Output::Release { token });
                    if let (true, Some(p)) = (live, inf.reply) {
                        self.send(
                            &mut out,
                            p,
                            Message::ClipResult {
                                version: inf.publication.version,
                                applied: false,
                            },
                        );
                    }
                    return out;
                }
                self.clip.published(&inf.publication, token);
                if !live {
                    return out;
                }
                if let Some(p) = inf.reply {
                    self.send(
                        &mut out,
                        p,
                        Message::ClipResult {
                            version: inf.publication.version,
                            applied: true,
                        },
                    );
                }
                out.push(Output::Status(ClipboardStatus::Applied));
            }
            Err(PublishFailure::Busy) if live && !withdrawn => {
                let inf = &mut self.inflight[pos];
                inf.busy += 1;
                if inf.busy >= MAX_BUSY_RETRIES {
                    let inf = self.inflight.remove(pos);
                    self.fail_inflight(inf, true, &mut out);
                } else {
                    inf.retry = true;
                }
            }
            Err(_) => {
                let inf = self.inflight.remove(pos);
                if live {
                    self.fail_inflight(inf, true, &mut out);
                }
            }
        }
        out
    }

    /// Tarik tulisan dari `peer` (semua bila `None`). Entri yang menunggu ulang
    /// Busy tidak punya tulisan OS yang berjalan: langsung digagalkan (hub diberi
    /// `ClipResult{applied:false}` bila sesinya hidup). Entri lain ditandai
    /// `withdrawn`; hasil `Ok`-nya nanti dilepas di `publish_result`.
    fn withdraw_inflight(&mut self, peer: Option<DeviceId>, out: &mut Vec<Output>) {
        let mut i = 0;
        while i < self.inflight.len() {
            let p = &self.inflight[i].publication;
            if peer.is_some_and(|d| d != p.source) {
                i += 1;
            } else if self.inflight[i].retry {
                let live = self.inflight_live(p);
                let inf = self.inflight.remove(i);
                if live {
                    self.fail_inflight(inf, true, out);
                }
            } else {
                self.inflight[i].withdrawn = true;
                i += 1;
            }
        }
    }

    fn fail_inflight(&mut self, inf: Inflight, visible: bool, out: &mut Vec<Output>) {
        if let Some(p) = inf.reply {
            self.send(
                out,
                p,
                Message::ClipResult {
                    version: inf.publication.version,
                    applied: false,
                },
            );
        }
        if visible {
            out.push(Output::Status(ClipboardStatus::Failed));
        }
    }

    pub fn tick(&mut self, env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        self.expire_text_result(env.now, &mut out);
        if let Some(f) = &self.fetch {
            if env.now.saturating_duration_since(f.since) >= FETCH_TIMEOUT {
                let v = f.version;
                let local = f.source == Endpoint::Local;
                self.fetch = None;
                if local {
                    self.waiters
                        .retain(|(wv, w)| !(*wv == v && *w == Waiter::Hub));
                }
                self.jobs.retain(|j| j.stage != Stage::WaitText);
                self.mesh_handled = None;
                out.push(Output::Status(ClipboardStatus::Failed));
            }
        }
        let mut i = 0;
        while i < self.inflight.len() {
            if !self.inflight[i].retry {
                i += 1;
                continue;
            }
            if self.inflight_valid(&self.inflight[i]) {
                self.inflight[i].retry = false;
                self.pending_result = None;
                out.push(Output::Publish(self.inflight[i].publication.clone()));
                i += 1;
            } else {
                let inf = self.inflight.remove(i);
                if self.inflight_live(&inf.publication) {
                    self.fail_inflight(inf, true, &mut out);
                }
            }
        }
        out
    }

    /// Sesi sumber tulisan masih hidup (tersambung dan tidak dicabut): hanya
    /// saat itu `ClipResult`/`Status` boleh dikirim untuk tulisan ini.
    fn inflight_live(&self, p: &Publication) -> bool {
        self.peers
            .get(&p.source)
            .is_some_and(|ps| ps.info.session == p.session)
    }

    fn inflight_valid(&self, inf: &Inflight) -> bool {
        let p = &inf.publication;
        let Some(ps) = self.peers.get(&p.source) else {
            return false;
        };
        if self.paused
            || ps.info.session != p.session
            || !ps.info.mine.clip_write
            || (matches!(p.payload, Payload::Files(_))
                && missing_permission(ps.info.theirs, ps.info.mine, true).is_some())
            || self.local_gen != inf.local_gen
        {
            return false;
        }
        p.explicit
            || match self.lease {
                Some((l, LeasePurpose::Focus)) => l == p.source,
                _ => self.focus == FocusView::Local && self.is_hub(),
            }
    }

    // ------------------------------------------------------------ hub: pemicu dan pekerjaan

    fn is_hub(&self) -> bool {
        self.peers.values().any(|p| p.info.role == Role::Target)
    }

    fn focus_dest(&self) -> Option<Endpoint> {
        match &self.focus {
            FocusView::Local => Some(Endpoint::Local),
            FocusView::Peer(p) => Some(Endpoint::Peer(*p)),
            FocusView::Broadcast { .. } => None,
        }
    }

    fn origin(&self, e: Endpoint) -> Origin {
        match e {
            Endpoint::Local => Origin {
                id: self.self_id,
                name: truncate_name(&self.self_name),
            },
            Endpoint::Peer(p) => Origin {
                id: p,
                name: truncate_name(
                    self.peers
                        .get(&p)
                        .map(|s| s.info.name.as_str())
                        .unwrap_or(""),
                ),
            },
        }
    }

    fn source_leg_ok(&self, s: DeviceId) -> bool {
        self.peers.get(&s).is_some_and(|p| {
            (p.info.role == Role::Target || p.info.caps.contains(Caps::CLIP_MESH))
                && p.info.mine.clip_write
                && p.info.theirs.clip_read
        })
    }

    fn dest_leg_ok(&self, d: Endpoint) -> bool {
        match d {
            Endpoint::Local => true,
            Endpoint::Peer(p) => self.peers.get(&p).is_some_and(|p| {
                (p.info.role == Role::Target || p.info.caps.contains(Caps::CLIP_MESH))
                    && p.info.mine.clip_read
                    && p.info.theirs.clip_write
            }),
        }
    }

    fn dest_supports(&self, kind: ClipKind, d: Endpoint) -> bool {
        match d {
            Endpoint::Local => local_kind_ok(kind, self.caps),
            Endpoint::Peer(p) => self
                .peers
                .get(&p)
                .is_some_and(|p| kind_matches(kind, p.info.caps)),
        }
    }

    fn job_valid(&self, job: &Job, latest: &Latest) -> bool {
        if self.paused || job.dest == latest.source {
            return false;
        }
        if let Endpoint::Peer(s) = latest.source {
            if !self.source_leg_ok(s) {
                return false;
            }
        }
        if !self.dest_leg_ok(job.dest) || !self.dest_supports(latest.kind, job.dest) {
            return false;
        }
        job.explicit || self.focus_dest() == Some(job.dest)
    }

    fn set_latest(&mut self, l: Latest) {
        self.latest = Some(l);
        self.cache = None;
        self.fetch = None;
        self.jobs.clear();
        self.handled = None;
        self.mesh_handled = None;
    }

    fn clear_latest(&mut self) {
        self.latest = None;
        self.cache = None;
        self.fetch = None;
        self.jobs.clear();
        self.handled = None;
        self.mesh_handled = None;
    }

    fn cache_matches(&self, l: &Latest) -> bool {
        self.cache.as_ref().is_some_and(|c| {
            c.source == l.source && c.session == l.session && c.version == l.version
        })
    }

    /// Pemicu otomatis: tujuan = fokus, kecuali Broadcast.
    fn evaluate(&mut self, env: Env, out: &mut Vec<Output>) {
        let Some(l) = self.latest else {
            return;
        };
        if self.paused {
            return;
        }
        // Mesh: teks dari peer mesh langsung diterapkan di sini, tanpa menunggu fokus.
        // Eksplisit secara internal supaya tidak terikat fokus/lease.
        let mesh_text = match l.source {
            Endpoint::Peer(s) if matches!(l.kind, ClipKind::Text { .. }) => self
                .peers
                .get(&s)
                .is_some_and(|p| p.info.caps.contains(Caps::CLIP_MESH))
                .then_some((s, l.session, l.version)),
            _ => None,
        };
        if mesh_text.is_some() && self.mesh_handled != mesh_text {
            self.mesh_handled = mesh_text;
            let _ = self.start_job(Endpoint::Local, true, env, out);
        }
        let Some(dest) = self.focus_dest() else {
            return;
        };
        if dest == l.source {
            return;
        }
        // Tawaran otomatis mengikuti fokus hanya dari hub ke targetnya.
        let auto_ok = match dest {
            Endpoint::Local => mesh_text.is_none() && self.is_hub(),
            Endpoint::Peer(p) => {
                self.controller
                    && self
                        .peers
                        .get(&p)
                        .is_some_and(|p| p.info.role == Role::Target)
            }
        };
        if !auto_ok {
            return;
        }
        let key = (dest, l.source, l.session, l.version);
        if self.handled == Some(key) {
            return;
        }
        match self.start_job(dest, false, env, out) {
            Ok(()) => self.handled = Some(key),
            Err(SendError::Permission) => out.push(Output::Status(ClipboardStatus::Failed)),
            Err(_) => {}
        }
    }

    fn check_route(&mut self, latest: Latest, dest: Endpoint) -> Result<(), SendError> {
        let files = matches!(latest.kind, ClipKind::Files { .. });
        for (leg, send) in [(latest.source, false), (dest, true)] {
            if let Endpoint::Peer(peer) = leg {
                let p = &self.peers.get(&peer).ok_or(SendError::UnknownPeer)?.info;
                let (a, b) = if send {
                    (p.mine, p.theirs)
                } else {
                    (p.theirs, p.mine)
                };
                if let Some(reason) = missing_permission(a, b, files) {
                    self.permission_issue = Some(PermissionIssue {
                        source: latest.source,
                        generation: latest.session,
                        version: latest.version,
                        dest,
                        dest_generation: self.generation(dest),
                        files,
                        reason,
                    });
                    return Err(SendError::Permission);
                }
            }
        }
        Ok(())
    }

    fn start_job(
        &mut self,
        dest: Endpoint,
        explicit: bool,
        env: Env,
        out: &mut Vec<Output>,
    ) -> Result<(), SendError> {
        let Some(l) = self.latest else {
            return Err(SendError::NothingToSend);
        };
        if l.source == Endpoint::Local
            && self
                .announced
                .is_none_or(|a| a.token != env.token || (!explicit && !a.shared))
        {
            return Err(SendError::NothingToSend);
        }
        if l.source == dest {
            return Err(SendError::NothingToSend);
        }
        if !self.dest_supports(l.kind, dest) {
            return Err(SendError::Unsupported);
        }
        self.check_route(l, dest)?;
        if let Endpoint::Peer(s) = l.source {
            if !self.source_leg_ok(s) {
                return Err(SendError::Permission);
            }
        }
        if !self.dest_leg_ok(dest) {
            return Err(SendError::Permission);
        }
        // Begitu mulai mengambil atau menerapkan isi untuk tujuan baru, jawaban
        // kiriman terdahulu sudah tidak menjelaskan pekerjaan yang terlihat.
        self.visible_file_job = None;
        self.pending_result = None;
        self.jobs.retain(|j| j.dest != dest);
        if let Endpoint::Peer(d) = dest {
            self.cancel_outstanding_to(d, |_| true, out);
        }
        match l.kind {
            ClipKind::Text { .. } => {
                self.jobs.push(Job {
                    file: None,
                    dest,
                    explicit,
                    stage: Stage::WaitText,
                });
                if self.cache_matches(&l) {
                    self.run_text_jobs(env, out);
                } else {
                    self.ensure_fetch(&l, env, out);
                }
            }
            ClipKind::Files { .. } => {
                self.next_job += 1;
                let file = FileJob {
                    id: self.next_job,
                    source: l.source,
                    source_generation: l.session,
                    version: l.version,
                    token: (l.source == Endpoint::Local).then_some(env.token),
                    dst: dest,
                    dst_generation: self.generation(dest),
                    explicit,
                };
                self.visible_file_job = Some(file.id);
                self.jobs.push(Job {
                    file: Some((file, FileClock::new(env.now))),
                    dest,
                    explicit,
                    stage: Stage::WaitFiles,
                });
                out.push(Output::Status(ClipboardStatus::Receiving));
                out.push(Output::NeedFiles {
                    source: l.source,
                    version: l.version,
                    dst: dest,
                });
            }
        }
        Ok(())
    }

    fn ensure_fetch(&mut self, l: &Latest, env: Env, out: &mut Vec<Output>) {
        if self.fetch.as_ref().is_some_and(|f| {
            f.source == l.source && f.session == l.session && f.version == l.version
        }) {
            out.push(Output::Status(ClipboardStatus::Receiving));
            return;
        }
        self.fetch = Some(Fetch {
            source: l.source,
            session: l.session,
            version: l.version,
            since: env.now,
        });
        match l.source {
            Endpoint::Peer(s) => self.send(out, s, Message::ClipFetch { version: l.version }),
            Endpoint::Local => {
                if self.add_waiter(l.version, Waiter::Hub) {
                    out.push(Output::ReadLocal { version: l.version });
                }
            }
        }
        out.push(Output::Status(ClipboardStatus::Receiving));
    }

    #[cfg(feature = "net")]
    pub(crate) fn preparing_route(&self) -> Option<(Endpoint, Endpoint)> {
        Some((self.latest?.source, self.jobs.last()?.dest))
    }

    fn accept_fetched(&mut self, source: Endpoint, session: u64, version: u64, text: String) {
        let matches = self
            .latest
            .is_some_and(|l| l.source == source && l.session == session && l.version == version);
        let fetching = self
            .fetch
            .as_ref()
            .is_some_and(|f| f.source == source && f.session == session && f.version == version);
        if matches && fetching {
            self.fetch = None;
            self.cache = Some(Cache {
                source,
                session,
                version,
                text,
            });
        }
    }

    /// Selesaikan semua pekerjaan teks yang menunggu cache terbaru.
    fn run_text_jobs(&mut self, env: Env, out: &mut Vec<Output>) {
        let Some(l) = self.latest else {
            return;
        };
        if !self.cache_matches(&l) {
            return;
        }
        let (text_jobs, rest): (Vec<Job>, Vec<Job>) = std::mem::take(&mut self.jobs)
            .into_iter()
            .partition(|j| j.stage == Stage::WaitText);
        self.jobs = rest;
        let text = match &self.cache {
            Some(c) => c.text.clone(),
            None => return,
        };
        for job in text_jobs {
            if !self.job_valid(&job, &l) {
                continue;
            }
            match job.dest {
                Endpoint::Peer(d) => {
                    let v = self.next_out(d, Some(env.now + TEXT_RESULT_TIMEOUT));
                    let msg = Message::ClipOffer {
                        version: v,
                        origin: self.origin(l.source),
                        explicit: job.explicit,
                        payload: ClipPayload::Text(text.clone()),
                    };
                    if msg.validate().is_ok() {
                        out.push(Output::Send(d, msg));
                        out.push(Output::Status(ClipboardStatus::Sending));
                    } else {
                        self.fail_pending_result(d, out);
                    }
                }
                Endpoint::Local => {
                    let Endpoint::Peer(s) = l.source else {
                        continue;
                    };
                    let session = self
                        .peers
                        .get(&s)
                        .map(|p| p.info.session)
                        .unwrap_or(l.session);
                    let o = Offer {
                        source: s,
                        session,
                        version: l.version,
                        explicit: job.explicit,
                        payload: Payload::Text(text.clone()),
                    };
                    match self.prepare(o, env.token, out) {
                        Ok(prepared) => {
                            self.drain(out);
                            self.apply_prepared(prepared, None, l.version, None, out);
                        }
                        Err(_) => self.drain(out),
                    }
                }
            }
        }
    }

    fn next_out(&mut self, peer: DeviceId, text_deadline: Option<Instant>) -> u64 {
        let Some(p) = self.peers.get(&peer) else {
            return 0;
        };
        self.out_version += 1;
        self.pending_result = Some(PendingResult {
            peer,
            session: p.info.session,
            version: self.out_version,
            text_deadline,
        });
        self.out_version
    }

    fn pending_matches(&self, peer: DeviceId, version: u64) -> bool {
        self.pending_result.is_some_and(|p| {
            p.peer == peer
                && p.version == version
                && self
                    .peers
                    .get(&peer)
                    .is_some_and(|current| current.info.session == p.session)
        })
    }

    fn expire_text_result(&mut self, now: Instant, out: &mut Vec<Output>) {
        if self
            .pending_result
            .and_then(|p| p.text_deadline)
            .is_some_and(|end| now >= end)
        {
            self.pending_result = None;
            out.push(Output::Status(ClipboardStatus::Unconfirmed));
        }
    }

    fn add_waiter(&mut self, version: u64, w: Waiter) -> bool {
        if self.waiters.iter().any(|(v, x)| *v == version && *x == w) {
            return false;
        }
        let first = !self.waiters.iter().any(|(v, _)| *v == version);
        self.waiters.push((version, w));
        first
    }

    // ------------------------------------------------------------ pembersihan

    fn cancel_outstanding(&mut self, pred: impl Fn(&Outstanding) -> bool, out: &mut Vec<Output>) {
        let (cancel, keep): (Vec<Outstanding>, Vec<Outstanding>) =
            std::mem::take(&mut self.outstanding)
                .into_iter()
                .partition(|o| pred(o));
        self.outstanding = keep;
        for o in cancel {
            if self.pending_matches(o.dest, o.out_version) {
                self.pending_result = None;
                out.push(Output::Status(ClipboardStatus::Idle));
            }
            out.push(Output::CancelFiles {
                peer: Endpoint::Peer(o.dest),
                offer: o.offer,
            });
        }
    }

    fn cancel_outstanding_to(
        &mut self,
        peer: DeviceId,
        pred: impl Fn(&Outstanding) -> bool,
        out: &mut Vec<Output>,
    ) {
        self.cancel_outstanding(|o| o.dest == peer && pred(o), out);
    }

    /// Buang pekerjaan hub dan sumber yang melibatkan `peer`.
    fn drop_peer_work(&mut self, peer: DeviceId, cancel: bool, out: &mut Vec<Output>) {
        if self.jobs.iter().filter_map(|j| j.file).any(|(f, _)| {
            Some(f.id) == self.visible_file_job
                && (f.source == Endpoint::Peer(peer) || f.dst == Endpoint::Peer(peer))
        }) {
            self.visible_file_job = None;
            out.push(Output::Status(ClipboardStatus::Failed));
        }
        self.fail_pending_result(peer, out);
        let e = Endpoint::Peer(peer);
        if self.latest.is_some_and(|l| l.source == e) {
            self.cancel_outstanding(|o| o.file.source == e, out);
            self.clear_latest();
        }
        self.jobs.retain(|j| j.dest != e);
        self.waiters.retain(|(_, w)| *w != Waiter::Peer(peer));
        if cancel {
            self.cancel_outstanding_to(peer, |_| true, out);
        } else {
            self.outstanding.retain(|o| o.dest != peer);
        }
    }

    fn fail_pending_result(&mut self, peer: DeviceId, out: &mut Vec<Output>) {
        if self.pending_result.is_some_and(|p| p.peer == peer) {
            self.pending_result = None;
            out.push(Output::Status(ClipboardStatus::Failed));
        }
    }

    /// Fokus `Clipboard`: lease Focus dari P -> `Lease(P)`; hub dengan fokus Local -> `Local`.
    fn refresh_focus(&mut self, out: &mut Vec<Output>) {
        let f = if let Some((p, LeasePurpose::Focus)) = self.lease {
            Focus::Lease(p)
        } else if self.focus == FocusView::Local && self.is_hub() {
            Focus::Local
        } else {
            Focus::None
        };
        if self.clip.set_focus(f).is_err() {
            let _ = self.clip.set_focus(Focus::None);
        }
        self.drain(out);
    }

    /// Berkas yang tertunda-nya dibuang `Clipboard`: batalkan staging dan beri tahu pengirim.
    fn drain(&mut self, out: &mut Vec<Output>) {
        for id in self.clip.take_dropped_files() {
            let Some(pos) = self.staging.iter().position(|s| s.offer == id) else {
                continue;
            };
            let s = self.staging.remove(pos);
            out.push(Output::CancelFiles {
                peer: Endpoint::Peer(s.peer),
                offer: id,
            });
            if s.reply && self.peers.contains_key(&s.peer) {
                self.send(
                    out,
                    s.peer,
                    Message::ClipResult {
                        version: s.version,
                        applied: false,
                    },
                );
            }
        }
    }

    /// Kirim hanya pesan yang lolos `Message::validate`.
    fn send(&self, out: &mut Vec<Output>, to: DeviceId, msg: Message) {
        if msg.validate().is_ok() {
            out.push(Output::Send(to, msg));
        } else {
            out.push(Output::Status(ClipboardStatus::Failed));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{Payload as CPayload, Reject};
    use crate::ports::ClipboardBackend;
    use crate::testkit::ws14::{full_perms, Event, NodeId, Sim};

    const FOCUS: LeasePurpose = LeasePurpose::Focus;

    fn star(n: usize) -> (Sim, NodeId, Vec<NodeId>) {
        let mut s = Sim::new();
        let h = s.add("hub");
        let ts: Vec<NodeId> = (0..n).map(|i| s.add(&format!("t{i}"))).collect();
        for &t in &ts {
            s.link(h, t);
        }
        (s, h, ts)
    }

    fn file_star(n: usize) -> (Sim, NodeId, Vec<NodeId>) {
        let (mut s, h, peers) = star(n);
        let perms = Perms {
            files_send: true,
            files_receive: true,
            ..full_perms()
        };
        for &peer in &peers {
            s.set_perms(h, peer, perms, perms);
        }
        (s, h, peers)
    }

    /// Hub berfokus ke `t` dan `t` memegang lease Focus dari hub.
    fn focus_on(s: &mut Sim, h: NodeId, t: NodeId) {
        let id = s.id(t);
        s.focus(h, FocusView::Peer(id));
        s.lease(t, Some((h, FOCUS)));
    }

    fn offers_to(s: &Sim, to: NodeId) -> Vec<(u64, bool, ClipPayload, DeviceId)> {
        s.sent_to(to)
            .into_iter()
            .filter_map(|m| match m {
                Message::ClipOffer {
                    version,
                    origin,
                    explicit,
                    payload,
                } => Some((*version, *explicit, payload.clone(), origin.id)),
                _ => None,
            })
            .collect()
    }

    fn offered_texts(s: &Sim, to: NodeId) -> Vec<String> {
        offers_to(s, to)
            .into_iter()
            .filter_map(|(_, _, p, _)| match p {
                ClipPayload::Text(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn is_announce(m: &Message) -> bool {
        matches!(m, Message::ClipAnnounce { .. })
    }
    fn is_fetch(m: &Message) -> bool {
        matches!(m, Message::ClipFetch { .. })
    }
    fn is_offer(m: &Message) -> bool {
        matches!(m, Message::ClipOffer { .. })
    }
    fn is_data(m: &Message) -> bool {
        matches!(m, Message::ClipData { .. })
    }
    fn is_result(m: &Message, ok: bool) -> bool {
        matches!(m, Message::ClipResult { applied, .. } if *applied == ok)
    }
    fn publish_pending(s: &Sim) -> bool {
        s.events.iter().any(|e| matches!(e, Event::Publish { .. }))
    }
    fn run_until_publish(s: &mut Sim) {
        while !publish_pending(s) {
            assert!(s.step(), "tidak ada Publish");
        }
    }
    fn publishes(s: &Sim, n: NodeId) -> usize {
        s.nodes[n]
            .outputs
            .iter()
            .filter(|o| matches!(o, Output::Publish(_)))
            .count()
    }

    // ---------------------------------------------------------------- 1

    #[test]
    fn rapid_copies_only_latest_applied() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_text(a, "satu");
        s.copy_text(a, "dua");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("dua"));
        assert!(!offered_texts(&s, b).contains(&"satu".to_owned()));
        assert_eq!(publishes(&s, b), 1);

        // Hasil fetch lama yang terlambat tidak menimpa yang baru.
        s.copy_text(a, "tiga");
        assert!(s.step_where(
            |e| matches!(e, Event::Msg { to, msg: Message::ClipAnnounce { .. }, .. } if *to == h)
        ));
        s.events.push_back(Event::Msg {
            from: a,
            to: h,
            msg: Message::ClipData {
                version: 2,
                text: "basi".into(),
            },
        });
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("tiga"));
        assert!(!offered_texts(&s, b).contains(&"basi".to_owned()));
    }

    #[test]
    fn late_fetch_result_of_older_announce_is_discarded() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_text(a, "satu");
        // announce v1 diproses hub -> fetch v1 terkirim
        assert!(s.step());
        s.copy_text(a, "dua");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("dua"));
        assert_eq!(offered_texts(&s, b), ["dua"]);
    }

    // ---------------------------------------------------------------- 2 dan 14

    #[test]
    fn local_copy_between_publish_and_write_text_not_overwritten() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "dari-hub");
        run_until_publish(&mut s);
        s.copy_text(b, "lokal");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("lokal"));
        assert!(s.nodes[b].handle.writes().is_empty());
        assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
        assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 0);
    }

    #[test]
    fn token_changes_right_before_write_changed_does_not_overwrite() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "dari-hub");
        run_until_publish(&mut s);
        // Perubahan eksternal yang belum dilaporkan pemantau: hanya token yang berubah.
        s.nodes[b].handle.external_set_text("sela");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("sela"));
        assert!(s.nodes[b].handle.writes().is_empty());
        assert!(s.nodes[b].statuses.contains(&ClipboardStatus::Failed));
        assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
    }

    #[test]
    fn local_copy_while_staging_files_cancels_without_publish() {
        let (mut s, h, t) = file_star(1);
        let b = t[0];
        s.hold_files = true;
        focus_on(&mut s, h, b);
        s.copy_files(h, vec!["/tmp/ws14-a".into()]);
        s.run();
        let offer = match offers_to(&s, b).as_slice() {
            [(_, false, ClipPayload::Files { offer }, _)] => *offer,
            other => panic!("tawaran berkas diharapkan: {other:?}"),
        };
        let hid = s.id(h);
        assert!(s.nodes[b].sync.expects_files(hid, offer));
        s.copy_text(b, "lokal");
        assert!(!s.nodes[b].sync.expects_files(hid, offer));
        s.run();
        assert!(s.nodes[b].cancelled.contains(&(Endpoint::Peer(hid), offer)));
        // files_ready yang terlambat diabaikan.
        let o = {
            let env = Env {
                now: s.now,
                token: s.nodes[b].clip.change_token(),
            };
            s.nodes[b].sync.files_ready(hid, offer, env)
        };
        assert!(o.is_empty());
        assert_eq!(publishes(&s, b), 0);
        assert_eq!(s.text(b).as_deref(), Some("lokal"));
        assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
    }

    // ---------------------------------------------------------------- 3

    #[test]
    fn copy_then_focus_moves_before_announce_arrives() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, a);
        s.copy_text(a, "terlambat");
        // pindah fokus sebelum pengumuman tiba di hub
        focus_on(&mut s, h, b);
        s.lease(a, None);
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("terlambat"));
        assert_eq!(s.text(h), None);
        assert_eq!(offers_to(&s, a).len(), 0);
    }

    #[test]
    fn focus_move_offers_latest_to_new_target() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, a);
        s.copy_text(a, "isi");
        s.run();
        assert_eq!(s.text(b), None);
        focus_on(&mut s, h, b);
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("isi"));
    }

    // ---------------------------------------------------------------- 4

    #[test]
    fn echo_applied_content_is_not_announced_back() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_text(a, "pantul");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("pantul"));
        assert!(s.nodes[b].handle.writes().len() == 1);
        assert_eq!(s.count_sent(b, h, is_announce), 0);
        // Fokus kembali ke A: isi terbaru berasal dari A -> tidak ada lingkaran.
        focus_on(&mut s, h, a);
        s.run();
        assert_eq!(offers_to(&s, a).len(), 0);
        assert_eq!(s.count_all(is_announce), 1);
    }

    #[test]
    fn echo_at_hub_local_apply_not_reannounced() {
        let (mut s, h, t) = star(1);
        let a = t[0];
        s.copy_text(a, "ke-hub");
        s.run();
        assert_eq!(s.text(h).as_deref(), Some("ke-hub"));
        assert_eq!(s.count_sent(h, a, is_announce), 0);
        assert!(s.nodes[h].handle.writes().len() == 1);
        // Hub berfokus ke A lalu kembali: sumbernya A sendiri -> tidak dikirim balik.
        focus_on(&mut s, h, a);
        s.run();
        assert_eq!(offers_to(&s, a).len(), 0);
    }

    // ---------------------------------------------------------------- 5

    #[test]
    fn text_of_exactly_one_mib_is_forwarded() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        let big = "a".repeat(MAX_CLIP_TEXT_BYTES);
        s.copy_text(a, &big);
        s.run();
        assert_eq!(s.text(b).map(|t| t.len()), Some(MAX_CLIP_TEXT_BYTES));
        assert!(s.count_all(is_data) == 1);
    }

    #[test]
    fn text_over_one_mib_reports_too_large_without_data() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        let big = "a".repeat(MAX_CLIP_TEXT_BYTES + 1);
        s.copy_text(a, &big);
        s.run();
        assert!(s.nodes[a].statuses.contains(&ClipboardStatus::TooLarge));
        assert_eq!(s.count_all(is_data), 0);
        assert_eq!(s.text(b), None);
        // Jalur baca (ukuran tak diketahui saat umumkan): sumber menolak mengirim.
        let hub = [1u8; 32];
        let mut c = ClipSync::new(
            [9; 32],
            "me".into(),
            ClipCaps {
                text: true,
                files: true,
            },
        );
        let env = Env {
            now: Instant::now(),
            token: 7,
        };
        c.peer_up(
            hub,
            PeerInfo {
                name: "hub".into(),
                role: Role::Controller,
                session: 1,
                mine: full_perms(),
                theirs: full_perms(),
                caps: Caps::CLIP_TEXT,
            },
            env,
        );
        let meta = ClipMeta {
            token: 7,
            kind: Some(ClipKind::Text { bytes: 0 }),
            sensitive: false,
            ours: false,
        };
        let announced = c.on_local_change(meta, env);
        assert!(matches!(
            announced.as_slice(),
            [Output::Send(_, Message::ClipAnnounce { version: 1, .. })]
        ));
        let fetch = c.on_message(hub, &Message::ClipFetch { version: 1 }, env);
        assert_eq!(fetch, vec![Output::ReadLocal { version: 1 }]);
        let read = ClipRead {
            token: 7,
            content: ClipContent::Text("b".repeat(MAX_CLIP_TEXT_BYTES + 1)),
            sensitive: false,
            ours: false,
        };
        let out = c.on_local_read(1, read, env);
        assert_eq!(out, vec![Output::Status(ClipboardStatus::TooLarge)]);
    }

    // ---------------------------------------------------------------- 6

    #[test]
    fn b_to_c_via_hub_keeps_hub_as_source_and_b_as_origin() {
        let (mut s, h, t) = star(2);
        let (b, c) = (t[0], t[1]);
        focus_on(&mut s, h, c);
        s.copy_text(b, "dari-b");
        s.run();
        assert_eq!(s.text(c).as_deref(), Some("dari-b"));
        let hid = s.id(h);
        let publication = s.nodes[c]
            .outputs
            .iter()
            .find_map(|o| match o {
                Output::Publish(p) => Some(p.clone()),
                _ => None,
            })
            .expect("Publish");
        assert_eq!(publication.source, hid);
        let offers = offers_to(&s, c);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].3, s.id(b));
        let name = s.sent_to(c).into_iter().find_map(|m| match m {
            Message::ClipOffer { origin, .. } => Some(origin.name.clone()),
            _ => None,
        });
        assert_eq!(name.as_deref(), Some("t0"));
    }

    #[test]
    fn long_origin_name_is_truncated_and_valid() {
        let mut s = Sim::new();
        let h = s.add("hub");
        let long = "é".repeat(60);
        let b = s.add(&long);
        let c = s.add("c");
        s.link(h, b);
        s.link(h, c);
        focus_on(&mut s, h, c);
        s.copy_text(b, "x");
        s.run();
        assert_eq!(s.text(c).as_deref(), Some("x"));
        let name = s.sent_to(c).into_iter().find_map(|m| match m {
            Message::ClipOffer { origin, .. } => Some(origin.name.clone()),
            _ => None,
        });
        let name = name.unwrap();
        assert!(name.len() <= MAX_NAME_BYTES && long.starts_with(&name));
    }

    // ---------------------------------------------------------------- 7

    #[test]
    fn same_version_from_two_origins_both_accepted_with_distinct_out_versions() {
        let (mut s, h, t) = star(3);
        let (b, c, d) = (t[0], t[1], t[2]);
        focus_on(&mut s, h, d);
        s.copy_text(b, "dari-b");
        s.run();
        s.copy_text(c, "dari-c");
        s.run();
        // Kedua asal memakai versi 1 miliknya.
        let versions: Vec<u64> = s
            .sent
            .iter()
            .filter_map(|x| match &x.msg.0 {
                Message::ClipAnnounce { version, .. } => Some(*version),
                _ => None,
            })
            .collect();
        assert_eq!(versions, [1, 1]);
        let out: Vec<u64> = offers_to(&s, d).iter().map(|o| o.0).collect();
        assert_eq!(out, [1, 2]);
        assert_eq!(offered_texts(&s, d), ["dari-b", "dari-c"]);
        assert_eq!(s.text(d).as_deref(), Some("dari-c"));
    }

    // ---------------------------------------------------------------- 8

    #[test]
    fn ordinary_peer_offer_needs_explicit_and_write_permission() {
        // Peer biasa (bukan pengendali): tawaran otomatis selalu ditolak; tawaran
        // eksplisit hanya diterima bila perangkat ini memberinya izin tulis.
        for (explicit, files, write) in [
            (false, false, true),
            (true, false, false),
            (true, true, false),
        ] {
            let mut s = Sim::new();
            let h = s.add("hub");
            let a = s.add("a");
            s.link_with(
                h,
                a,
                Perms {
                    clip_write: write,
                    ..full_perms()
                },
                full_perms(),
            );
            let offer_id = [9u8; 16];
            let payload = if files {
                ClipPayload::Files { offer: offer_id }
            } else {
                ClipPayload::Text("palsu".into())
            };
            s.events.push_back(Event::Msg {
                from: a,
                to: h,
                msg: Message::ClipOffer {
                    version: 1,
                    origin: Origin {
                        id: [77; 32],
                        name: "orang-lain".into(),
                    },
                    explicit,
                    payload,
                },
            });
            s.run();
            assert_eq!(s.text(h), None);
            assert_eq!(publishes(&s, h), 0);
            assert_eq!(s.count_sent(h, a, |m| is_result(m, false)), 1);
            if files {
                assert!(s.nodes[h]
                    .cancelled
                    .contains(&(Endpoint::Peer(s.id(a)), offer_id)));
            }
        }
    }

    // ---------------------------------------------------------------- mesh

    fn mesh(n: usize) -> (Sim, Vec<NodeId>) {
        let mut s = Sim::new();
        let nodes: Vec<NodeId> = (0..n).map(|i| s.add(&format!("m{i}"))).collect();
        for i in 0..n {
            for j in i + 1..n {
                s.link_mesh(nodes[i], nodes[j]);
            }
        }
        (s, nodes)
    }

    #[test]
    fn mesh_copy_reaches_every_peer_without_controller_or_focus() {
        let (mut s, m) = mesh(3);
        s.copy_text(m[1], "dari-b");
        s.run();
        for n in [m[0], m[2]] {
            assert_eq!(s.text(n).as_deref(), Some("dari-b"));
            assert_eq!(publishes(&s, n), 1);
        }
        // Penerima tidak mengumumkan ulang isi yang diterimanya.
        assert_eq!(s.count_all(is_announce), 2);
        assert_eq!(s.count_all(is_offer), 0);
        // Salinan berikutnya, dari perangkat lain, menang di semua perangkat.
        s.copy_text(m[2], "dari-c");
        s.run();
        for n in [m[0], m[1]] {
            assert_eq!(s.text(n).as_deref(), Some("dari-c"));
        }
    }

    #[test]
    fn mesh_respects_permissions_pause_and_sensitive_content() {
        let (mut s, m) = mesh(3);
        // m0 tidak mengizinkan m1 menulis clipboard-nya.
        s.set_perms(
            m[0],
            m[1],
            Perms {
                clip_write: false,
                ..full_perms()
            },
            full_perms(),
        );
        s.pause(m[2], true);
        s.copy_text(m[1], "x");
        s.run();
        assert_eq!(s.text(m[0]), None);
        assert_eq!(s.text(m[2]), None);
        assert_eq!(s.count_sent(m[1], m[0], is_announce), 0);
        assert!(!s.nodes[m[1]].statuses.contains(&ClipboardStatus::Failed));
    }

    #[test]
    fn mesh_files_are_not_pushed_but_explicit_send_works_from_any_device() {
        let (mut s, m) = mesh(2);
        let files = Perms {
            files_send: true,
            files_receive: true,
            ..full_perms()
        };
        s.set_perms(m[0], m[1], files, files);
        s.copy_files(m[1], vec!["/tmp/ws14-mesh".into()]);
        s.run();
        assert_eq!(s.count_all(is_announce), 0);
        assert_eq!(s.count_all(is_offer), 0);
        s.send_to(m[1], m[0]).unwrap();
        s.run();
        assert_eq!(s.count_sent(m[0], m[1], |x| is_result(x, true)), 1);

        s.copy_text(m[0], "teks");
        s.run();
        assert_eq!(s.text(m[1]).as_deref(), Some("teks"));
    }

    #[test]
    fn mesh_send_after_receiving_an_offer_does_not_send_stale_text() {
        let (mut s, m) = mesh(4);
        let (a, b, c, d) = (m[0], m[1], m[2], m[3]);
        let files = Perms {
            files_send: true,
            files_receive: true,
            ..full_perms()
        };
        s.set_perms(a, b, files, files);
        s.copy_text(d, "foo");
        s.run();
        assert_eq!(s.text(a).as_deref(), Some("foo"));
        // B mengirim berkas eksplisit ke A: clipboard A bukan lagi "foo".
        s.copy_files(b, vec!["/tmp/ws14-mesh".into()]);
        s.run();
        s.send_to(b, a).unwrap();
        s.run();
        assert_eq!(s.count_sent(a, b, |x| is_result(x, true)), 1);
        assert_eq!(s.send_to(a, c), Err(SendError::NothingToSend));
        assert_eq!(s.count_sent(a, c, is_offer), 0);
    }

    #[test]
    fn mesh_source_stays_idle_and_failed_fetch_is_retried() {
        let (mut s, m) = mesh(2);
        s.copy_text(m[0], "x");
        s.run();
        // Peer mesh menerapkan sendiri tanpa ClipResult: sumber tidak "Sending".
        assert!(!s.nodes[m[0]].statuses.contains(&ClipboardStatus::Sending));
        // Fetch yang tak terjawab boleh diulang pada pemicu berikutnya.
        s.copy_text(m[0], "y");
        s.step_where(|e| matches!(e, Event::Msg { msg, .. } if is_announce(msg)));
        s.drop_where(|e| matches!(e, Event::Msg { msg, .. } if is_fetch(msg)));
        s.run();
        s.advance(FETCH_TIMEOUT);
        s.tick(m[1]);
        s.focus(m[1], FocusView::Peer(s.id(m[0])));
        s.focus(m[1], FocusView::Local);
        s.run();
        assert_eq!(s.text(m[1]).as_deref(), Some("y"));
    }

    #[test]
    fn held_content_sent_explicitly_is_not_announced_or_served() {
        // T: target hub H (mesh) dan setara dengan B (mesh).
        let mut s = Sim::new();
        s.mesh = true;
        let (h, t, b) = (s.add("hub"), s.add("t"), s.add("b"));
        s.link(h, t);
        s.link_mesh(t, b);
        s.nodes[t].handle.external_set_text("tertahan");
        let meta = s.nodes[t].clip.peek().unwrap();
        let o = s.nodes[t].sync.record_local_change(meta, None, false);
        s.emit(t, o);
        s.send_to(t, b).unwrap();
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("tertahan"));
        assert_eq!(s.count_sent(t, h, |_| true), 0);
        let no_read = Perms {
            clip_read: false,
            ..full_perms()
        };
        s.set_perms(h, t, full_perms(), no_read);
        s.set_perms(h, t, full_perms(), full_perms());
        s.run();
        assert_eq!(s.count_sent(t, h, is_announce), 0);
        // Peer berizin baca yang menebak versinya tidak dilayani.
        let v = s.nodes[t].sync.local_version;
        let (hid, env) = (
            s.id(h),
            Env {
                now: s.now,
                token: s.nodes[t].clip.change_token(),
            },
        );
        let o = s.nodes[t]
            .sync
            .on_message(hid, &Message::ClipFetch { version: v }, env);
        assert!(o.is_empty());
    }

    #[test]
    fn held_content_sent_by_controller_does_not_follow_focus() {
        let mut s = Sim::new();
        s.mesh = true;
        let (h, b, c) = (s.add("hub"), s.add("b"), s.add("c"));
        s.link(h, b);
        s.link(h, c);
        s.nodes[h].handle.external_set_text("tertahan");
        let meta = s.nodes[h].clip.peek().unwrap();
        let o = s.nodes[h].sync.record_local_change(meta, None, false);
        s.emit(h, o);
        s.send_to(h, b).unwrap();
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("tertahan"));
        focus_on(&mut s, h, c);
        s.run();
        assert_eq!(s.count_sent(h, c, is_offer), 0);
        assert_eq!(s.text(c), None);
        s.copy_text(h, "baru");
        s.run();
        assert_eq!(s.text(c).as_deref(), Some("baru"));
    }

    #[test]
    fn no_controller_focus_change_sends_no_automatic_offer() {
        // Pointer bersama tanpa pengendali: fokus bisa pindah ke peer, tetapi tawaran
        // otomatis hanya milik pengendali.
        let (mut s, m) = mesh(2);
        s.copy_text(m[0], "x");
        s.run();
        s.focus(m[0], FocusView::Peer(s.id(m[1])));
        s.focus(m[1], FocusView::Peer(s.id(m[0])));
        s.run();
        assert_eq!(s.count_all(is_offer), 0);
        assert!(!s.nodes[m[0]].statuses.contains(&ClipboardStatus::Failed));
    }

    #[test]
    fn mesh_explicit_offer_after_announce_is_not_stale() {
        let (mut s, m) = mesh(2);
        s.copy_text(m[0], "satu");
        s.run();
        s.copy_text(m[0], "dua");
        s.run();
        // Kirim eksplisit memakai deret versi yang sama dengan pengumuman.
        s.send_to(m[0], m[1]).unwrap();
        s.run();
        assert_eq!(s.count_sent(m[1], m[0], |x| is_result(x, false)), 0);
        assert_eq!(s.count_sent(m[1], m[0], |x| is_result(x, true)), 1);
        assert_eq!(s.text(m[1]).as_deref(), Some("dua"));
    }

    #[test]
    fn mesh_hub_gets_target_copy_at_once_and_still_relays_on_focus() {
        let mut s = Sim::new();
        s.mesh = true;
        let h = s.add("hub");
        let b = s.add("b");
        let c = s.add("c");
        s.link(h, b);
        s.link(h, c);
        // Pointer hub sedang di B saat B menyalin: hub langsung menerimanya.
        focus_on(&mut s, h, b);
        s.copy_text(b, "dari-b");
        s.run();
        assert_eq!(s.text(h).as_deref(), Some("dari-b"));
        // B dan C tidak berpasangan: C menerimanya lewat hub saat fokus pindah.
        focus_on(&mut s, h, c);
        s.run();
        assert_eq!(s.text(c).as_deref(), Some("dari-b"));
        assert_eq!(publishes(&s, b), 0);
    }

    #[test]
    fn mesh_is_not_used_with_peers_that_do_not_advertise_it() {
        // Peer versi lama (tanpa CLIP_MESH): perilaku hub lama tetap berlaku.
        let mut s = Sim::new();
        let (x, y) = (s.add("x"), s.add("y"));
        s.link(x, y);
        s.copy_text(x, "lama");
        s.run();
        assert_eq!(s.text(y), None);
        assert_eq!(s.count_all(is_announce), 0);
        assert_eq!(s.send_to(y, x), Err(SendError::NotController));
    }

    // ---------------------------------------------------------------- 9, 10

    #[test]
    fn explicit_send_during_broadcast_reaches_only_that_peer() {
        let (mut s, h, t) = star(3);
        let (b, c, d) = (t[0], t[1], t[2]);
        let (bid, cid) = (s.id(b), s.id(c));
        s.focus(
            h,
            FocusView::Broadcast {
                members: vec![bid, cid],
            },
        );
        s.copy_text(h, "siaran");
        s.run();
        assert_eq!(s.sent.len(), 0);
        s.send_to(h, b).unwrap();
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("siaran"));
        let o = offers_to(&s, b);
        assert_eq!(o.len(), 1);
        assert!(o[0].1, "eksplisit");
        assert!(s.sent_to(c).is_empty());
        assert!(s.sent_to(d).is_empty());
        assert_eq!(s.text(c), None);
    }

    #[test]
    fn explicit_files_during_broadcast_only_that_peer() {
        let (mut s, h, t) = file_star(2);
        let (b, c) = (t[0], t[1]);
        let (bid, cid) = (s.id(b), s.id(c));
        s.focus(
            h,
            FocusView::Broadcast {
                members: vec![bid, cid],
            },
        );
        s.copy_files(h, vec!["/tmp/ws14-x".into()]);
        s.run();
        assert!(s.sent.is_empty());
        s.send_to(h, c).unwrap();
        s.run();
        assert_eq!(offers_to(&s, c).len(), 1);
        assert!(s.sent_to(b).is_empty());
        assert!(matches!(s.nodes[c].handle.content(), ClipContent::Files(_)));
    }

    #[test]
    fn announce_during_broadcast_is_not_offered_anywhere() {
        let (mut s, h, t) = star(2);
        let (b, c) = (t[0], t[1]);
        let (bid, cid) = (s.id(b), s.id(c));
        s.focus(
            h,
            FocusView::Broadcast {
                members: vec![bid, cid],
            },
        );
        s.copy_text(b, "siaran");
        s.run();
        assert_eq!(s.count_all(is_announce), 1);
        assert_eq!(s.count_all(is_fetch), 0);
        assert_eq!(s.count_all(is_offer), 0);
        assert_eq!(s.text(c), None);
        assert_eq!(s.text(h), None);
        // Siaran berakhir: fokus kembali ke C memicu tawaran biasa.
        focus_on(&mut s, h, c);
        s.run();
        assert_eq!(s.text(c).as_deref(), Some("siaran"));
    }

    // ---------------------------------------------------------------- 11

    #[test]
    fn target_without_focus_lease_accepts_explicit_only() {
        let (mut s, h, t) = star(1);
        let d = t[0];
        let did = s.id(d);
        s.focus(h, FocusView::Peer(did)); // tanpa lease di tujuan
        s.copy_text(h, "tanpa-lease");
        s.run();
        assert_eq!(s.text(d), None);
        assert_eq!(s.count_sent(d, h, |m| is_result(m, false)), 1);
        s.send_to(h, d).unwrap();
        s.run();
        assert_eq!(s.text(d).as_deref(), Some("tanpa-lease"));
        // Lease Broadcast juga bukan lease Focus.
        s.lease(d, Some((h, LeasePurpose::Broadcast { monitor: 0 })));
        s.copy_text(h, "lagi");
        s.run();
        assert_eq!(s.text(d).as_deref(), Some("tanpa-lease"));
    }

    // ---------------------------------------------------------------- 12

    #[test]
    fn hub_restart_accepts_first_version_of_new_session() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_text(a, "satu");
        s.copy_text(a, "dua");
        s.run();
        assert_eq!(offers_to(&s, b).last().unwrap().0, 1);
        s.restart(h);
        focus_on(&mut s, h, b);
        s.copy_text(a, "setelah-restart");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("setelah-restart"));
        let offers = offers_to(&s, b);
        // versi keluar hub mulai lagi dari 1 pada sesi baru dan tetap diterima
        assert_eq!(offers.last().unwrap().0, 1);
        assert_eq!(s.nodes[b].handle.writes().len(), 2);
    }

    #[test]
    fn late_clip_data_of_old_session_is_ignored() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_text(a, "lama");
        // announce -> ClipFetch -> baca lokal -> ClipData tertahan di jaringan
        assert!(s.step() && s.step() && s.step());
        assert!(s.events.iter().any(|e| matches!(
            e,
            Event::Msg {
                msg: Message::ClipData { .. },
                ..
            }
        )));
        s.relink(h, a);
        focus_on(&mut s, h, b);
        s.run();
        assert_eq!(s.text(b), None, "isi sesi lama tidak boleh diteruskan");
        assert_eq!(offers_to(&s, b).len(), 0);
    }

    #[test]
    fn late_files_ready_of_old_session_is_ignored() {
        let (mut s, h, t) = file_star(1);
        let b = t[0];
        s.hold_files = true;
        focus_on(&mut s, h, b);
        s.copy_files(h, vec!["/tmp/ws14-f".into()]);
        s.run();
        let (hid, offer) = match offers_to(&s, b).as_slice() {
            [(_, _, ClipPayload::Files { offer }, origin)] => (s.id(h), (*offer, *origin).0),
            other => panic!("{other:?}"),
        };
        assert!(s.nodes[b].sync.expects_files(hid, offer));
        s.relink(h, b);
        assert!(!s.nodes[b].sync.expects_files(hid, offer));
        let env = Env {
            now: s.now,
            token: s.nodes[b].clip.change_token(),
        };
        assert!(s.nodes[b].sync.files_ready(hid, offer, env).is_empty());
        assert!(s.nodes[b].cancelled.iter().any(|(_, o)| *o == offer));
        assert_eq!(publishes(&s, b), 0);
    }

    #[test]
    fn late_publish_result_of_old_session_is_ignored() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "tertunda");
        run_until_publish(&mut s);
        s.relink(h, b);
        let results_before = s.count_sent(b, h, |m| matches!(m, Message::ClipResult { .. }));
        let statuses_before = s.nodes[b].statuses.len();
        s.run();
        // Penulisan OS sudah terjadi, tetapi tidak ada ClipResult/Status untuk sesi lama.
        assert_eq!(
            s.count_sent(b, h, |m| matches!(m, Message::ClipResult { .. })),
            results_before
        );
        assert_eq!(s.nodes[b].statuses.len(), statuses_before);
    }

    // ---------------------------------------------------------------- 13

    #[test]
    fn sensitive_content_is_not_announced() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.nodes[a].handle.external_set_text("kata-sandi");
        s.nodes[a].handle.set_sensitive(true);
        s.notify(a);
        s.run();
        assert!(s.sent.is_empty());
        assert_eq!(s.text(b), None);
        // Hub: salinan sensitif membatalkan isi lama (bukan lagi isi clipboard).
        s.copy_text(a, "biasa");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("biasa"));
        s.nodes[h].handle.external_set_text("rahasia-hub");
        s.nodes[h].handle.set_sensitive(true);
        s.notify(h);
        focus_on(&mut s, h, a);
        s.run();
        assert_eq!(offers_to(&s, a).len(), 0);
    }

    // ---------------------------------------------------------------- 15

    #[test]
    fn per_pair_permissions_are_enforced_on_both_legs() {
        // kaki sumber -> hub: hub tidak mengizinkan A menulis
        let mut s = Sim::new();
        let h = s.add("hub");
        let a = s.add("a");
        let b = s.add("b");
        let mut deny_write = full_perms();
        deny_write.clip_write = false;
        s.link_with(h, a, deny_write, full_perms());
        s.link(h, b);
        focus_on(&mut s, h, b);
        s.copy_text(a, "x");
        s.run();
        assert_eq!(s.count_all(is_fetch), 0);
        assert_eq!(s.text(b), None);

        // sumber tidak mengizinkan hub membaca: tidak diumumkan
        let mut s = Sim::new();
        let h = s.add("hub");
        let a = s.add("a");
        let b = s.add("b");
        let mut deny_read = full_perms();
        deny_read.clip_read = false;
        s.link_with(h, a, full_perms(), deny_read);
        s.link(h, b);
        focus_on(&mut s, h, b);
        s.copy_text(a, "x");
        s.run();
        assert_eq!(s.count_all(is_announce), 0);

        // kaki hub -> tujuan: hub tidak mengizinkan B membaca, atau B tidak mengizinkan hub menulis
        for (hub_mine, tgt_mine) in [
            (
                Perms {
                    clip_read: false,
                    ..full_perms()
                },
                full_perms(),
            ),
            (
                full_perms(),
                Perms {
                    clip_write: false,
                    ..full_perms()
                },
            ),
        ] {
            let mut s = Sim::new();
            let h = s.add("hub");
            let a = s.add("a");
            let b = s.add("b");
            s.link(h, a);
            s.link_with(h, b, hub_mine, tgt_mine);
            focus_on(&mut s, h, b);
            s.copy_text(a, "x");
            s.run();
            assert_eq!(s.count_all(is_offer), 0);
            assert_eq!(s.text(b), None);
            assert_eq!(s.send_to(h, b), Err(SendError::Permission));
        }
    }

    #[test]
    fn target_denies_when_its_own_write_permission_is_off() {
        // Hub mengira diizinkan, tujuan menegakkan izin lokalnya sendiri.
        let mut s = Sim::new();
        let h = s.add("hub");
        let b = s.add("b");
        s.link_with(h, b, full_perms(), full_perms());
        focus_on(&mut s, h, b);
        // izin lokal B dicabut tetapi informasi hub belum diperbarui
        let hid = s.id(h);
        let env = Env {
            now: s.now,
            token: 1,
        };
        let o = s.nodes[b].sync.peer_updated(
            hid,
            Perms {
                clip_write: false,
                ..full_perms()
            },
            full_perms(),
            env,
        );
        s.emit(b, o);
        s.copy_text(h, "x");
        s.run();
        assert_eq!(s.text(b), None);
        assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
    }

    #[test]
    fn pause_blocks_every_stage() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.pause(a, true);
        s.copy_text(a, "x");
        s.run();
        assert!(s.sent.is_empty());
        s.pause(a, false);
        s.pause(h, true);
        s.copy_text(a, "y");
        s.run();
        assert_eq!(s.count_all(is_fetch), 0);
        assert_eq!(s.send_to(h, b), Err(SendError::Paused));
        s.pause(h, false);
        s.pause(b, true);
        s.copy_text(h, "z");
        s.run();
        assert_eq!(s.text(b), None);
        s.pause(b, false);
        s.copy_text(h, "ok");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("ok"));
    }

    #[test]
    fn revoking_permission_releases_only_owned_token() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "milik-tetituts");
        s.run();
        assert_eq!(s.text(b).as_deref(), Some("milik-tetituts"));
        let token = s.nodes[b].handle.token();
        s.set_perms(
            h,
            b,
            full_perms(),
            Perms {
                clip_write: false,
                ..full_perms()
            },
        );
        s.run();
        assert_eq!(s.nodes[b].released, [token]);
        assert_eq!(s.text(b), None);

        // Pengguna menyalin sendiri sebelum pencabutan: isinya tidak dihapus.
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "milik-tetituts");
        s.run();
        s.copy_text(b, "milik-pengguna");
        s.set_perms(
            h,
            b,
            full_perms(),
            Perms {
                clip_write: false,
                ..full_perms()
            },
        );
        s.run();
        assert!(s.nodes[b].released.is_empty());
        assert_eq!(s.text(b).as_deref(), Some("milik-pengguna"));
    }

    fn peer_info_for_hub(s: &Sim, h: NodeId, session: u64, clip_write: bool) -> PeerInfo {
        PeerInfo {
            name: s.nodes[h].name.clone(),
            role: Role::Controller,
            session,
            mine: Perms {
                clip_write,
                ..full_perms()
            },
            theirs: full_perms(),
            caps: ClipSync::hello_caps(s.nodes[h].caps),
        }
    }

    fn env_of(s: &Sim, n: NodeId) -> Env {
        Env {
            now: s.now,
            token: s.nodes[n].clip.change_token(),
        }
    }

    #[test]
    fn perm_revoked_while_disconnected_releases_on_reconnect() {
        for user_copied in [false, true] {
            let (mut s, h, t) = star(1);
            let b = t[0];
            focus_on(&mut s, h, b);
            s.copy_text(h, "milik-tetituts");
            s.run();
            let token = s.nodes[b].handle.token();
            let hid = s.id(h);
            let env = env_of(&s, b);
            let o = s.nodes[b].sync.peer_down(hid, env);
            s.emit(b, o);
            if user_copied {
                s.copy_text(b, "milik-pengguna");
                s.run();
            }
            // Pencabutan tidak sampai saat terputus; peer_up membawa izin terbaru.
            let info = peer_info_for_hub(&s, h, 999, false);
            let env = env_of(&s, b);
            let o = s.nodes[b].sync.peer_up(hid, info, env);
            s.emit(b, o);
            s.run();
            if user_copied {
                assert!(s.nodes[b].released.is_empty());
                assert_eq!(s.text(b).as_deref(), Some("milik-pengguna"));
            } else {
                assert_eq!(s.nodes[b].released, [token]);
                assert_eq!(s.text(b), None);
            }
        }
    }

    #[test]
    fn perm_revoked_for_disconnected_peer_releases_immediately() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "milik-tetituts");
        s.run();
        let token = s.nodes[b].handle.token();
        let hid = s.id(h);
        let env = env_of(&s, b);
        let o = s.nodes[b].sync.peer_down(hid, env);
        s.emit(b, o);
        let mine = Perms {
            clip_write: false,
            ..full_perms()
        };
        let env = env_of(&s, b);
        let o = s.nodes[b].sync.peer_updated(hid, mine, full_perms(), env);
        s.emit(b, o);
        s.run();
        assert_eq!(s.nodes[b].released, [token]);
        assert_eq!(s.text(b), None);
    }

    #[test]
    fn perm_revoked_during_inflight_write_releases_and_reports_not_applied() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "x-inflight");
        run_until_publish(&mut s);
        s.set_perms(
            h,
            b,
            full_perms(),
            Perms {
                clip_write: false,
                ..full_perms()
            },
        );
        s.run();
        assert_eq!(s.text(b), None);
        assert_eq!(s.nodes[b].released.len(), 1);
        assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 0);
        assert_eq!(s.count_sent(b, h, |m| is_result(m, false)), 1);
        assert!(!s.nodes[b].statuses.contains(&ClipboardStatus::Applied));
    }

    #[test]
    fn pause_during_inflight_write_releases_written_content() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "x-pause");
        run_until_publish(&mut s);
        s.pause(b, true);
        s.run();
        assert_eq!(s.text(b), None);
        assert_eq!(s.nodes[b].released.len(), 1);
        assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 0);
        s.pause(b, false);
        s.run();
        assert_eq!(s.text(b), None);
    }

    #[test]
    fn revoking_trust_releases_owned_token_and_ignores_peer() {
        let (mut s, h, t) = star(1);
        let b = t[0];
        focus_on(&mut s, h, b);
        s.copy_text(h, "isi");
        s.run();
        let token = s.nodes[b].handle.token();
        s.revoke(b, h);
        s.run();
        assert_eq!(s.nodes[b].released, [token]);
        assert_eq!(s.text(b), None);
        // Pesan dari peer yang dicabut diabaikan.
        let before = s.nodes[b].outputs.len();
        s.events.push_back(Event::Msg {
            from: h,
            to: b,
            msg: Message::ClipOffer {
                version: 9,
                origin: Origin {
                    id: s.id(h),
                    name: "hub".into(),
                },
                explicit: true,
                payload: ClipPayload::Text("x".into()),
            },
        });
        s.run();
        assert_eq!(s.nodes[b].outputs.len(), before);
    }

    #[test]
    fn revoking_source_peer_drops_its_latest() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        s.copy_text(a, "x");
        s.run();
        s.revoke(h, a);
        focus_on(&mut s, h, b);
        s.run();
        assert_eq!(s.text(b), None);
    }

    #[test]
    fn send_to_error_cases() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        let z = s.add("z");
        assert_eq!(s.send_to(a, h), Err(SendError::NotController));
        assert_eq!(s.send_to(h, z), Err(SendError::UnknownPeer));
        assert_eq!(s.send_to(h, b), Err(SendError::NothingToSend));
        s.copy_text(a, "x");
        s.run();
        assert_eq!(s.send_to(h, a), Err(SendError::NothingToSend));
        assert!(s.send_to(h, b).is_ok());
        // Unsupported: tujuan tanpa dukungan berkas.
        let mut s = Sim::new();
        let h = s.add("hub");
        let d = s.add_with_caps(
            "d",
            ClipCaps {
                text: true,
                files: false,
            },
        );
        s.link(h, d);
        s.copy_files(h, vec!["/tmp/ws14-u".into()]);
        assert_eq!(s.send_to(h, d), Err(SendError::Unsupported));
    }

    // ---------------------------------------------------------------- lain-lain

    #[test]
    fn hub_local_focus_applies_peer_copy_and_other_flows() {
        let (mut s, h, t) = star(1);
        let a = t[0];
        // fokus Local (bawaan): salinan A diterapkan di hub
        s.copy_text(a, "ke-hub");
        s.run();
        assert_eq!(s.text(h).as_deref(), Some("ke-hub"));
        // fokus ke A: salinan hub (bukan gema) ditawarkan ke A
        focus_on(&mut s, h, a);
        s.copy_text(h, "dari-hub");
        s.run();
        assert_eq!(s.text(a).as_deref(), Some("dari-hub"));
    }

    #[test]
    fn files_flow_peer_to_peer_and_to_hub() {
        let (mut s, h, t) = file_star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_files(a, vec!["/tmp/ws14-1".into(), "/tmp/ws14-2".into()]);
        s.run();
        assert!(matches!(s.nodes[b].handle.content(), ClipContent::Files(_)));
        assert_eq!(s.count_sent(b, h, |m| is_result(m, true)), 1);
        // ke hub (fokus Local)
        s.focus(h, FocusView::Local);
        s.run();
        assert!(matches!(s.nodes[h].handle.content(), ClipContent::Files(_)));
    }

    #[test]
    fn focus_away_cancels_unfinished_nonexplicit_file_offer() {
        let (mut s, h, t) = file_star(2);
        let (b, c) = (t[0], t[1]);
        s.hold_files = true;
        focus_on(&mut s, h, b);
        s.copy_files(h, vec!["/tmp/ws14-z".into()]);
        s.run();
        let offer = match offers_to(&s, b).as_slice() {
            [(_, _, ClipPayload::Files { offer }, _)] => *offer,
            other => panic!("{other:?}"),
        };
        focus_on(&mut s, h, c);
        assert!(s.nodes[h]
            .cancelled
            .contains(&(Endpoint::Peer(s.id(b)), offer)));
        // B melepas lease sehingga staging dibuang dan sumber diberi tahu.
        s.lease(b, None);
        assert!(!s.nodes[b].sync.expects_files(s.id(h), offer));
    }

    #[test]
    fn fetch_timeout_reports_failure() {
        let (mut s, h, t) = star(2);
        let (a, b) = (t[0], t[1]);
        focus_on(&mut s, h, b);
        s.copy_text(a, "x");
        assert!(s.step()); // announce diterima, ClipFetch dikirim
        s.drop_where(|e| {
            matches!(
                e,
                Event::Msg {
                    msg: Message::ClipFetch { .. },
                    ..
                }
            )
        });
        s.tick(h);
        assert!(!s.nodes[h].statuses.contains(&ClipboardStatus::Failed));
        s.advance(FETCH_TIMEOUT);
        s.tick(h);
        assert!(s.nodes[h].statuses.contains(&ClipboardStatus::Failed));
        s.run();
        assert_eq!(s.text(b), None);
    }

    #[test]
    fn busy_clipboard_retries_on_tick_then_fails() {
        let a = [1u8; 32];
        let mut c = ClipSync::new(
            [9; 32],
            "me".into(),
            ClipCaps {
                text: true,
                files: true,
            },
        );
        let env = Env {
            now: Instant::now(),
            token: 5,
        };
        c.peer_up(
            a,
            PeerInfo {
                name: "hub".into(),
                role: Role::Controller,
                session: 1,
                mine: full_perms(),
                theirs: full_perms(),
                caps: ClipSync::hello_caps(ClipCaps {
                    text: true,
                    files: true,
                }),
            },
            env,
        );
        c.on_target_lease_changed(Some((a, FOCUS)), env);
        let offer = Message::ClipOffer {
            version: 1,
            origin: Origin {
                id: a,
                name: "hub".into(),
            },
            explicit: false,
            payload: ClipPayload::Text("teks".into()),
        };
        let p = match c.on_message(a, &offer, env).as_slice() {
            [Output::Publish(p)] => p.clone(),
            other => panic!("{other:?}"),
        };
        assert!(c
            .publish_result(p.prepared, Err(PublishFailure::Busy), env)
            .is_empty());
        let again = c.tick(env);
        assert_eq!(again.len(), 1);
        assert!(matches!(&again[0], Output::Publish(q) if q.prepared == p.prepared));
        for _ in 0..(MAX_BUSY_RETRIES - 2) {
            c.publish_result(p.prepared, Err(PublishFailure::Busy), env);
            assert_eq!(c.tick(env).len(), 1);
        }
        let last = c.publish_result(p.prepared, Err(PublishFailure::Busy), env);
        assert!(last.contains(&Output::Status(ClipboardStatus::Failed)));
        assert!(last.iter().any(|o| matches!(
            o,
            Output::Send(_, Message::ClipResult { applied: false, .. })
        )));
        assert!(c.tick(env).is_empty());
    }

    #[test]
    fn busy_retry_stops_when_user_copied_meanwhile() {
        let a = [1u8; 32];
        let mut c = ClipSync::new(
            [9; 32],
            "me".into(),
            ClipCaps {
                text: true,
                files: true,
            },
        );
        let env = Env {
            now: Instant::now(),
            token: 5,
        };
        c.peer_up(
            a,
            PeerInfo {
                name: "hub".into(),
                role: Role::Controller,
                session: 1,
                mine: full_perms(),
                theirs: full_perms(),
                caps: Caps::CLIP_TEXT,
            },
            env,
        );
        c.on_target_lease_changed(Some((a, FOCUS)), env);
        let offer = Message::ClipOffer {
            version: 1,
            origin: Origin {
                id: a,
                name: "hub".into(),
            },
            explicit: false,
            payload: ClipPayload::Text("teks".into()),
        };
        let p = match c.on_message(a, &offer, env).as_slice() {
            [Output::Publish(p)] => p.clone(),
            other => panic!("{other:?}"),
        };
        c.publish_result(p.prepared, Err(PublishFailure::Busy), env);
        let meta = ClipMeta {
            token: 6,
            kind: Some(ClipKind::Text { bytes: 1 }),
            sensitive: false,
            ours: false,
        };
        c.on_local_change(meta, Env { token: 6, ..env });
        let out = c.tick(env);
        assert!(!out.iter().any(|o| matches!(o, Output::Publish(_))));
        assert!(out.contains(&Output::Status(ClipboardStatus::Failed)));
    }

    #[test]
    fn hello_caps_and_prime() {
        assert_eq!(
            ClipSync::hello_caps(ClipCaps {
                text: true,
                files: false
            }),
            Caps::CLIP_TEXT
        );
        assert_eq!(
            ClipSync::hello_caps(ClipCaps {
                text: false,
                files: true
            }),
            Caps::CLIP_FILES
        );
        assert_eq!(ClipSync::hello_caps(ClipCaps::default()), Caps::empty());
        let (mut s, h, t) = star(1);
        let a = t[0];
        focus_on(&mut s, h, a);
        // prime: isi awal tidak diumumkan; token sama diabaikan
        s.nodes[h].handle.external_set_text("awal");
        let meta = s.nodes[h].clip.peek().unwrap();
        s.nodes[h].sync.prime(meta);
        s.notify(h);
        s.run();
        assert!(s.sent.is_empty());
    }

    #[cfg(feature = "net")]
    #[test]
    fn status_converts_to_engine_status() {
        use crate::engine::api::ClipboardStatus as A;
        assert_eq!(A::from(ClipboardStatus::TooLarge), A::TooLarge);
        assert_eq!(A::from(ClipboardStatus::Idle), A::Idle);
    }

    // ---------------------------------------------------------------- 16

    #[test]
    fn secret_text_never_appears_in_debug_output() {
        const SECRET: &str = "RAHASIA-ws14-7f3a9c1e";
        let raw = Message::ClipData {
            version: 1,
            text: SECRET.into(),
        };
        assert!(
            format!("{raw:?}").contains(SECRET),
            "kontrol: Debug mentah memuat teks"
        );

        let mut s = Sim::new();
        let h = s.add("hub");
        let a = s.add("a");
        let b = s.add("b");
        let c = s.add("c");
        s.link(h, a);
        s.link(h, b);
        s.link(h, c);
        // peer -> hub -> peer (otomatis), hub lokal, eksplisit, ditolak, dipalsukan, dijeda
        focus_on(&mut s, h, b);
        s.copy_text(a, SECRET);
        s.run();
        assert_eq!(s.text(b).as_deref(), Some(SECRET));
        s.copy_text(h, SECRET);
        s.run();
        s.send_to(h, c).unwrap();
        s.run();
        s.events.push_back(Event::Msg {
            from: a,
            to: h,
            msg: Message::ClipOffer {
                version: 1,
                origin: Origin {
                    id: [5; 32],
                    name: "palsu".into(),
                },
                explicit: true,
                payload: ClipPayload::Text(SECRET.into()),
            },
        });
        s.run();
        s.focus(h, FocusView::Local);
        s.copy_text(a, SECRET);
        s.pause(h, true);
        s.copy_text(a, SECRET);
        let _ = s.send_to(h, c);
        s.run();
        s.revoke(h, a);
        // Publikasi, Offer, Payload, galat
        let pubn = s.nodes[b]
            .outputs
            .iter()
            .find_map(|o| match o {
                Output::Publish(p) => Some(p.clone()),
                _ => None,
            })
            .unwrap();
        let mut dump = s.debug_dump();
        dump.push(format!("{pubn:?}"));
        dump.push(format!("{:?}", CPayload::Text(SECRET.into())));
        dump.push(format!(
            "{:?}",
            Offer {
                source: [1; 32],
                session: 1,
                version: 1,
                explicit: false,
                payload: CPayload::Text(SECRET.into())
            }
        ));
        for e in [
            SendError::NotController,
            SendError::UnknownPeer,
            SendError::NothingToSend,
            SendError::Permission,
            SendError::Paused,
            SendError::Unsupported,
        ] {
            dump.push(format!("{e:?}"));
        }
        for r in [
            Reject::Untrusted,
            Reject::NoFocus,
            Reject::Permission,
            Reject::Paused,
            Reject::TooLarge,
            Reject::Stale,
            Reject::Session,
            Reject::Exhausted,
        ] {
            dump.push(format!("{r:?}"));
        }
        for f in [
            PublishFailure::Changed,
            PublishFailure::Busy,
            PublishFailure::Failed,
        ] {
            dump.push(format!("{f:?}"));
        }
        assert!(dump.len() > 30);
        for line in &dump {
            assert!(!line.contains(SECRET), "bocor: {line}");
        }
        // Teks yang SAMA tidak hanya disensor: ukuran tetap terlihat.
        assert!(dump.iter().any(|l| l.contains("bytes")));
    }

    // ---- Perbaikan 2: penarikan tulisan, langsung pada ClipSync

    const HUB_ID: DeviceId = [1; 32];

    fn wd_perms(w: bool) -> Perms {
        Perms {
            clip_read: true,
            clip_write: w,
            ..Perms::default()
        }
    }

    fn wd_info() -> PeerInfo {
        PeerInfo {
            name: "hub".into(),
            role: Role::Controller,
            session: 1,
            mine: wd_perms(true),
            theirs: wd_perms(true),
            caps: ClipSync::hello_caps(ClipCaps {
                text: true,
                files: true,
            }),
        }
    }

    /// Tujuan dengan lease Focus dari hub yang baru menerima ClipOffer: satu Publish.
    fn wd_setup() -> (ClipSync, Env, Publication) {
        let mut c = ClipSync::new(
            [9; 32],
            "me".into(),
            ClipCaps {
                text: true,
                files: true,
            },
        );
        let env = Env {
            now: Instant::now(),
            token: 5,
        };
        c.peer_up(HUB_ID, wd_info(), env);
        c.on_target_lease_changed(Some((HUB_ID, LeasePurpose::Focus)), env);
        let offer = Message::ClipOffer {
            version: 1,
            origin: Origin {
                id: HUB_ID,
                name: "hub".into(),
            },
            explicit: false,
            payload: ClipPayload::Text("teks".into()),
        };
        let p = match c.on_message(HUB_ID, &offer, env).as_slice() {
            [Output::Publish(p)] => p.clone(),
            other => panic!("{other:?}"),
        };
        (c, env, p)
    }

    fn wd_result(o: &[Output], applied: bool) -> bool {
        o.iter().any(|o| {
            matches!(o, Output::Send(to, Message::ClipResult { applied: a, .. })
                if *to == HUB_ID && *a == applied)
        })
    }

    /// Hasil `Ok` dari tulisan yang ditarik: dilepas, tidak diterapkan.
    fn assert_withdrawn_ok(c: &mut ClipSync, p: &Publication, env: Env) {
        let o = c.publish_result(p.prepared, Ok(42), env);
        assert!(o.contains(&Output::Release { token: 42 }), "{o:?}");
        assert!(!o.contains(&Output::Status(ClipboardStatus::Applied)));
        assert!(wd_result(&o, false) && !wd_result(&o, true), "{o:?}");
        assert_eq!(c.clip.owned_token(), None);
        assert!(c.inflight.is_empty());
    }

    #[test]
    fn busy_retry_pending_then_pause_fails_without_orphan_inflight() {
        let (mut c, env, p) = wd_setup();
        assert!(c
            .publish_result(p.prepared, Err(PublishFailure::Busy), env)
            .is_empty());
        let o = c.set_paused(true, env);
        assert!(c.inflight.is_empty(), "entri inflight yatim");
        assert!(wd_result(&o, false), "{o:?}");
        assert!(o.contains(&Output::Status(ClipboardStatus::Failed)));
        let mut rest = c.tick(env);
        rest.extend(c.set_paused(false, env));
        rest.extend(c.tick(env));
        assert!(!rest.iter().any(|o| matches!(o, Output::Publish(_))));
        assert!(c.inflight.is_empty());
    }

    #[test]
    fn pause_then_unpause_before_result_still_releases() {
        let (mut c, env, p) = wd_setup();
        c.set_paused(true, env);
        c.set_paused(false, env);
        assert_withdrawn_ok(&mut c, &p, env);
    }

    #[test]
    fn revoke_then_reconnect_before_result_releases() {
        let (mut c, env, p) = wd_setup();
        c.revoke(HUB_ID, env);
        c.peer_up(HUB_ID, wd_info(), env);
        assert_withdrawn_ok(&mut c, &p, env);
    }

    #[test]
    fn write_permission_off_then_on_before_result_releases() {
        let (mut c, env, p) = wd_setup();
        c.peer_updated(HUB_ID, wd_perms(false), wd_perms(true), env);
        c.peer_updated(HUB_ID, wd_perms(true), wd_perms(true), env);
        assert_withdrawn_ok(&mut c, &p, env);
    }

    // ---- Perbaikan 3: ClipResult/Status hanya ke sesi yang sama dan peer yang masih dipercaya

    fn n_send(o: &[Output]) -> usize {
        o.iter().filter(|o| matches!(o, Output::Send(..))).count()
    }

    fn n_publish(o: &[Output]) -> usize {
        o.iter().filter(|o| matches!(o, Output::Publish(_))).count()
    }

    #[test]
    fn busy_retry_of_old_session_not_failed_into_new_session() {
        let (mut c, env, p) = wd_setup();
        assert!(c
            .publish_result(p.prepared, Err(PublishFailure::Busy), env)
            .is_empty());
        c.peer_down(HUB_ID, env);
        c.peer_up(
            HUB_ID,
            PeerInfo {
                session: 2,
                ..wd_info()
            },
            env,
        );
        let o = c.tick(env);
        assert_eq!(n_send(&o), 0, "ClipResult sesi lama ke sesi baru: {o:?}");
        assert!(!o.contains(&Output::Status(ClipboardStatus::Failed)));
        assert_eq!(n_publish(&o), 0);
        assert!(c.inflight.is_empty());
    }

    #[test]
    fn write_permission_off_while_disconnected_then_reconnect_releases() {
        let (mut c, env, p) = wd_setup();
        c.peer_down(HUB_ID, env);
        c.peer_updated(HUB_ID, wd_perms(false), wd_perms(true), env);
        c.peer_up(
            HUB_ID,
            PeerInfo {
                session: 2,
                ..wd_info()
            },
            env,
        );
        let o = c.publish_result(p.prepared, Ok(42), env);
        assert!(o.contains(&Output::Release { token: 42 }), "{o:?}");
        assert!(!o.contains(&Output::Status(ClipboardStatus::Applied)));
        assert_eq!(c.clip.owned_token(), None);
    }

    #[test]
    fn busy_then_revoke_drops_silently() {
        let (mut c, env, p) = wd_setup();
        assert!(c
            .publish_result(p.prepared, Err(PublishFailure::Busy), env)
            .is_empty());
        let mut all = c.revoke(HUB_ID, env);
        assert!(c.inflight.is_empty());
        all.extend(c.peer_up(HUB_ID, wd_info(), env));
        all.extend(c.tick(env));
        assert_eq!(n_send(&all), 0, "{all:?}");
        assert_eq!(n_publish(&all), 0, "{all:?}");
    }

    #[test]
    fn busy_peer_down_then_pause_drops_silently() {
        let (mut c, env, p) = wd_setup();
        assert!(c
            .publish_result(p.prepared, Err(PublishFailure::Busy), env)
            .is_empty());
        let mut all = c.peer_down(HUB_ID, env);
        all.extend(c.set_paused(true, env));
        assert!(c.inflight.is_empty());
        assert_eq!(n_send(&all), 0, "{all:?}");
    }

    #[test]
    fn revoke_or_permission_off_of_other_peer_keeps_write() {
        const OTHER: DeviceId = [2; 32];
        let (mut c, env, p) = wd_setup();
        let other = PeerInfo {
            name: "lain".into(),
            ..wd_info()
        };
        c.peer_up(OTHER, other, env);
        c.peer_updated(OTHER, wd_perms(false), wd_perms(true), env);
        c.revoke(OTHER, env);
        let o = c.publish_result(p.prepared, Ok(42), env);
        assert!(
            o.contains(&Output::Status(ClipboardStatus::Applied)),
            "{o:?}"
        );
        assert!(wd_result(&o, true), "{o:?}");
        assert!(!o.iter().any(|o| matches!(o, Output::Release { .. })));
        assert_eq!(c.clip.owned_token(), Some(42));
    }

    #[test]
    fn new_session_without_peer_down_drops_staged_files_silently() {
        let (mut c, env, _) = wd_setup();
        let perms = Perms {
            files_send: true,
            files_receive: true,
            ..wd_perms(true)
        };
        c.peer_updated(HUB_ID, perms, perms, env);
        let offer = Message::ClipOffer {
            version: 2,
            origin: Origin {
                id: HUB_ID,
                name: "hub".into(),
            },
            explicit: false,
            payload: ClipPayload::Files { offer: [7; 16] },
        };
        c.on_message(HUB_ID, &offer, env);
        assert!(c.expects_files(HUB_ID, [7; 16]));
        let o = c.peer_up(
            HUB_ID,
            PeerInfo {
                session: 2,
                ..wd_info()
            },
            env,
        );
        assert!(!c.expects_files(HUB_ID, [7; 16]));
        assert_eq!(n_send(&o), 0, "ClipResult sesi lama ke sesi baru: {o:?}");
        assert!(o.iter().any(|o| matches!(o, Output::CancelFiles { .. })));
    }

    fn s2() -> PeerInfo {
        PeerInfo {
            session: 2,
            ..wd_info()
        }
    }

    /// Tulisan berjalan ditarik, sesi baru tanpa peer_down, lalu Ok: dilepas tanpa ClipResult.
    #[test]
    fn withdrawn_then_new_session_ok_released_silently() {
        let (mut c, env, p) = wd_setup();
        c.set_paused(true, env);
        c.set_paused(false, env);
        c.peer_up(HUB_ID, s2(), env);
        let o = c.publish_result(p.prepared, Ok(42), env);
        assert_eq!(o, vec![Output::Release { token: 42 }], "{o:?}");
        assert_eq!(c.clip.owned_token(), None);
    }

    /// Izin tulis mati hanya terlihat lewat peer_up, lalu hidup lagi sebelum Ok: tetap dilepas.
    #[test]
    fn perm_off_seen_only_at_peer_up_withdraws_inflight() {
        let (mut c, env, p) = wd_setup();
        c.peer_down(HUB_ID, env);
        let off = PeerInfo {
            mine: wd_perms(false),
            ..s2()
        };
        c.peer_up(HUB_ID, off, env);
        c.peer_updated(HUB_ID, wd_perms(true), wd_perms(true), env);
        let o = c.publish_result(p.prepared, Ok(42), env);
        assert!(o.contains(&Output::Release { token: 42 }), "{o:?}");
    }
}
