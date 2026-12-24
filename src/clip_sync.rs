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
//! A new session or grant can share existing content only via an explicit send.
//! Concurrent direct mesh copies use the device order to break a crossed fetch.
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
//! Engine menyegarkan `ClipCaps` lokal dan menyambung ulang peer saat kemampuan
//! backend berubah. Nomor versi salinan tetap berlanjut saat sesi berganti.

mod files;
mod policy;
#[cfg(feature = "net")]
mod progress;
mod publication;

use policy::{kind_matches, local_kind_ok, missing_permission};
#[cfg(feature = "net")]
use progress::FileClock;
#[cfg(feature = "net")]
pub(crate) use progress::FileProgress;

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
/// Maximum idle time for a text fetch or local clipboard read.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Bound even a continually trickling reply, allowing a full MiB at 2 KiB/s.
const MAX_FETCH_DURATION: Duration = Duration::from_secs(10 * 60);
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
    /// The requested text did not arrive. The local clipboard was left intact.
    TimedOut,
}

#[cfg(feature = "net")]
impl From<ClipboardStatus> for crate::engine::api::ClipboardStatus {
    fn from(s: ClipboardStatus) -> Self {
        use crate::engine::api::ClipboardStatus as A;
        match s {
            ClipboardStatus::Idle => A::Idle,
            ClipboardStatus::Sending => A::Sending,
            ClipboardStatus::Unconfirmed => A::Unconfirmed,
            ClipboardStatus::TimedOut => A::TimedOut,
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
    /// Local text already announced to this peer in this session.
    text_announcement: Option<TextAnnouncement>,
    /// Existing copies require an explicit send when a connection opens or
    /// a sharing direction becomes available. File grants are independent of text.
    text_at_grant: ExistingCopy,
    files_at_grant: ExistingCopy,
}

impl PeerState {
    fn at_grant(&self, kind: ClipKind) -> ExistingCopy {
        match kind {
            ClipKind::Files { .. } => self.files_at_grant,
            ClipKind::Text { .. } => self.text_at_grant,
        }
    }
}

#[derive(Clone, Copy)]
struct ExistingCopy {
    // The engine need not poll while offline. A copy made just before a
    // connection can therefore still be waiting for its first observation.
    token: u64,
    // The controller can also hold an announcement from a different peer.
    relay: Option<(Endpoint, u64, u64)>,
}

impl ExistingCopy {
    fn new(env: Env, latest: Option<Latest>) -> Self {
        Self {
            token: env.token,
            relay: latest.map(|l| (l.source, l.session, l.version)),
        }
    }

    fn matches(self, latest: Latest, env: Env) -> bool {
        match latest.source {
            Endpoint::Local => self.token == env.token,
            Endpoint::Peer(_) => {
                self.relay == Some((latest.source, latest.session, latest.version))
            }
        }
    }
}

struct TextAnnouncement {
    version: u64,
    fetched: bool,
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
    kind: ClipKind,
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
    token: u64,
    since: Instant,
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

/// A queued text request needs only its destination and send mode. File
/// requests keep their own routing and generation information throughout.
#[derive(Clone, Copy)]
enum Job {
    Text { dest: Endpoint, explicit: bool },
    Files { file: FileJob, started: Instant },
}

impl Job {
    fn dest(&self) -> Endpoint {
        match self {
            Self::Text { dest, .. } => *dest,
            Self::Files { file, .. } => file.dst,
        }
    }

    fn explicit(&self) -> bool {
        match self {
            Self::Text { explicit, .. } => *explicit,
            Self::Files { file, .. } => file.explicit,
        }
    }

    fn file(&self) -> Option<(&FileJob, Instant)> {
        match self {
            Self::Text { .. } => None,
            Self::Files { file, started } => Some((file, *started)),
        }
    }
}

/// Tawaran berkas ke tujuan yang `ClipResult`-nya belum tiba.
struct Outstanding {
    file: FileJob,
    #[cfg(feature = "net")]
    clock: FileClock,
    dest: DeviceId,
    out_version: u64,
    offer: OfferId,
    explicit: bool,
}

/// Berkas diterima (staging) menunggu `files_ready`.
struct Staging {
    key: FileKey,
    #[cfg(feature = "net")]
    clock: FileClock,
    prepared: Prepared,
    peer: DeviceId,
    offer: OfferId,
    version: u64,
    /// Kirim `ClipResult` ke `peer` (jalur tujuan); hub lokal tidak.
    reply: bool,
}

struct Inflight {
    file_key: Option<FileKey>,
    publication: Publication,
    reply: Option<DeviceId>,
    local_gen: u64,
    busy: u8,
    /// Tawaran baru sudah diterima saat penulisan OS ini masih berjalan.
    superseded: bool,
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
    /// Hanya tawaran terakhir yang boleh menunggu OS siap.
    retry: Option<Inflight>,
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
            retry: None,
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

    #[cfg(feature = "net")]
    pub(crate) fn set_caps(&mut self, caps: ClipCaps) {
        self.caps = caps;
    }

    /// A temporary OS grant is narrower than a session. Preserve version
    /// limits, focus and work of the still-available clipboard kind.
    #[cfg(feature = "net")]
    pub(crate) fn update_peer_caps(&mut self, peer: DeviceId, caps: Caps, env: Env) -> Vec<Output> {
        let mut out = Vec::new();
        let Some(ps) = self.peers.get_mut(&peer) else {
            return out;
        };
        let changed = (ps.info.caps ^ caps) & (Caps::CLIP_TEXT | Caps::CLIP_FILES);
        ps.info.caps = caps;
        let existing = ExistingCopy::new(env, self.latest);
        if changed.contains(Caps::CLIP_TEXT) {
            ps.text_at_grant = existing;
            ps.text_announcement = None;
        }
        if changed.contains(Caps::CLIP_FILES) {
            ps.files_at_grant = existing;
        }
        let lost = changed.difference(caps);
        if lost.is_empty() {
            return out;
        }
        let endpoint = Endpoint::Peer(peer);
        let text = lost.contains(Caps::CLIP_TEXT);
        let files = lost.contains(Caps::CLIP_FILES);
        if text {
            self.waiters.retain(|(_, w)| *w != Waiter::Peer(peer));
            if self
                .pending_result
                .is_some_and(|p| p.text_deadline.is_some())
            {
                self.fail_pending_result(peer, &mut out);
            }
        }
        if files {
            self.cancel_outstanding(|o| o.dest == peer || o.file.source == endpoint, &mut out);
            if let Some((_, offer)) = self.clip.pending_files().filter(|(p, _)| *p == peer) {
                out.extend(self.files_failed(peer, offer, env));
                out.push(Output::CancelFiles {
                    peer: endpoint,
                    offer,
                });
            }
        }
        self.withdraw_where(
            |i| i.publication.source == peer && if i.file_key.is_some() { files } else { text },
            &mut out,
        );
        if self
            .latest
            .is_some_and(|l| l.source == endpoint && kind_matches(l.kind, lost))
        {
            if self.fetch.is_some() {
                out.push(Output::Status(ClipboardStatus::Failed));
            }
            self.clear_latest();
        } else {
            self.jobs.retain(|job| {
                job.dest() != endpoint || if job.file().is_some() { !files } else { !text }
            });
        }
        out
    }

    #[cfg(feature = "net")]
    pub(crate) fn rename_peer(&mut self, peer: DeviceId, name: &str) {
        if let Some(state) = self.peers.get_mut(&peer) {
            name.clone_into(&mut state.info.name);
        }
    }

    /// `Settings.name` berubah (berlaku untuk pengumuman/tawaran keluar berikutnya).
    pub fn set_name(&mut self, name: String) {
        self.self_name = name;
    }

    // ------------------------------------------------------------ peer

    pub fn peer_up(&mut self, peer: DeviceId, info: PeerInfo, env: Env) -> Vec<Output> {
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
        let existing = ExistingCopy::new(env, self.latest);
        self.peers.insert(
            peer,
            PeerState {
                info,
                announce_limit: None,
                text_announcement: None,
                text_at_grant: existing,
                files_at_grant: existing,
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
        let newly_allowed = |files| {
            missing_permission(old_perms.0, old_perms.1, files).is_some()
                && missing_permission(mine, theirs, files).is_none()
        };
        if newly_allowed(false) {
            ps.text_at_grant = ExistingCopy::new(env, self.latest);
        }
        if newly_allowed(true) {
            ps.files_at_grant = ExistingCopy::new(env, self.latest);
        }
        let old = ps.info.mine.clip_write;
        ps.info.mine = mine;
        ps.info.theirs = theirs;
        if !mine.clip_read || !theirs.clip_write {
            ps.text_announcement = None;
        }
        if old != mine.clip_write {
            if let Some(token) = self.clip.set_permission(peer, mine.clip_write) {
                out.push(Output::Release { token });
            }
            if !mine.clip_write {
                self.withdraw_inflight(Some(peer), &mut out);
            }
        }
        if self.latest.is_some_and(|l| {
            l.source == Endpoint::Peer(peer)
                && missing_permission(theirs, mine, matches!(l.kind, ClipKind::Files { .. }))
                    .is_some()
        }) {
            if self.fetch.is_some() {
                out.push(Output::Status(ClipboardStatus::Failed));
            }
            self.cancel_outstanding(|o| o.file.source == Endpoint::Peer(peer), &mut out);
            self.clear_latest();
        }
        if !(mine.clip_read && theirs.clip_write) {
            self.fail_pending_result(peer, &mut out);
            self.jobs.retain(|j| j.dest() != Endpoint::Peer(peer));
            self.cancel_outstanding_to(peer, |_| true, &mut out);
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
                if matches!(l.kind, ClipKind::Files { .. }) {
                    let e = Endpoint::Peer(peer);
                    if missing_permission(mine, theirs, true).is_some() {
                        self.cancel_outstanding_to(peer, |_| true, &mut out);
                        self.jobs.retain(|j| j.dest() != e);
                    }
                    if self.handled.is_some_and(|k| k.0 == e)
                        && missing_permission(mine, theirs, true).is_some()
                    {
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
            if self.pending_result.take().is_some() || self.fetch.is_some() {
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
            kind,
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
        let Some(state) = self.peers.get_mut(&peer) else {
            return;
        };
        let info = &state.info;
        if !kind_matches(kind, info.caps)
            || self.announced.is_none_or(|a| {
                !a.shared || a.version != version || a.token == state.at_grant(kind).token
            })
        {
            return;
        }
        let files = matches!(kind, ClipKind::Files { .. });
        // A controller that opted out must not receive even the type or size
        // of a copy, or gain a fetchable version when access is restored.
        if !info.theirs.clip_write || (files && !info.theirs.files_receive) {
            return;
        }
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
            if !files {
                if info.caps.contains(Caps::CLIP_MESH)
                    && state
                        .text_announcement
                        .as_ref()
                        .is_some_and(|a| a.version == version)
                {
                    return;
                }
                state.text_announcement = Some(TextAnnouncement {
                    version,
                    fetched: false,
                });
            }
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
        if self.paused
            || !self.caps.text
            || read.token != a.token
            || read.token != env.token
            || read.sensitive
            || read.ours
        {
            return self.on_local_read_failed(version, env);
        }
        let ClipContent::Text(text) = read.content else {
            return self.on_local_read_failed(version, env);
        };
        if text.is_empty() {
            return self.on_local_read_failed(version, env);
        }
        if text.len() > MAX_CLIP_TEXT_BYTES {
            self.on_local_read_failed(version, env);
            out.push(Output::Status(ClipboardStatus::TooLarge));
            return out;
        }
        // Only a ClipOffer has a corresponding ClipResult. A fetch response
        // must not leave the source waiting for an acknowledgement.
        for w in waiters {
            match w {
                Waiter::Peer(p) => {
                    let ok = self.peers.get(&p).is_some_and(|s| {
                        (s.info.role == Role::Controller || s.info.caps.contains(Caps::CLIP_MESH))
                            && s.info.mine.clip_read
                            && s.info.theirs.clip_write
                            && s.text_announcement
                                .as_ref()
                                .is_some_and(|a| a.version == version)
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
                    }
                }
                Waiter::Hub => self.accept_fetched(Endpoint::Local, 0, version, text.clone()),
            }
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
            self.jobs.retain(|j| matches!(j, Job::Files { .. }));
            out.push(Output::Status(ClipboardStatus::Failed));
        }
        out
    }

    /// A busy OS read can be retried only while this copy is still needed.
    #[cfg(feature = "net")]
    pub(crate) fn needs_text_read(&self, version: u64, token: u64) -> bool {
        !self.paused
            && self.caps.text
            && self
                .announced
                .is_some_and(|a| a.version == version && a.token == token)
            && self.waiters.iter().any(|(v, waiter)| {
                *v == version
                    && match waiter {
                        Waiter::Peer(peer) => {
                            self.peers.get(peer).is_some_and(|p| p.info.mine.clip_read)
                        }
                        Waiter::Hub => self.jobs.iter().any(|job| matches!(job, Job::Text { .. })),
                    }
            })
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
                self.handle_fetch(peer, *version, env, &mut out);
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
        let Some(ps) = self.peers.get_mut(&peer) else {
            return;
        };
        if ps.announce_limit.is_some_and(|v| version <= v) {
            return;
        }
        // Consume denied versions too. Repeating a previously blocked
        // announcement after a grant or resume must not trigger a fetch.
        ps.announce_limit = Some(version);
        if self.paused || !kind_matches(kind, ps.info.caps) || !local_kind_ok(kind, self.caps) {
            return;
        }
        let files = matches!(kind, ClipKind::Files { .. });
        if let Some(reason) = missing_permission(ps.info.theirs, ps.info.mine, files) {
            self.permission_issue = Some(PermissionIssue {
                source: Endpoint::Peer(peer),
                generation: ps.info.session,
                version,
                dest: Endpoint::Local,
                dest_generation: 0,
                files,
                reason,
            });
            out.push(Output::Status(ClipboardStatus::Failed));
            return;
        }
        if matches!(kind, ClipKind::Text { bytes } if bytes as usize > MAX_CLIP_TEXT_BYTES) {
            return;
        }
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

    fn handle_fetch(&mut self, peer: DeviceId, version: u64, env: Env, out: &mut Vec<Output>) {
        let Some(ps) = self.peers.get_mut(&peer) else {
            return;
        };
        let Some(local) = self.announced else {
            return;
        };
        if self.paused
            || !self.caps.text
            || !ps.info.caps.contains(Caps::CLIP_TEXT)
            || !ps.info.mine.clip_read
            || !ps.info.theirs.clip_write
            || !local.shared
            || local.version != version
            || local.token != env.token
        {
            return;
        }
        // Only the session that received this text announcement can fetch it.
        let Some(sent) = ps
            .text_announcement
            .as_mut()
            .filter(|a| a.version == version)
        else {
            return;
        };
        let first_request = !std::mem::replace(&mut sent.fetched, true);

        // On the ordered control channel, two outstanding first fetches mean
        // both peers copied before seeing the other's announcement. Prefer the
        // same device on both ends without comparing clocks or version counters.
        // Still answer the request through the usual fresh, sensitive-aware read.
        if first_request
            && self.self_id > peer
            && ps.info.caps.contains(Caps::CLIP_MESH)
            && ps.info.theirs.clip_write
            && self.fetch.as_ref().is_some_and(|f| {
                f.source == Endpoint::Peer(peer)
                    && f.session == ps.info.session
                    && f.token == env.token
                    && self.mesh_handled == Some((peer, f.session, f.version))
            })
            && !self
                .jobs
                .iter()
                .any(|job| job.explicit() && job.dest() != Endpoint::Local)
        {
            self.set_latest(Latest {
                source: Endpoint::Local,
                session: 0,
                version,
                kind: local.kind,
            });
            out.push(Output::Status(ClipboardStatus::Idle));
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
        // The OS can change before the next clipboard poll. A reply belongs
        // to the clipboard we saw at fetch time, including any relay job.
        if f.token != env.token {
            self.clear_latest();
            out.push(Output::Status(ClipboardStatus::Idle));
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
            ClipPayload::Text(_) => self.caps.text && ps.info.caps.contains(Caps::CLIP_TEXT),
            ClipPayload::Files { .. } => self.caps.files && ps.info.caps.contains(Caps::CLIP_FILES),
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
                    #[cfg(feature = "net")]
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
        self.clip.decline_version(peer, version);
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
            !j.explicit()
                && Some(j.dest()) != nd
                && j.file()
                    .is_some_and(|(f, _)| Some(f.id) == self.visible_file_job)
        }) {
            self.visible_file_job = None;
            out.push(Output::Status(ClipboardStatus::Idle));
        }
        self.jobs.retain(|j| j.explicit() || Some(j.dest()) == nd);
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

    // ------------------------------------------------------------ hub: pemicu dan pekerjaan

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
        if (l.source == Endpoint::Local && !local_kind_ok(l.kind, self.caps))
            || !self.dest_supports(l.kind, dest)
        {
            return Err(SendError::Unsupported);
        }
        if let (false, Endpoint::Peer(peer)) = (explicit, dest) {
            if self
                .peers
                .get(&peer)
                .is_some_and(|p| p.at_grant(l.kind).matches(l, env))
            {
                return Err(SendError::NothingToSend);
            }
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
        // Mesh peers fetch local text without a focus lease. An additional
        // implicit offer would overwrite the same copy or be rejected by
        // another controller. Previous sessions cannot trigger a new announcement.
        if let (false, Endpoint::Local, Endpoint::Peer(peer), ClipKind::Text { .. }) =
            (explicit, l.source, dest, l.kind)
        {
            if self.peers[&peer].info.caps.contains(Caps::CLIP_MESH) {
                self.announce_local(peer, l.kind, l.version, out);
                return Ok(());
            }
        }
        // Begitu mulai mengambil atau menerapkan isi untuk tujuan baru, jawaban
        // kiriman terdahulu sudah tidak menjelaskan pekerjaan yang terlihat.
        self.visible_file_job = None;
        self.pending_result = None;
        self.jobs.retain(|j| j.dest() != dest);
        if let Endpoint::Peer(d) = dest {
            self.cancel_outstanding_to(d, |_| true, out);
        }
        match l.kind {
            ClipKind::Text { .. } => {
                self.jobs.push(Job::Text { dest, explicit });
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
                self.jobs.push(Job::Files {
                    file,
                    started: env.now,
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
            token: env.token,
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
    pub(crate) fn has_pending_receive(&self) -> bool {
        !self.staging.is_empty()
            || !self.jobs.is_empty()
            || !self.inflight.is_empty()
            || self.retry.is_some()
    }

    #[cfg(feature = "net")]
    pub(crate) fn preparing_route(&self) -> Option<(Endpoint, Endpoint)> {
        Some((self.latest?.source, self.jobs.last()?.dest()))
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
            .partition(|j| matches!(j, Job::Text { .. }));
        self.jobs = rest;
        // A clipboard manager can mark an existing local copy sensitive
        // without changing its token. Re-read it before any later send.
        let text = if l.source == Endpoint::Local {
            self.cache.take().expect("matched local copy").text
        } else {
            self.cache
                .as_ref()
                .expect("matched remote copy")
                .text
                .clone()
        };
        for job in text_jobs {
            if !self.job_valid(&job, &l) {
                continue;
            }
            match job.dest() {
                Endpoint::Peer(d) => {
                    let v = self.next_out(d, Some(env.now + TEXT_RESULT_TIMEOUT));
                    let msg = Message::ClipOffer {
                        version: v,
                        origin: self.origin(l.source),
                        explicit: job.explicit(),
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
                        explicit: job.explicit(),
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
        if self
            .fetch
            .as_ref()
            .is_some_and(|f| f.source == Endpoint::Peer(peer))
        {
            out.push(Output::Status(ClipboardStatus::Failed));
        }
        if self.jobs.iter().filter_map(Job::file).any(|(f, _)| {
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
        self.jobs.retain(|j| j.dest() != e);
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
mod tests;
