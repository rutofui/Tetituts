//! Bagian transfer subsistem berbagi: `TransferMgr` + pekerja kanal
//! data (dial/bind/parkir/kirim/terima/relay/terbit), batas kelas rute, D-21.
//!
//! `TransferMgr` adalah mesin status tanpa I/O; modul ini mengeksekusi semua
//! [`Effect`]-nya di atas `HookCtx`: pesan lewat `cx.send`, event lewat `cx.emit`,
//! dan seluruh I/O (hash manifest, `Receiver::begin`, dial/bind koneksi data,
//! kirim/terima/relay, terbit, pembersihan) di pekerja `cx.spawn`. Hasil pekerja
//! kembali lewat `on_job` dan SELALU diperiksa ulang terhadap (offer, peer,
//! generasi sesi kendali, attempt) sebelum dipakai (kait.md butir 5, 11).
//!
//! Aturan kanal data (kait.md "Kewajiban pemanggil" M-2):
//! - pembuka = `cx.data_dialer(peer).is_some()` dibaca ulang tiap keputusan, bukan
//!   `is_controller()`; koneksi masuk hanya sah bila sisi ini BUKAN pembuka;
//! - validasi M-2 lewat `TransferMgr::claim_data_connection` (tawaran milik peer,
//!   status, sekali pakai, belum kedaluwarsa) di thread engine, SEBELUM bind;
//! - ikat-lalu-parkir: bind SEGERA di pekerja (`MAX_BINDS`), lalu parkir koneksi
//!   TERIKAT (4/peer, 16 total, TTL 5 s) sampai `StartSend`/`StartReceive`/
//!   `StartRelay` tiba; `set_io_timeout` kelas rute setelah terikat;
//! - `flags.is_cancelled()` tepat sebelum dial dan sebelum bind;
//! - `shutdown_handle` diambil SEBELUM koneksi pindah ke pekerja.
//!
//! Nilai `why` yang keluar ke UI selalu dari [`WHY_CODES`] (tabel WHY panel
//! transfer WS-52); kode lain dipetakan ke `io`.

mod channel;
mod jobs;
mod offers;
mod recovery;
mod workers;

use crate::engine::api::{
    EngineCommand, EngineConfig, EngineEvent, HookCtx, JobTx, PeerName, PreparationProgress,
    SaveProgress, Settings, TransferDirection, TransferState, TransferView,
};
use crate::proto::{
    Caps, DeviceId, EntryWire, Limits, Message, OfferId, Origin, Perms, Purpose, RouteClass,
};
use crate::transfer_manifest::{SourceSet, ValidatedManifest};
use crate::transfer_mgr::{DataFailure, Effect, JobFlags, PeerEnv, TokenBucket, TransferMgr};
use crate::transfer_storage::{Cache, Receiver};
use crate::transport::{Connection, ShutdownHandle};
use recovery::{schedule_sweep, Ledger};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// B-2(b): bind serentak dimiliki kait sendiri (bukan slot engine); penuh -> tutup.
pub(crate) const MAX_BINDS: usize = 8;
/// m-1: batas parkir per peer, ditambah batas global.
pub(crate) const MAX_PARKED_PER_PEER: usize = 4;
pub(crate) const MAX_PARKED_TOTAL: usize = 16;
/// TTL koneksi data terparkir.
pub(crate) const PARK_TTL: Duration = Duration::from_secs(5);
/// Setelah `StartSend/StartReceive/StartRelay`, batas menunggu koneksi data sebelum
/// pekerja gagal (`Disconnected`).
const DATA_WAIT: Duration = Duration::from_secs(30);
/// Info tawaran tanpa tampilan dan tanpa kegiatan dibuang setelah ini.
const META_TTL: Duration = Duration::from_secs(120);
/// Batas info tawaran yang diingat.
const META_MAX: usize = 256;
/// Selang sapuan cache clipboard-file.
const SWEEP_EVERY: Duration = Duration::from_secs(60);
/// A stalled disk must release its slot. A moving batch gets more time
/// without letting a slow device extend one save pass indefinitely.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(120);
const PUBLISH_LIMIT: Duration = PUBLISH_TIMEOUT.saturating_mul(2);
/// Allow the initial save, the single conflict window, a last-second retry,
/// and one minute for the control messages to reach the sender.
const VERIFIED_TIMEOUT: Duration = PUBLISH_LIMIT
    .saturating_mul(2)
    .saturating_add(crate::transfer_mgr::CONFLICT_TIMEOUT)
    .saturating_add(Duration::from_secs(60));

/// Kode `why` yang dipetakan tabel WHY `desktop/ui/lib/transfer-status.js`. Kode baru
/// WAJIB lewat TIKET (tambahkan di tabel UI lalu di sini).
pub(crate) const WHY_CODES: [&str; 27] = [
    "relay_broken",
    "peer_gone",
    "peer_cancelled",
    "peer_revoked",
    "revoked",
    "peer_timeout",
    "peer_error",
    "peer_unavailable",
    "verify_failed",
    "source_changed",
    "manifest_changed",
    "nothing_to_send",
    "file_too_large",
    "expired",
    "setup_timeout",
    "conflict_timeout",
    "no_answer",
    "offer_not_sent",
    "declined",
    "no_permission",
    "busy",
    "no_space",
    "invalid_manifest",
    "unsupported",
    "unsafe_volume",
    "bad_resume",
    "io",
];

/// Kode `why` aman untuk UI: kode tabel apa adanya, selain itu `io`.
pub(crate) fn why_code(why: &str) -> String {
    if WHY_CODES.contains(&why) {
        why.to_owned()
    } else {
        "io".to_owned()
    }
}

fn sanitize(ev: EngineEvent) -> EngineEvent {
    match ev {
        EngineEvent::Transfer {
            offer,
            done,
            total,
            state: TransferState::Failed { why },
        } => EngineEvent::Transfer {
            offer,
            done,
            total,
            state: TransferState::Failed {
                why: why_code(&why),
            },
        },
        other => other,
    }
}

// ------------------------------------------------------------------ NFC

/// Canonical composition only. Never turn compatibility characters into
/// different names or change the source path used to open the file.
pub(crate) fn nfc(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    if s.is_ascii() {
        return s.to_owned();
    }
    s.nfc().collect()
}

pub(super) fn fresh_offer() -> OfferId {
    let mut id = [0u8; 16];
    // getrandom gagal praktis mustahil; id nol hanya menabrak tawaran sama (ditolak mgr).
    let _ = getrandom::fill(&mut id);
    id
}

// ------------------------------------------------------------------ keadaan

/// Berkas clipboard-file yang diterima ke pekerja (jembatan ke `ClipPart`).
#[derive(Debug)]
pub(crate) enum Bridge {
    Manifest(OfferId),
    Done(OfferId),
    Ready {
        from: DeviceId,
        offer: OfferId,
        paths: Vec<PathBuf>,
    },
    Failed {
        from: DeviceId,
        offer: OfferId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Out,
    In,
    Relay,
}

/// Data tawaran yang hidup selama tampilan (asal, relay, generasi sesi).
struct Meta {
    kind: Kind,
    peer: DeviceId,
    peer2: Option<DeviceId>,
    purpose: Purpose,
    origin: Option<PeerName>,
    /// Entri tawaran (hanya relay: manifest relay dibangun dari ini).
    entries: Option<Vec<EntryWire>>,
    /// Generasi sesi kendali tiap kaki saat tawaran terakhir dikonfirmasi di sesi itu
    /// (dibuat/dikirim/diterima ulang); TIDAK disamakan oleh `session`.
    /// Pekerja membawa generasi sesi saat mulai.
    gen: [u64; 2],
    /// Until the first offer is sent the receiver is holding a one-use
    /// folder selection. Only the session that placed it can release it.
    pending_placement: Option<u64>,
    at: Instant,
    /// Masuk (berkas): folder tempat entri diterbitkan, dari pekerja penerima.
    saved_dir: Option<PathBuf>,
    drop_dir: Option<PathBuf>,
}

impl Meta {
    fn involves(&self, p: DeviceId) -> bool {
        self.leg(p).is_some()
    }
    fn leg(&self, p: DeviceId) -> Option<usize> {
        if self.peer == p {
            Some(0)
        } else if self.peer2 == Some(p) {
            Some(1)
        } else {
            None
        }
    }
}

#[derive(Clone)]
struct Start {
    attempt: u64,
    flags: JobFlags,
    resume: Option<(u32, u64)>,
    at: Instant,
}

#[derive(Default)]
struct Leg {
    dialing: bool,
    conn: Option<Connection>,
}

/// The worker updates one counter. Sampling it on the ordinary engine
/// tick avoids queueing thousands of events behind input or cancellation.
struct SaveRound {
    processed: AtomicU32,
    total: u32,
}

impl SaveRound {
    fn new(total: u32) -> Self {
        Self {
            processed: AtomicU32::new(0),
            total,
        }
    }

    fn progress(&self) -> SaveProgress {
        SaveProgress {
            processed: self.processed.load(Ordering::Relaxed),
            total: self.total,
        }
    }
}

struct VerificationWatch {
    direction: TransferDirection,
    started: Instant,
    last_progress: Instant,
    processed: u32,
}

impl VerificationWatch {
    fn new(direction: TransferDirection, now: Instant) -> Self {
        Self {
            direction,
            started: now,
            last_progress: now,
            processed: 0,
        }
    }

    fn expired(&mut self, now: Instant, processed: u32) -> bool {
        let elapsed = now.saturating_duration_since(self.started);
        if self.direction == TransferDirection::Send {
            return elapsed >= VERIFIED_TIMEOUT;
        }
        if processed > self.processed {
            self.processed = processed;
            self.last_progress = now;
        }
        elapsed >= PUBLISH_LIMIT
            || now.saturating_duration_since(self.last_progress) >= PUBLISH_TIMEOUT
    }
}

/// Keadaan jalur data satu tawaran; dibuang saat `Cleanup`.
#[derive(Default)]
struct Run {
    reserved: Option<(PathBuf, u64)>,
    start: Option<Start>,
    manifest: Option<Arc<ValidatedManifest>>,
    source: Option<Arc<SourceSet>>,
    receiver: Option<Receiver>,
    saving: Option<Arc<SaveRound>>,
    cache_dir: Option<PathBuf>,
    /// Pengirim: jawaban diproses (StartSend). Penerima: `TransferAnswer` terkirim.
    answered: bool,
    /// Pekerja kirim/terima/relay berjalan.
    worker: bool,
    legs: [Leg; 2],
    handles: Vec<ShutdownHandle>,
    cancel0: Option<Arc<AtomicBool>>,
    /// Penerima: StartReceive{resume} menunggu pekerja lama mengembalikan `Receiver`.
    resume_pending: bool,
    /// B-1: pekerja percobaan ini kembali SUKSES; pengawas `DATA_WAIT` tidak berlaku.
    finished: bool,
}

impl Run {
    fn reset_attempt(&mut self) {
        for h in self.handles.drain(..) {
            let _ = h.shutdown();
        }
        self.legs = [Leg::default(), Leg::default()];
        // Verified files keep saving locally even if the data link drops.
        self.answered = false;
        self.finished = false;
    }
}

struct Parked {
    offer: OfferId,
    peer: DeviceId,
    conn: Connection,
    since: Instant,
}

/// Satu peer: generasi sesi kendali dan keadaan yang terakhir diberikan ke mgr.
struct Sess {
    gen: u64,
    key: (Perms, RouteClass, bool, bool),
}

pub(crate) struct XferPart {
    me: Origin,
    mgr: TransferMgr,
    limits: Limits,
    receive_dir: PathBuf,
    cache_dir: PathBuf,
    /// Private per-profile receipt directory and locations opened in this lifetime.
    ledger: Arc<Ledger>,
    startup_sweep: Option<(PathBuf, Vec<PathBuf>)>,
    cache_quota: u64,
    cache: Arc<Mutex<Option<Cache>>>,
    last_sweep: Option<Instant>,
    watch: HashMap<OfferId, VerificationWatch>,
    sess: HashMap<DeviceId, Sess>,
    /// `PeerEnv` terakhir per peer (tetap ada setelah sesi putus): `SetPerms` untuk
    /// peer terputus diterapkan ke mgr dari sini (T5).
    envs: HashMap<DeviceId, PeerEnv>,
    meta: HashMap<OfferId, Meta>,
    run: HashMap<OfferId, Run>,
    parked: Vec<Parked>,
    binds: usize,
    buckets: HashMap<DeviceId, Arc<Mutex<TokenBucket>>>,
    bridges: Vec<Bridge>,
    workers: HashMap<OfferId, Arc<Mutex<PreparationProgress>>>,
    manifest_queue: VecDeque<(OfferId, Vec<PathBuf>, Arc<AtomicBool>)>,
    /// Cache terverifikasi yang masih menunggu konfirmasi pelepasan referensi OS.
    published_cache: Vec<OfferId>,
    cache_owners: HashMap<OfferId, DeviceId>,
    pending_revocations: std::collections::HashSet<OfferId>,
    /// Catatan keputusan (kode pendek); untuk tes dan diagnosis. Dibatasi 256.
    events: Vec<&'static str>,
}

impl XferPart {
    pub(super) fn shutdown(&mut self) {
        for run in self.run.values_mut() {
            if let Some(start) = &run.start {
                start
                    .flags
                    .cancel
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some(flag) = &run.cancel0 {
                flag.store(true, std::sync::atomic::Ordering::Release);
            }
            run.reset_attempt();
        }
        self.parked.clear();
    }

    pub fn new(me: DeviceId, cfg: &EngineConfig, settings: &Settings) -> Self {
        let receive_dir = if settings.receive_dir.as_os_str().is_empty() {
            cfg.receive_dir.clone()
        } else {
            settings.receive_dir.clone()
        };
        let mut mgr = TransferMgr::new(
            Origin {
                id: me,
                name: settings.name.clone(),
            },
            cfg.limits.clone(),
        );
        mgr.set_auto_accept(settings.auto_accept_files);
        let ledger = Arc::new(Ledger::for_cache(&cfg.cache_dir));
        let startup_sweep = ledger
            .activate(&receive_dir, me)
            .ok()
            .filter(|(_, batches)| !batches.is_empty());
        XferPart {
            me: Origin {
                id: me,
                name: settings.name.clone(),
            },
            mgr,
            limits: cfg.limits.clone(),
            receive_dir,
            // `Cache::open` mengosongkan direktorinya: pakai subfolder khusus.
            cache_dir: cfg.cache_dir.join("clip-files"),
            ledger,
            startup_sweep,
            cache_quota: cfg.limits.cache_quota_bytes,
            cache: Arc::new(Mutex::new(None)),
            last_sweep: None,
            watch: HashMap::new(),
            sess: HashMap::new(),
            envs: HashMap::new(),
            meta: HashMap::new(),
            run: HashMap::new(),
            parked: Vec::new(),
            binds: 0,
            buckets: HashMap::new(),
            bridges: Vec::new(),
            workers: HashMap::new(),
            manifest_queue: VecDeque::new(),
            published_cache: Vec::new(),
            cache_owners: HashMap::new(),
            pending_revocations: Default::default(),
            events: Vec::new(),
        }
    }

    fn ev(&mut self, what: &'static str) {
        if self.events.len() >= 256 {
            self.events.remove(0);
        }
        self.events.push(what);
    }

    /// Jembatan clipboard-file yang menunggu koordinator (`ClipPart::files_*`).
    pub fn take_bridges(&mut self) -> Vec<Bridge> {
        // A failed notification in the same manager turn invalidates pending publication.
        self.bridges
            .sort_by_key(|b| !matches!(b, Bridge::Failed { .. }));
        std::mem::take(&mut self.bridges)
    }

    /// Tampilan: `origin`/`relay` dari info tawaran, `why` hanya kode tabel, label NFC.
    pub fn views(&self) -> Vec<TransferView> {
        self.mgr
            .views()
            .into_iter()
            .map(|mut v| {
                if matches!(v.state, TransferState::Preparing) {
                    v.preparation = self
                        .workers
                        .get(&v.offer)
                        .map(|p| *p.lock().unwrap_or_else(|e| e.into_inner()));
                }
                if let Some(m) = self.meta.get(&v.offer) {
                    // B-2: relay di hub menampilkan asal sebenarnya (B) walau `peer == B`.
                    v.relay = m.kind == Kind::Relay;
                    v.origin = m.origin.clone().filter(|o| v.relay || o.device != v.peer);
                    if m.kind == Kind::In && m.purpose != Purpose::Clipboard {
                        v.saved_dir = m.saved_dir.clone();
                        if v.state == TransferState::Verified {
                            v.saving = self.save_progress(v.offer);
                        }
                        if let (Some(review), Some(dir)) = (&mut v.review, &m.drop_dir) {
                            review.drop_folder = Some(
                                dir.file_name()
                                    .unwrap_or(dir.as_os_str())
                                    .to_string_lossy()
                                    .into_owned(),
                            );
                        }
                        // A saved entry remains available even after cancellation or expiry.
                        // Reveal uses the platform's selection API, never a file launcher.
                        v.can_reveal = cfg!(any(
                            target_os = "macos",
                            target_os = "windows",
                            target_os = "linux"
                        )) && v.saved_dir.is_some()
                            && v.received_results().is_some_and(|entries| {
                                entries.iter().any(|e| {
                                    matches!(
                                        e.outcome,
                                        crate::engine::api::EntryOutcomeView::Published { .. }
                                    )
                                })
                            });
                    }
                }
                v.label = nfc(&v.label);
                if let TransferState::Failed { why } = &mut v.state {
                    *why = why_code(why);
                }
                v
            })
            .collect()
    }

    fn is_controller(&self, peer: DeviceId) -> bool {
        self.sess.get(&peer).is_some_and(|s| s.key.2)
    }

    fn bucket(&mut self, peer: DeviceId) -> Arc<Mutex<TokenBucket>> {
        self.buckets.entry(peer).or_default().clone()
    }

    // ------------------------------------------------------------ sesi peer

    /// Peer hidup dengan generasi `gen`: perbarui keadaan di mgr. Generasi berganti
    /// = sesi lama mati (penangguhan) lalu sesi baru (kirim ulang tawaran).
    pub fn session(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        gen: u64,
        mine: Perms,
        peer_is_controller: bool,
    ) {
        let route = cx.route_class(peer).unwrap_or(RouteClass::Slow);
        let lease = cx.lease_active(peer);
        if !mine.clip_write || !mine.files_receive {
            self.revoke_cache(peer);
        }
        let key = (mine, route, peer_is_controller, lease);
        let known = self.sess.get(&peer).map(|s| (s.gen, s.key));
        if known == Some((gen, key)) {
            return;
        }
        if known.is_some_and(|(g, _)| g != gen) {
            self.peer_gone(cx, peer);
        }
        self.sess.insert(peer, Sess { gen, key });
        let env = PeerEnv {
            connected: true,
            perms: mine,
            route,
            peer_is_controller,
            lease_active: lease,
        };
        self.envs.insert(peer, env.clone());
        let eff = self.mgr.set_peer(cx.now(), peer, env);
        self.run(cx, eff);
    }

    /// Sesi kendali ke `peer` hilang: putuskan kanal data, parkir dibuang, mgr
    /// menangguhkan (langsung) atau menggagalkan (relay).
    pub fn peer_gone(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        self.sess.remove(&peer);
        self.reset_peer_attempts(peer);
        let eff = self.mgr.peer_gone(cx.now(), peer);
        self.run(cx, eff);
    }

    /// `EngineCommand::Forget`: kepercayaan `peer` dicabut. Semua tawaran yang
    /// melibatkan `peer` (Out/In/Relay, kedua kaki) dibatalkan dengan alasan dicabut
    /// (`Cleanup{Revoked}`, BUKAN penangguhan) sehingga staging dibersihkan, dan
    /// parkir milik `peer` dibuang. Engine meneruskannya SEBELUM membuang keadaan
    /// peer (sesi masih hidup, izin lama masih terbaca): `TransferCancel{Revoked}`
    /// masih terkirim. `sess` sengaja dibiarkan: tanpa `env` di mgr, sesi yang masih
    /// tersisa tidak dapat membuka tawaran baru.
    fn forget(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        self.revoke_cache(peer);
        self.envs.remove(&peer);
        self.reset_peer_attempts(peer);
        let eff = self.mgr.peer_revoked(cx.now(), peer);
        self.run(cx, eff);
    }

    fn reset_peer_attempts(&mut self, peer: DeviceId) {
        self.parked.retain(|p| p.peer != peer);
        for (o, _) in self.meta.iter().filter(|(_, m)| m.involves(peer)) {
            if let Some(r) = self.run.get_mut(o) {
                r.reset_attempt();
            }
        }
    }

    // ------------------------------------------------------------ perintah

    pub fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) {
        let now = cx.now();
        let eff = match cmd {
            EngineCommand::SendDroppedFiles { edge, offer, paths } => {
                if self.available(*offer) {
                    self.send_via(
                        cx,
                        edge.peer,
                        *offer,
                        edge.peer,
                        paths.clone(),
                        Purpose::Drag,
                    );
                }
                return;
            }
            EngineCommand::SendFiles { peer, paths } => {
                self.send_files(cx, *peer, paths.clone());
                return;
            }
            EngineCommand::SendFilesVia { peer, paths, via } => {
                if self.is_controller(via.controller)
                    && cx
                        .binding(via.controller)
                        .is_some_and(|b| b.generation().to_string() == via.session)
                {
                    self.send_via(
                        cx,
                        via.controller,
                        fresh_offer(),
                        *peer,
                        paths.clone(),
                        Purpose::Drop,
                    );
                }
                return;
            }
            EngineCommand::Forget { peer } => {
                self.forget(cx, *peer);
                return;
            }
            // T5: peer TERPUTUS (tanpa sesi, `cx.perms` = None): izin baru langsung ke
            // mgr (Suspended yang izinnya dicabut dibatalkan, staging dibersihkan).
            // Peer tersambung sudah dibaca ulang lewat `reconcile`.
            EngineCommand::SetPerms { peer, perms } if !self.sess.contains_key(peer) => {
                if !perms.clip_write || !perms.files_receive {
                    self.revoke_cache(*peer);
                }
                let Some(env) = self.envs.get_mut(peer) else {
                    return;
                };
                env.perms = *perms;
                env.connected = false;
                let env = env.clone();
                self.mgr.set_peer(now, *peer, env)
            }
            EngineCommand::AnswerTransfer {
                offer,
                token,
                accept,
            } => {
                if !self.mgr.review_matches(*offer, token) {
                    return;
                }
                self.mgr.answer(now, *offer, *accept)
            }
            EngineCommand::ResolveTransfer { offer, actions } => {
                self.mgr.resolve(now, *offer, actions.clone())
            }
            EngineCommand::CancelTransfer { offer } => self.mgr.cancel(now, *offer),
            EngineCommand::UpdateSettings(s) => {
                self.mgr.set_auto_accept(s.auto_accept_files);
                self.mgr.set_name(s.name.clone());
                if !s.receive_dir.as_os_str().is_empty() && s.receive_dir != self.receive_dir {
                    self.receive_dir = s.receive_dir.clone();
                    if let Ok((dir, batches)) = self.ledger.activate(&self.receive_dir, self.me.id)
                    {
                        schedule_sweep(cx, dir, batches);
                    }
                }
                return;
            }
            _ => return,
        };
        self.run(cx, eff);
    }

    /// Direct delivery only. Relays require an explicit session binding.
    fn send_files(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        paths: Vec<PathBuf>,
    ) -> Option<OfferId> {
        if peer == self.me.id || !cx.peers().contains(&peer) {
            cx.emit(EngineEvent::Notice {
                code: "files_peer_offline",
                message: "The destination computer is not connected.".into(),
            });
            return None;
        };
        let offer = fresh_offer();
        self.send_via(cx, peer, offer, peer, paths, Purpose::Drop)
            .then_some(offer)
    }

    pub(super) fn send_via(
        &mut self,
        cx: &mut HookCtx<'_>,
        hop: DeviceId,
        offer: OfferId,
        destination: DeviceId,
        paths: Vec<PathBuf>,
        purpose: Purpose,
    ) -> bool {
        let Some(gen) = cx
            .binding(hop)
            .filter(|b| b.is_alive())
            .map(|b| b.generation())
        else {
            return false;
        };
        let now = cx.now();
        if self.meta.len() >= META_MAX {
            self.prune(now);
            if self.meta.len() >= META_MAX {
                return false;
            }
        }
        self.meta.insert(
            offer,
            Meta {
                kind: Kind::Out,
                peer: hop,
                peer2: None,
                purpose,
                origin: None,
                entries: None,
                gen: [gen, 0],
                pending_placement: (purpose == Purpose::Drag).then_some(gen),
                at: now,
                saved_dir: None,
                drop_dir: None,
            },
        );
        let eff = self
            .mgr
            .send_files(now, offer, hop, destination, paths, purpose);
        self.run(cx, eff);
        let known = self.mgr.offer_record(&offer).is_some();
        if !known {
            self.meta.remove(&offer);
        }
        known
    }

    pub fn reserve_clipboard_slot(&mut self, offer: OfferId) -> bool {
        self.mgr.reserve_clipboard_slot(offer)
    }

    pub fn release_clipboard_slot(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
        let effects = self.mgr.release_clipboard_slot(cx.now(), offer);
        self.run(cx, effects);
    }

    pub fn available(&self, offer: OfferId) -> bool {
        !self.meta.contains_key(&offer)
            && !self.workers.contains_key(&offer)
            && self.mgr.offer_record(&offer).is_none()
    }

    pub fn local_progress(&self, offer: OfferId) -> Option<(u32, u64)> {
        self.workers.get(&offer).map(|p| {
            let progress = p.lock().unwrap_or_else(|e| e.into_inner());
            (progress.entries, progress.checked)
        })
    }

    pub fn cancel_clip(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
        let eff = self.mgr.cancel(cx.now(), offer);
        // The coordinator notifies only the generations that know this reservation.
        for effect in eff {
            if !matches!(
                effect,
                Effect::Send {
                    msg: Message::TransferCancel { .. },
                    ..
                }
            ) {
                self.exec(cx, effect);
            }
        }
    }

    // ------------------------------------------------------------ eksekusi efek

    fn run(&mut self, cx: &mut HookCtx<'_>, effects: Vec<Effect>) {
        for eff in effects {
            self.exec(cx, eff);
        }
    }

    fn exec(&mut self, cx: &mut HookCtx<'_>, eff: Effect) {
        match eff {
            Effect::Send { peer, mut msg } => {
                // A relay negotiates independently on the leg back to the sender.
                if matches!(msg, Message::TransferPreparing { .. })
                    && !cx
                        .negotiated_caps(peer)
                        .contains(Caps::TRANSFER_PREPARATION)
                {
                    return;
                }
                // Check the actual outgoing leg, including retries after a
                // reconnect and cancellations forwarded by a controller.
                if let Message::TransferCancel { why, .. } = &mut msg {
                    *why = why.for_session(cx.negotiated_caps(peer));
                }
                if let Message::TransferOffer { offer, .. } = &msg {
                    // tawaran (dikirim ulang/diteruskan) di sesi sekarang.
                    if let (Some(m), Some(b)) = (self.meta.get_mut(offer), cx.binding(peer)) {
                        if let Some(leg) = m.leg(peer) {
                            m.gen[leg] = b.generation();
                        }
                    }
                }
                let binding = match &msg {
                    Message::TransferOffer {
                        offer,
                        purpose: Purpose::Clipboard,
                        ..
                    } => Some((*offer, true)),
                    Message::TransferAnswer {
                        offer,
                        accept: false,
                        ..
                    } => Some((*offer, false)),
                    _ => None,
                };
                let control_offer = match &msg {
                    Message::TransferAnswer { offer, .. }
                    | Message::TransferVerified { offer }
                    | Message::TransferDone { offer, .. } => Some(*offer),
                    _ => None,
                };
                let file_offer = match &msg {
                    Message::TransferOffer {
                        offer,
                        purpose: Purpose::Drop | Purpose::Drag,
                        ..
                    } => Some(*offer),
                    _ => None,
                };
                let sent = cx.send(peer, msg).is_ok();
                if sent {
                    if let Some(meta) = file_offer.and_then(|offer| self.meta.get_mut(&offer)) {
                        meta.pending_placement = None;
                    }
                }
                if let Some((offer, manifest)) = binding {
                    if sent && manifest {
                        self.bridges.push(Bridge::Manifest(offer));
                    } else {
                        self.bridges.push(Bridge::Failed { from: peer, offer });
                    }
                }
                if !sent {
                    if let Some(offer) = file_offer {
                        let effects = self.mgr.offer_not_sent(cx.now(), offer, peer);
                        self.run(cx, effects);
                    }
                    if let Some(offer) = control_offer.filter(|o| {
                        self.meta
                            .get(o)
                            .is_some_and(|m| m.purpose == Purpose::Clipboard)
                    }) {
                        self.bridges.push(Bridge::Failed { from: peer, offer });
                    }
                    self.ev("send_failed");
                }
            }
            // A failed send above already emitted the terminal state. Discard the
            // pending offer event from that same batch of effects.
            Effect::Emit(EngineEvent::Transfer {
                offer,
                state: TransferState::Offered,
                ..
            }) if !self
                .mgr
                .offer_record(&offer)
                .is_some_and(|(_, active)| active) => {}
            Effect::Emit(ev) => cx.emit(sanitize(ev)),
            Effect::BuildManifest {
                offer,
                paths,
                cancel,
            } => self.start_manifest(cx, offer, paths, cancel),
            Effect::StartSend {
                offer,
                peer,
                resume,
                flags,
                ..
            } => self.start_attempt(cx, offer, peer, None, resume, flags),
            Effect::StartReceive {
                offer,
                peer,
                entries,
                hashes,
                resume,
                flags,
                ..
            } => self.start_receive(cx, offer, peer, entries, hashes, resume, flags),
            Effect::StartRelay {
                offer,
                from,
                to,
                resume,
                flags,
                ..
            } => self.start_attempt(cx, offer, from, Some(to), resume, flags),
            Effect::Publish {
                offer,
                peer,
                actions,
            } => self.start_publish(cx, offer, peer, actions),
            Effect::Cleanup {
                offer,
                peer,
                reason,
                ..
            } => self.cleanup(cx, offer, peer, reason),
            Effect::CloseConnection { peer, why } => {
                self.ev("close_connection_requested");
                cx.close_peer(peer);
                cx.emit(EngineEvent::Notice {
                    code: "transfer_protocol_violation",
                    message: format!(
                        "Computer {} violated the transfer protocol ({why}).",
                        hex8(peer)
                    ),
                });
            }
        }
    }

    fn revoke_cache(&mut self, peer: DeviceId) {
        self.pending_revocations.extend(
            self.cache_owners
                .iter()
                .filter_map(|(&o, &p)| (p == peer).then_some(o)),
        );
        self.retry_revocations();
    }

    fn retry_revocations(&mut self) {
        if self.pending_revocations.is_empty() {
            return;
        }
        let Ok(mut guard) = self.cache.try_lock() else {
            return;
        };
        if let Some(cache) = guard.as_mut() {
            self.pending_revocations.retain(|o| {
                if cache.contains(*o) && cache.revoke(*o).is_err() {
                    return true;
                }
                self.cache_owners.remove(o);
                self.published_cache.retain(|id| id != o);
                false
            });
        }
    }

    pub(super) fn release_unused_cache(
        &mut self,
        now: Instant,
        mut in_use: impl FnMut(OfferId) -> bool,
    ) {
        if self.published_cache.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.cache.try_lock() {
            self.published_cache.retain(|&offer| {
                if in_use(offer) {
                    return true;
                }
                if let Some(cache) = guard.as_mut() {
                    cache.release(offer, now);
                }
                false
            });
        }
    }

    // ------------------------------------------------------------ jam

    pub(super) fn has_pending_sweep(&self) -> bool {
        self.startup_sweep.is_some()
    }

    pub fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant) {
        self.retry_revocations();
        if let Ok(guard) = self.cache.try_lock() {
            if let Some(cache) = guard.as_ref() {
                self.cache_owners.retain(|o, _| cache.contains(*o));
            }
        }
        if let Some((dir, batches)) = self.startup_sweep.take() {
            schedule_sweep(cx, dir, batches);
        }
        let eff = self.mgr.tick(now);
        self.run(cx, eff);
        // Parkir kedaluwarsa (TTL).
        let before = self.parked.len();
        self.parked
            .retain(|p| now.saturating_duration_since(p.since) < PARK_TTL);
        if self.parked.len() != before {
            self.ev("park_expired");
        }
        // Koneksi data yang tak kunjung tiba setelah StartX: gagal (suspend/relay putus).
        let stuck: Vec<(OfferId, u64)> = self
            .run
            .iter()
            .filter_map(|(o, r)| {
                let s = r.start.as_ref()?;
                (!r.worker
                    && !r.finished
                    && r.answered
                    && now.saturating_duration_since(s.at) >= DATA_WAIT)
                    .then_some((*o, s.attempt))
            })
            .collect();
        for (offer, attempt) in stuck {
            if let Some(s) = self.run.get_mut(&offer).and_then(|r| r.start.as_mut()) {
                s.at = now;
            }
            self.ev("data_wait_timeout");
            self.fail(cx, offer, attempt, DataFailure::Disconnected);
        }
        // Sapuan cache (disk) di pekerja.
        if self
            .last_sweep
            .is_none_or(|t| now.saturating_duration_since(t) >= SWEEP_EVERY)
        {
            self.last_sweep = Some(now);
            if self.cache.try_lock().is_ok_and(|g| g.is_some()) {
                let cache = self.cache.clone();
                cx.spawn(
                    "xfer-sweep",
                    Box::new(move |_tx: JobTx| {
                        if let Some(c) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                            let _ = c.sweep(Instant::now());
                        }
                    }),
                );
            }
        }
        self.watch_phases(cx, now);
        self.prune(now);
    }

    fn save_progress(&self, offer: OfferId) -> Option<SaveProgress> {
        self.run.get(&offer)?.saving.as_ref().map(|s| s.progress())
    }

    /// Cancel a stalled phase even when the manager has no deadline.
    fn watch_phases(&mut self, cx: &mut HookCtx<'_>, now: Instant) {
        let mut expired = Vec::new();
        let mut seen = Vec::new();
        for (offer, direction) in self.mgr.verified_offers() {
            seen.push(offer);
            let processed = self.save_progress(offer).map_or(0, |p| p.processed);
            let entry = self
                .watch
                .entry(offer)
                .or_insert_with(|| VerificationWatch::new(direction, now));
            if entry.direction != direction {
                *entry = VerificationWatch::new(direction, now);
            }
            if entry.expired(now, processed) {
                expired.push(offer);
            }
        }
        self.watch.retain(|o, _| seen.contains(o));
        for offer in expired {
            self.watch.remove(&offer);
            self.ev("phase_timeout");
            let eff = self.mgr.expire_verified(now, offer);
            self.run(cx, eff);
        }
    }

    /// Buang info tawaran yang tak lagi tampil, tak aktif, dan sudah lama.
    fn prune(&mut self, now: Instant) {
        let under_pressure = self.meta.len() >= META_MAX;
        self.meta.retain(|o, m| {
            self.mgr.offer_record(o).is_some()
                || self.run.contains_key(o)
                || (!under_pressure && now.saturating_duration_since(m.at) < META_TTL)
        });
    }
}

fn hex8(id: DeviceId) -> String {
    id.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// Alat bantu tes (juga dipakai tes koordinator).
#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests;
