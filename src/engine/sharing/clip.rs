//! Bagian clipboard subsistem berbagi: `ClipSync` + pemantau
//! clipboard (polling token 250 ms lewat `peek`) + tulis clipboard OS dengan token
//! harapan. Tanpa I/O jaringan/disk di thread engine.
//!
//! Catatan perilaku:
//! - `ClipSync` dibuat malas pada panggilan pertama (butuh `cx.clipboard().caps()`).
//! - Caps peer tidak tersedia ke kait: diasumsikan teks+berkas. Aman, sebab tiap ujung
//!   memeriksa caps-nya sendiri (`handle_offer`/`handle_announce`/`dest_supports`).
//! - Izin peer dibaca ulang dari `cx.perms` tiap panggilan (PermsChanged tidak sampai
//!   ke kait, TIKET T3) lalu diteruskan sebagai `peer_updated`.
//! - Penanda `ours` dari adaptor hanya dipercaya untuk token tulisan terakhir kita
//!   (lihat `FOREIGN_OURS_QUIET`).
//! - Teks clipboard tidak pernah masuk log/Notice/galat.

use std::any::Any;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::clip_sync::{
    ClipSync, ClipboardStatus as SyncStatus, Endpoint, Env, FileJob, FileKey, FileProgress, Output,
    PeerInfo, PermissionIssue, PublishFailure, Role, SendError, FILE_IDLE,
};
use crate::engine::api::{
    codes, ClipboardStatus, ClipboardView, EngineCommand, EngineEvent, HookCtx, PeerName,
};
use crate::ports::{ClipContent, ClipWriteError};
use crate::proto::{Caps, DeviceId, FocusView, LeasePurpose, Message, OfferId, Perms};

/// Jarak minimum antarpolling `peek`.
const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Setelah tulisan kita atau salinan bertanda `ours` yang diterima, perubahan bertanda
/// `ours` dengan token asing diabaikan selama jeda ini (memutus pantulan dua instans di
/// host yang sama). ponytail: tanpa nonce di penanda adaptor, salinan ulang dari riwayat
/// dalam jeda ini ikut diabaikan; nonce sesungguhnya butuh perubahan adaptor (TIKET).
const FOREIGN_OURS_QUIET: Duration = Duration::from_secs(3);

/// Permintaan bagian clipboard ke koordinator (jembatan clipboard-file, D-12).
#[derive(Debug)]
pub(crate) enum ClipReq {
    /// Hub: `clip_sync::Output::NeedFiles` diteruskan. Koordinator memulai transfer
    /// `Purpose::Clipboard` (`source == Local`: kirim `paths`; `source == Peer(b)`:
    /// lewat B) lalu memanggil `ClipPart::files_offered`.
    NeedFiles {
        source: Endpoint,
        version: u64,
        dst: Endpoint,
        /// Jalur berkas lokal bila `source == Local` (dari `ClipRead`), selain itu kosong.
        paths: Vec<PathBuf>,
    },
    /// `clip_sync::Output::CancelFiles`: hub mengirim `TransferCancel` ke tujuan;
    /// tujuan membuang staging tawaran itu.
    CancelFiles { peer: Endpoint, offer: OfferId },
}

#[derive(Debug)]
pub(crate) enum ClipReqK2 {
    NeedFiles { job: FileJob, paths: Vec<PathBuf> },
    CancelFiles { peer: Endpoint, offer: OfferId },
    RequestFilesReady(RequestKey, Vec<PathBuf>),
    RequestFilesFailed(RequestKey, &'static str),
}

fn legacy(requests: Vec<ClipReqK2>) -> Vec<ClipReq> {
    requests
        .into_iter()
        .filter_map(|request| match request {
            ClipReqK2::NeedFiles { job, paths } => Some(ClipReq::NeedFiles {
                source: job.source,
                version: job.version,
                dst: job.dst,
                paths,
            }),
            ClipReqK2::CancelFiles { peer, offer } => Some(ClipReq::CancelFiles { peer, offer }),
            ClipReqK2::RequestFilesReady(..) | ClipReqK2::RequestFilesFailed(..) => None,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RequestKey {
    pub hub: DeviceId,
    pub generation: u64,
    pub offer: OfferId,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadState {
    Ready(Vec<PathBuf>),
    PendingRetry,
    Failed(&'static str),
}

#[derive(Clone, Copy)]
struct Retry {
    token: u64,
    remaining: u8,
    since: Instant,
}

impl Retry {
    fn new(token: u64, since: Instant) -> Self {
        Self {
            token,
            since,
            remaining: 3,
        }
    }
}

/// Info sesi kendali peer yang dikumpulkan koordinator.
#[derive(Clone, Debug)]
pub(crate) struct ClipSession {
    pub name: String,
    /// Peer adalah pengendali (hub) bagi perangkat ini.
    pub peer_is_controller: bool,
    /// `cx.binding(peer).generation()`.
    pub generation: u64,
}

struct PeerRec {
    generation: u64,
    name: String,
    role: Role,
    mine: Perms,
    theirs: Perms,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipboardObservation {
    Poll,
    Focus,
    Send,
}

pub(crate) struct ClipPart {
    me: DeviceId,
    name: String,
    paused: bool,
    sync: Option<ClipSync>,
    peers: BTreeMap<DeviceId, PeerRec>,
    last_poll: Option<Instant>,
    /// Isi saat aplikasi mulai hanya boleh diambil lewat perintah Kirim.
    initial_token: Option<u64>,
    /// Token terakhir yang dilihat pemantau.
    seen_token: Option<u64>,
    /// Token terakhir yang diterima pemantau sebagai salinan pengguna.
    local_token: Option<u64>,
    /// Token hasil tulisan terakhir kita.
    write_token: Option<u64>,
    quiet_until: Option<Instant>,
    status: ClipboardStatus,
    origin: Option<PeerName>,
    recipient: Option<PeerName>,
    /// Jalur berkas siap tulis per tawaran (dari `files_ready`).
    files: BTreeMap<OfferId, Vec<PathBuf>>,
    last_denial: BTreeMap<Endpoint, PermissionIssue>,
    /// (versi `ClipAnnounce`, token salinan lokal) terakhir yang kita umumkan: dasar
    /// pencocokan `TransferRequest` hub (`files_for_request`).
    announced: BTreeMap<DeviceId, (u64, u64)>,
    pending_requests: BTreeMap<RequestKey, (u64, DeviceId, Retry)>,
    pending_local: BTreeMap<u64, Retry>,
}

fn sync_caps() -> Caps {
    Caps::CLIP_TEXT | Caps::CLIP_FILES
}

impl ClipPart {
    pub fn new(me: DeviceId, name: String, paused: bool) -> Self {
        ClipPart {
            me,
            name,
            paused,
            sync: None,
            peers: BTreeMap::new(),
            last_poll: None,
            initial_token: None,
            seen_token: None,
            local_token: None,
            announced: BTreeMap::new(),
            pending_requests: BTreeMap::new(),
            pending_local: BTreeMap::new(),
            write_token: None,
            quiet_until: None,
            status: ClipboardStatus::Idle,
            origin: None,
            recipient: None,
            files: BTreeMap::new(),
            last_denial: BTreeMap::new(),
        }
    }

    // ------------------------------------------------------------ dasar

    fn ensure(&mut self, cx: &mut HookCtx<'_>) {
        if self.sync.is_some() {
            return;
        }
        let caps = cx.clipboard().caps();
        let mut s = ClipSync::new(self.me, self.name.clone(), caps);
        if let Ok(meta) = cx.clipboard().peek() {
            self.initial_token = Some(meta.token);
        }
        let env = Env {
            now: cx.now(),
            token: cx.clipboard().change_token(),
        };
        if self.paused {
            let _ = s.set_paused(true, env);
        }
        let f = cx.focus();
        let _ = s.on_focus_changed(f, env);
        self.sync = Some(s);
    }

    fn env(cx: &mut HookCtx<'_>) -> Env {
        Env {
            now: cx.now(),
            token: cx.clipboard().change_token(),
        }
    }

    fn sync(&mut self) -> &mut ClipSync {
        self.sync.as_mut().expect("ensure dipanggil")
    }

    fn drive(
        &mut self,
        cx: &mut HookCtx<'_>,
        f: impl FnOnce(&mut ClipSync, Env) -> Vec<Output>,
    ) -> Vec<ClipReqK2> {
        self.ensure(cx);
        let env = Self::env(cx);
        let outs = f(self.sync(), env);
        self.run(cx, outs)
    }

    fn peer_name(&self, p: DeviceId) -> PeerName {
        PeerName {
            device: p,
            name: self
                .peers
                .get(&p)
                .map(|r| r.name.clone())
                .unwrap_or_default(),
        }
    }

    fn me_name(&self) -> PeerName {
        PeerName {
            device: self.me,
            name: self.name.clone(),
        }
    }

    fn is_hub(&self) -> bool {
        self.peers.values().any(|r| r.role == Role::Target)
    }

    /// Baca ulang izin peer; teruskan perubahan ke `ClipSync`.
    fn refresh_perms(&mut self, cx: &mut HookCtx<'_>) -> Vec<ClipReqK2> {
        let mut changed = Vec::new();
        for (p, rec) in self.peers.iter_mut() {
            if let Some((m, t)) = cx.perms(*p) {
                if (m, t) != (rec.mine, rec.theirs) {
                    rec.mine = m;
                    rec.theirs = t;
                    changed.push((*p, m, t));
                }
            }
        }
        let mut reqs = Vec::new();
        for (p, m, t) in changed {
            reqs.extend(self.drive(cx, |s, env| s.peer_updated(p, m, t, env)));
        }
        reqs
    }

    /// Jalankan keluaran `ClipSync` sampai habis (hasil tulis/baca menghasilkan keluaran baru).
    fn run(&mut self, cx: &mut HookCtx<'_>, outs: Vec<Output>) -> Vec<ClipReqK2> {
        let mut q: VecDeque<Output> = outs.into();
        let mut reqs = Vec::new();
        while let Some(o) = q.pop_front() {
            match o {
                Output::Send(to, msg) => {
                    if let Message::ClipOffer { origin, .. } = &msg {
                        self.origin = Some(PeerName {
                            device: origin.id,
                            name: origin.name.clone(),
                        });
                        self.recipient = Some(self.peer_name(to));
                    }
                    let announcement = match (&msg, self.local_token) {
                        (Message::ClipAnnounce { version, .. }, Some(token)) => {
                            Some((*version, token))
                        }
                        _ => None,
                    };
                    let files = match &msg {
                        Message::ClipOffer {
                            payload: crate::proto::ClipPayload::Files { offer },
                            version,
                            ..
                        } => Some((*offer, *version)),
                        _ => None,
                    };
                    match cx.send(to, msg) {
                        Ok(()) => {
                            if let Some(a) = announcement {
                                self.announced.insert(to, a);
                            }
                        }
                        Err(_) => {
                            if let Some((offer, version)) = files {
                                let result = Message::ClipResult {
                                    version,
                                    applied: false,
                                };
                                let env = Self::env(cx);
                                q.extend(self.sync().on_message(to, &result, env));
                                reqs.push(ClipReqK2::CancelFiles {
                                    peer: Endpoint::Peer(to),
                                    offer,
                                });
                                file_notice(cx, "tawaran clipboard gagal dikirim ke tujuan");
                            }
                        }
                    }
                }
                Output::ReadLocal { version } => {
                    let env = Self::env(cx);
                    let outs = match cx.clipboard().read() {
                        Ok(mut read) => {
                            if Some(read.token) == self.local_token {
                                // Pemantau sudah menerima token ini sebagai salinan pengguna.
                                read.ours = false;
                            }
                            self.sync().on_local_read(version, read, env)
                        }
                        Err(_) => self.sync().on_local_read_failed(version, env),
                    };
                    q.extend(outs);
                }
                Output::Publish(p) => {
                    let result = self.write(cx, &p.payload, p.expect_token);
                    if let Ok(t) = result {
                        self.write_token = Some(t);
                        self.quiet_until = Some(cx.now() + FOREIGN_OURS_QUIET);
                    }
                    if !matches!(result, Err(PublishFailure::Busy)) {
                        if let crate::clipboard::Payload::Files(offer) = &p.payload {
                            self.files.remove(offer);
                        }
                    }
                    if self.is_hub() {
                        self.origin = Some(self.peer_name(p.source));
                        self.recipient = Some(self.me_name());
                    }
                    let env = Self::env(cx);
                    // Selesaikan publikasi lokal sebelum memproses kiriman berikutnya.
                    let completed = self.sync().publish_result(p.prepared, result, env);
                    for output in completed.into_iter().rev() {
                        q.push_front(output);
                    }
                }
                Output::NeedFiles {
                    source,
                    version,
                    dst,
                } => {
                    let Some(job) = self
                        .sync()
                        .waiting_file(dst)
                        .filter(|j| j.source == source && j.version == version)
                    else {
                        continue;
                    };
                    if let Some(token) = job.token {
                        match Self::read_files(cx, token) {
                            ReadState::Ready(paths) => {
                                reqs.push(ClipReqK2::NeedFiles { job, paths })
                            }
                            ReadState::PendingRetry => {
                                self.pending_local
                                    .insert(job.id, Retry::new(token, cx.now()));
                            }
                            ReadState::Failed(reason) => {
                                reqs.extend(self.fail_start(cx, job.id, reason))
                            }
                        }
                    } else {
                        reqs.push(ClipReqK2::NeedFiles { job, paths: vec![] });
                    }
                }
                Output::CancelFiles { peer, offer } => {
                    self.files.remove(&offer);
                    reqs.push(ClipReqK2::CancelFiles { peer, offer });
                }
                Output::Release { token } => {
                    if matches!(cx.clipboard().clear_if_token(token), Ok(true)) {
                        // Pengosongan oleh kita bukan salinan pengguna.
                        if let Ok(meta) = cx.clipboard().peek() {
                            self.initial_token = None;
                            self.seen_token = Some(meta.token);
                            self.sync().prime(meta);
                        }
                    }
                }
                Output::Status(s) => {
                    self.status = s.into();
                    if s == SyncStatus::Receiving {
                        if let Some((source, dest)) = self.sync().preparing_route() {
                            let name = |endpoint| match endpoint {
                                Endpoint::Local => self.me_name(),
                                Endpoint::Peer(peer) => self.peer_name(peer),
                            };
                            (self.origin, self.recipient) = (Some(name(source)), Some(name(dest)));
                        }
                    }
                }
            }
        }
        self.report_permission(cx, false);
        if let Some(sync) = &self.sync {
            self.files
                .retain(|offer, _| sync.has_inflight_files(*offer));
        }
        reqs
    }

    fn report_permission(&mut self, cx: &mut HookCtx<'_>, explicit: bool) -> bool {
        let Some(issue) = self.sync().permission_issue.take() else {
            return false;
        };
        let name = |e| match e {
            Endpoint::Local => self.me_name(),
            Endpoint::Peer(p) => self.peer_name(p),
        };
        (self.origin, self.recipient) = (Some(name(issue.source)), Some(name(issue.dest)));
        self.status = ClipboardStatus::Failed;
        if self.last_denial.insert(issue.dest, issue) != Some(issue) || explicit {
            let kind = if issue.files { "berkas" } else { "teks" };
            cx.emit(EngineEvent::Notice {
                code: codes::NOT_PERMITTED,
                message: format!(
                    "Clipboard {kind}: {}. Periksa izin pada panel Perangkat.",
                    issue.reason
                ),
            });
        }
        true
    }

    fn write(
        &mut self,
        cx: &mut HookCtx<'_>,
        payload: &crate::clipboard::Payload,
        expect: u64,
    ) -> Result<u64, PublishFailure> {
        let r = match payload {
            crate::clipboard::Payload::Text(t) => cx.clipboard().write_text(t, expect),
            crate::clipboard::Payload::Files(offer) => match self.files.get(offer) {
                Some(paths) => cx.clipboard().write_files(paths, expect),
                None => return Err(PublishFailure::Failed),
            },
        };
        match r {
            Ok(t) => Ok(t),
            Err(ClipWriteError::Changed) => Err(PublishFailure::Changed),
            Err(ClipWriteError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                Err(PublishFailure::Busy)
            }
            Err(ClipWriteError::Io(_)) => Err(PublishFailure::Failed),
        }
    }

    fn read_files(cx: &mut HookCtx<'_>, token: u64) -> ReadState {
        if cx.clipboard().change_token() != token {
            return ReadState::Failed("salinan sumber berubah");
        }
        let r = match cx.clipboard().read() {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return ReadState::PendingRetry,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return ReadState::Failed("sistem operasi menolak akses baca clipboard sumber")
            }
            Err(_) => return ReadState::Failed("gagal membaca berkas dari clipboard sumber"),
        };
        if r.token != token || cx.clipboard().change_token() != token {
            return ReadState::Failed("salinan sumber berubah");
        }
        if r.sensitive {
            return ReadState::Failed("isi clipboard sumber sensitif");
        }
        match r.content {
            ClipContent::Files(paths) if !paths.is_empty() => ReadState::Ready(paths),
            _ => ReadState::Failed("clipboard sumber tidak berisi berkas"),
        }
    }

    pub fn reserve(
        &mut self,
        cx: &mut HookCtx<'_>,
        id: u64,
        offer: OfferId,
    ) -> Option<Vec<ClipReqK2>> {
        let job = self.sync().waiting_id(id)?;
        Some(self.files_offered_k2(cx, job.dst, job.source, job.version, offer))
    }

    pub fn fail_start(&mut self, cx: &mut HookCtx<'_>, id: u64, reason: &str) -> Vec<ClipReqK2> {
        let outs = self.sync().fail_start(id);
        if !outs.is_empty() {
            file_notice(cx, reason);
        }
        self.pending_local.remove(&id);
        self.run(cx, outs)
    }

    pub fn file_progress(
        &mut self,
        cx: &mut HookCtx<'_>,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
        progress: FileProgress,
    ) -> bool {
        self.sync()
            .file_progress(key, leg, generation, progress, cx.now())
    }

    pub fn staging_key(&self, peer: DeviceId, generation: u64, offer: OfferId) -> Option<FileKey> {
        self.sync.as_ref()?.staging_key(peer, generation, offer)
    }

    /// Ok(paths) hanya untuk jalur cache yang sudah diverifikasi Xfer.
    pub fn file_terminal(
        &mut self,
        cx: &mut HookCtx<'_>,
        key: FileKey,
        leg: Endpoint,
        generation: u64,
        result: Result<Vec<PathBuf>, &str>,
    ) -> Vec<ClipReqK2> {
        let reason = match result {
            Ok(paths) => {
                let Some((peer, offer)) = self.sync().staging_offer(key, leg, generation) else {
                    return vec![];
                };
                let mut reqs = self.refresh_perms(cx);
                reqs.extend(self.files_ready_k2(cx, peer, offer, paths));
                return reqs;
            }
            Err(reason) => reason,
        };
        let outs = self
            .sync()
            .file_terminal(key, leg, generation, Self::env(cx));
        if outs.contains(&Output::Status(SyncStatus::Failed)) {
            file_notice(cx, reason);
        }
        self.run(cx, outs)
    }

    // ------------------------------------------------------------ sesi

    pub fn session_up_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        s: ClipSession,
    ) -> Vec<ClipReqK2> {
        let (mine, theirs) = cx.perms(peer).unwrap_or_default();
        let role = if s.peer_is_controller {
            Role::Controller
        } else {
            Role::Target
        };
        self.peers.insert(
            peer,
            PeerRec {
                generation: s.generation,
                name: s.name.clone(),
                role,
                mine,
                theirs,
            },
        );
        self.forget_files(peer);
        let info = PeerInfo {
            name: s.name,
            role,
            session: s.generation,
            mine,
            theirs,
            caps: sync_caps(),
        };
        self.drive(cx, |c, env| c.peer_up(peer, info, env))
    }

    pub fn session_down_k2(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) -> Vec<ClipReqK2> {
        self.peers.remove(&peer);
        self.forget_files(peer);
        self.drive(cx, |c, env| c.peer_down(peer, env))
    }

    /// Izin/kepercayaan dicabut (perms berubah menjadi tanpa izin clipboard).
    pub fn revoke_k2(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) -> Vec<ClipReqK2> {
        self.peers.remove(&peer);
        self.forget_files(peer);
        self.drive(cx, |c, env| c.revoke(peer, env))
    }

    fn forget_files(&mut self, peer: DeviceId) {
        self.announced.remove(&peer);
        self.pending_requests.retain(|key, _| key.hub != peer);
        self.last_denial.retain(|_, issue| {
            issue.source != Endpoint::Peer(peer) && issue.dest != Endpoint::Peer(peer)
        });
    }

    // ------------------------------------------------------------ pesan dan perintah

    /// Hanya pesan `Clip*`.
    pub fn on_message_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        msg: &Message,
    ) -> Vec<ClipReqK2> {
        let mut reqs = self.refresh_perms(cx);
        if !matches!(
            msg,
            Message::ClipAnnounce { .. }
                | Message::ClipFetch { .. }
                | Message::ClipData { .. }
                | Message::ClipOffer { .. }
                | Message::ClipResult { .. }
        ) {
            return reqs;
        }
        self.ensure(cx);
        let env = Self::env(cx);
        let outs = self.sync().on_message(peer, msg, env);
        let accepted = outs.iter().any(|o| {
            matches!(
                o,
                Output::Publish(_) | Output::Status(SyncStatus::Receiving)
            )
        });
        if matches!(msg, Message::ClipResult { applied: false, .. })
            && outs.contains(&Output::Status(SyncStatus::Failed))
        {
            cx.emit(EngineEvent::Notice {
                code: codes::NOT_AVAILABLE,
                message: "Peer gagal menerapkan clipboard. Periksa izin peer pada panel Perangkat."
                    .into(),
            });
        }
        reqs.extend(self.run(cx, outs));
        if let Message::ClipOffer { origin, .. } = msg {
            if accepted {
                self.origin = Some(PeerName {
                    device: origin.id,
                    name: origin.name.clone(),
                });
                self.recipient = Some(self.me_name());
            }
        }
        reqs
    }

    /// `ClipboardSend`, `ClipboardPause`, `UpdateSettings`.
    pub fn on_command_k2(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) -> Vec<ClipReqK2> {
        let mut reqs = self.refresh_perms(cx);
        match cmd {
            EngineCommand::ClipboardSend { peer } => {
                self.ensure(cx);
                if !self.paused {
                    let now = cx.now();
                    let observed = self.observe_local(cx, now, ClipboardObservation::Send);
                    let Ok(observed) = observed else {
                        self.status = ClipboardStatus::Failed;
                        self.origin = None;
                        self.recipient = Some(self.peer_name(*peer));
                        cx.emit(EngineEvent::Notice {
                            code: codes::NOT_AVAILABLE,
                            message: "papan klip lokal tidak dapat dibaca".to_owned(),
                        });
                        return reqs;
                    };
                    reqs.extend(observed);
                }
                let env = Self::env(cx);
                self.origin = None;
                self.recipient = Some(self.peer_name(*peer));
                match self.sync().send_to(*peer, env) {
                    Ok(outs) => reqs.extend(self.run(cx, outs)),
                    Err(e) => {
                        self.status = ClipboardStatus::Failed;
                        if !self.report_permission(cx, true) {
                            cx.emit(send_notice(e));
                        }
                    }
                }
            }
            EngineCommand::ClipboardPause(on) => reqs.extend(self.set_paused(cx, *on)),
            EngineCommand::UpdateSettings(s) => {
                self.name = s.name.clone();
                if let Some(sync) = &mut self.sync {
                    sync.set_name(s.name.clone());
                }
                reqs.extend(self.set_paused(cx, s.clipboard_paused));
            }
            EngineCommand::SetPerms { peer, perms } if !self.peers.contains_key(peer) => {
                reqs.extend(self.drive(cx, |s, env| {
                    s.peer_updated(*peer, *perms, Perms::default(), env)
                }));
            }
            _ => {}
        }
        reqs
    }

    fn set_paused(&mut self, cx: &mut HookCtx<'_>, on: bool) -> Vec<ClipReqK2> {
        self.paused = on;
        if on {
            self.announced.clear();
        }
        self.drive(cx, |s, env| s.set_paused(on, env))
    }

    pub fn on_focus_changed_k2(&mut self, cx: &mut HookCtx<'_>, new: FocusView) -> Vec<ClipReqK2> {
        let mut reqs = self.refresh_perms(cx);
        self.ensure(cx);
        let now = cx.now();
        reqs.extend(
            self.observe_local(cx, now, ClipboardObservation::Focus)
                .unwrap_or_default(),
        );
        reqs.extend(self.drive(cx, |s, env| s.on_focus_changed(new, env)));
        reqs
    }

    pub fn on_target_lease_changed_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        active: Option<(DeviceId, LeasePurpose)>,
    ) -> Vec<ClipReqK2> {
        let mut reqs = self.refresh_perms(cx);
        reqs.extend(self.drive(cx, |s, env| s.on_target_lease_changed(active, env)));
        reqs
    }

    /// `Err(job)` bila bukan job milik bagian clipboard.
    pub fn on_job_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: Box<dyn Any + Send>,
    ) -> Result<Vec<ClipReqK2>, Box<dyn Any + Send>> {
        let _ = cx;
        Err(job)
    }

    // ------------------------------------------------------------ pemantau

    pub fn tick_k2(&mut self, cx: &mut HookCtx<'_>, now: Instant) -> Vec<ClipReqK2> {
        self.tick_inner(cx, now, true)
    }

    fn tick_inner(
        &mut self,
        cx: &mut HookCtx<'_>,
        now: Instant,
        deadlines: bool,
    ) -> Vec<ClipReqK2> {
        let mut reqs = self.refresh_perms(cx);
        self.ensure(cx);
        let env = Env {
            now,
            token: cx.clipboard().change_token(),
        };
        if deadlines {
            let expired = self.sync().expire_files(env);
            if expired.contains(&Output::Status(SyncStatus::Failed)) {
                file_notice(
                    cx,
                    "kemajuan berkas atau hasil publikasi clipboard tidak teramati",
                );
            }
            reqs.extend(self.run(cx, expired));
        }
        reqs.extend(self.retry_reads(cx, now));
        let outs = self.sync().tick(env);
        reqs.extend(self.run(cx, outs));
        if self
            .last_poll
            .is_some_and(|t| now.saturating_duration_since(t) < POLL_INTERVAL)
        {
            return reqs;
        }
        self.last_poll = Some(now);
        reqs.extend(
            self.observe_local(cx, now, ClipboardObservation::Poll)
                .unwrap_or_default(),
        );
        reqs
    }

    fn observe_local(
        &mut self,
        cx: &mut HookCtx<'_>,
        now: Instant,
        observation: ClipboardObservation,
    ) -> io::Result<Vec<ClipReqK2>> {
        let mut meta = cx.clipboard().peek()?;
        if self.seen_token == Some(meta.token)
            || (self.initial_token == Some(meta.token)
                && (observation != ClipboardObservation::Send
                    || meta.ours
                    || self.sync().has_latest()))
        {
            return Ok(Vec::new());
        }
        self.initial_token = None;
        self.seen_token = Some(meta.token);
        if Some(meta.token) != self.write_token {
            // TIKET WS-21 C-2: `ours` hanya dipercaya untuk tulisan terakhir kita.
            if meta.ours {
                if self.quiet_until.is_some_and(|q| now < q) {
                    // gema instans lain / salinan ulang dalam jeda: abaikan tanpa memanggil on_local_change.
                    return Ok(Vec::new());
                } else {
                    meta.ours = false;
                }
            }
            if !meta.ours {
                self.status = ClipboardStatus::Idle;
                self.origin = None;
                self.recipient = None;
                self.local_token = Some(meta.token);
                self.quiet_until = Some(now + FOREIGN_OURS_QUIET);
            }
        }
        let env = Env {
            now,
            token: meta.token,
        };
        let focus_env = (observation == ClipboardObservation::Poll).then_some(env);
        let outs = self.sync().record_local_change(meta, focus_env);
        Ok(self.run(cx, outs))
    }

    // ------------------------------------------------------------ berkas

    /// Hub: transfer untuk `NeedFiles` sudah ditawarkan dengan `offer`.
    pub fn files_offered_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        dst: Endpoint,
        source: Endpoint,
        version: u64,
        offer: OfferId,
    ) -> Vec<ClipReqK2> {
        self.drive(cx, |s, env| {
            s.files_offered(dst, source, version, offer, env)
        })
    }

    /// Berkas clipboard dari `from` untuk `offer` sudah ada di `Cache` (`paths`).
    pub fn files_ready_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: DeviceId,
        offer: OfferId,
        paths: Vec<PathBuf>,
    ) -> Vec<ClipReqK2> {
        if !self.expects_files(from, offer) {
            return Vec::new();
        }
        self.files.insert(offer, paths);
        let reqs = self.drive(cx, |s, env| s.files_ready(from, offer, env));
        // Simpan jalur jika tulisan tertunda retry `Busy`; selain itu buang agar tak bocor.
        if !self.sync().has_inflight_files(offer) {
            self.files.remove(&offer);
        }
        reqs
    }

    /// Transfer berkas clipboard gagal/batal.
    pub fn files_failed_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: DeviceId,
        offer: OfferId,
    ) -> Vec<ClipReqK2> {
        if !self.expects_files(from, offer) {
            return Vec::new();
        }
        self.files.remove(&offer);
        let reqs = self.drive(cx, |s, env| s.files_failed(from, offer, env));
        self.status = ClipboardStatus::Failed;
        reqs
    }

    /// Sumber (bukan hub): hub meminta berkas untuk pengumuman `version`. Hanya bila
    /// versi itu pengumuman kita yang terakhir DAN isi clipboard OS masih salinan
    /// lokal yang sama (token cocok, bukan rahasia, bukan tulisan kita); selain itu
    /// `None` (berkas yang salah tidak boleh terkirim).
    pub fn files_for_request(
        &mut self,
        cx: &mut HookCtx<'_>,
        version: u64,
    ) -> Option<Vec<PathBuf>> {
        let (_, token) = self
            .announced
            .values()
            .find(|(v, t)| *v == version && Some(*t) == self.local_token)?;
        match Self::read_files(cx, *token) {
            ReadState::Ready(p) => Some(p),
            _ => None,
        }
    }

    pub fn session_up(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        s: ClipSession,
    ) -> Vec<ClipReq> {
        legacy(self.session_up_k2(cx, peer, s))
    }

    pub fn session_down(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) -> Vec<ClipReq> {
        legacy(self.session_down_k2(cx, peer))
    }

    pub fn revoke(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) -> Vec<ClipReq> {
        legacy(self.revoke_k2(cx, peer))
    }

    pub fn on_message(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        msg: &Message,
    ) -> Vec<ClipReq> {
        legacy(self.on_message_k2(cx, peer, msg))
    }

    pub fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) -> Vec<ClipReq> {
        legacy(self.on_command_k2(cx, cmd))
    }

    pub fn on_focus_changed(&mut self, cx: &mut HookCtx<'_>, new: FocusView) -> Vec<ClipReq> {
        legacy(self.on_focus_changed_k2(cx, new))
    }

    pub fn on_target_lease_changed(
        &mut self,
        cx: &mut HookCtx<'_>,
        active: Option<(DeviceId, LeasePurpose)>,
    ) -> Vec<ClipReq> {
        legacy(self.on_target_lease_changed_k2(cx, active))
    }

    pub fn on_job(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: Box<dyn Any + Send>,
    ) -> Result<Vec<ClipReq>, Box<dyn Any + Send>> {
        self.on_job_k2(cx, job).map(legacy)
    }

    pub fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant) -> Vec<ClipReq> {
        legacy(self.tick_inner(cx, now, false))
    }

    pub fn files_offered(
        &mut self,
        cx: &mut HookCtx<'_>,
        dst: Endpoint,
        source: Endpoint,
        version: u64,
        offer: OfferId,
    ) -> Vec<ClipReq> {
        legacy(self.files_offered_k2(cx, dst, source, version, offer))
    }

    pub fn files_ready(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: DeviceId,
        offer: OfferId,
        paths: Vec<PathBuf>,
    ) -> Vec<ClipReq> {
        legacy(self.files_ready_k2(cx, from, offer, paths))
    }

    pub fn files_failed(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: DeviceId,
        offer: OfferId,
    ) -> Vec<ClipReq> {
        legacy(self.files_failed_k2(cx, from, offer))
    }
    pub fn request_token(
        &self,
        cx: &mut HookCtx<'_>,
        key: RequestKey,
        version: u64,
    ) -> Result<u64, &'static str> {
        self.peers
            .get(&key.hub)
            .filter(|p| p.role == Role::Controller && p.generation == key.generation)
            .ok_or("sesi pengendali telah berubah")?;
        if self.paused {
            return Err("clipboard dijeda");
        }
        let (mine, theirs) = cx.perms(key.hub).ok_or("izin peer tidak tersedia")?;
        if !mine.clip_read {
            return Err("sumber memerlukan clip_read");
        }
        if !mine.files_send {
            return Err("sumber memerlukan files_send");
        }
        if !theirs.clip_write {
            return Err("pengendali memerlukan clip_write");
        }
        if !theirs.files_receive {
            return Err("pengendali memerlukan files_receive");
        }
        self.announced
            .get(&key.hub)
            .filter(|(v, t)| {
                *v == version && Some(*t) == self.local_token && cx.clipboard().change_token() == *t
            })
            .map(|(_, t)| *t)
            .ok_or("versi clipboard sumber berubah")
    }

    pub fn begin_request(
        &mut self,
        cx: &mut HookCtx<'_>,
        key: RequestKey,
        version: u64,
        dst: DeviceId,
    ) -> ReadState {
        if let Some((v, d, _)) = self.pending_requests.get(&key) {
            return if (*v, *d) == (version, dst) {
                ReadState::PendingRetry
            } else {
                ReadState::Failed("reservasi berkas bertentangan")
            };
        }
        let result = match self.request_token(cx, key, version) {
            Ok(token) => {
                let result = Self::read_files(cx, token);
                if result == ReadState::PendingRetry {
                    self.pending_requests
                        .insert(key, (version, dst, Retry::new(token, cx.now())));
                }
                result
            }
            Err(reason) => ReadState::Failed(reason),
        };
        if let ReadState::Failed(reason) = &result {
            self.request_failure(cx, key, version, dst, reason);
        }
        result
    }

    fn request_failure(
        &mut self,
        cx: &mut HookCtx<'_>,
        key: RequestKey,
        version: u64,
        dst: DeviceId,
        reason: &str,
    ) {
        if self.announced.get(&key.hub).is_some_and(|(v, t)| {
            *v == version && Some(*t) == self.local_token && cx.clipboard().change_token() == *t
        }) {
            self.status = ClipboardStatus::Failed;
            self.origin = Some(self.me_name());
            self.recipient = Some(self.peer_name(dst));
            file_notice(cx, reason);
        }
    }

    pub fn cancel_request(&mut self, key: RequestKey) {
        self.pending_requests.remove(&key);
    }

    fn retry(cx: &mut HookCtx<'_>, now: Instant, retry: &mut Retry) -> ReadState {
        if now.saturating_duration_since(retry.since) >= FILE_IDLE {
            return ReadState::Failed("waktu baca clipboard sumber habis");
        }
        retry.remaining -= 1;
        match Self::read_files(cx, retry.token) {
            ReadState::PendingRetry if retry.remaining == 0 => {
                ReadState::Failed("clipboard sumber masih sibuk setelah tiga percobaan ulang")
            }
            result => result,
        }
    }

    fn retry_reads(&mut self, cx: &mut HookCtx<'_>, now: Instant) -> Vec<ClipReqK2> {
        let mut out = Vec::new();
        for (id, mut retry) in std::mem::take(&mut self.pending_local) {
            let Some(job) = self.sync().waiting_id(id) else {
                continue;
            };
            match Self::retry(cx, now, &mut retry) {
                ReadState::Ready(paths) => out.push(ClipReqK2::NeedFiles { job, paths }),
                ReadState::Failed(reason) => out.extend(self.fail_start(cx, id, reason)),
                ReadState::PendingRetry => {
                    self.pending_local.insert(id, retry);
                }
            }
        }
        for (key, (version, dst, mut retry)) in std::mem::take(&mut self.pending_requests) {
            let result = match self.request_token(cx, key, version) {
                Ok(t) if t == retry.token => Self::retry(cx, now, &mut retry),
                Ok(_) => ReadState::Failed("salinan sumber berubah"),
                Err(reason) => ReadState::Failed(reason),
            };
            match result {
                ReadState::Ready(paths) => out.push(ClipReqK2::RequestFilesReady(key, paths)),
                ReadState::Failed(reason) => {
                    self.request_failure(cx, key, version, dst, reason);
                    out.push(ClipReqK2::RequestFilesFailed(key, reason));
                }
                ReadState::PendingRetry => {
                    self.pending_requests.insert(key, (version, dst, retry));
                }
            }
        }
        out
    }

    pub fn expects_files(&self, peer: DeviceId, offer: OfferId) -> bool {
        self.sync
            .as_ref()
            .is_some_and(|s| s.expects_files(peer, offer))
    }

    pub fn view(&self) -> ClipboardView {
        ClipboardView {
            paused: self.paused,
            status: self.status,
            origin: self.origin.clone(),
            recipient: self.recipient.clone(),
        }
    }
}

fn file_notice(cx: &mut HookCtx<'_>, reason: &str) {
    cx.emit(EngineEvent::Notice {
        code: codes::NOT_AVAILABLE,
        message: format!("Berkas clipboard: {reason}"),
    });
}

fn send_notice(e: SendError) -> EngineEvent {
    let (code, message) = match e {
        SendError::NotController => (
            codes::NOT_CONTROLLER,
            "hanya pengendali yang dapat mengirim clipboard",
        ),
        SendError::UnknownPeer => (codes::UNKNOWN_PEER, "perangkat tujuan tidak dikenal"),
        SendError::Permission => (
            codes::NOT_PERMITTED,
            "izin clipboard tidak mengizinkan pengiriman",
        ),
        SendError::NothingToSend => (
            codes::NOT_AVAILABLE,
            "belum ada isi clipboard untuk dikirim",
        ),
        SendError::Paused => (codes::NOT_AVAILABLE, "clipboard dijeda"),
        SendError::Unsupported => (codes::NOT_AVAILABLE, "tujuan tidak mendukung jenis isi ini"),
    };
    EngineEvent::Notice {
        code,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::api::DataDialer;
    use crate::engine::api::HookHost;
    use crate::engine::api::JobTx;
    use crate::link::{ControlBinding, SendError as LinkSendError};
    use crate::ports::ClipboardBackend;
    use crate::proto::RouteClass;
    use crate::proto::{ClipPayload, Origin};
    use crate::testkit::{ClipHandle, MemoryClipboard};

    const ME: DeviceId = [1; 32];
    const HUB: DeviceId = [2; 32];
    const T1: DeviceId = [3; 32];
    const T2: DeviceId = [4; 32];
    const SECRET: &str = "kata-sandi-rahasia-12345";

    struct TestClipboard {
        inner: MemoryClipboard,
        read_error: Option<io::ErrorKind>,
    }

    impl ClipboardBackend for TestClipboard {
        fn caps(&self) -> crate::ports::ClipCaps {
            self.inner.caps()
        }
        fn change_token(&self) -> u64 {
            self.inner.change_token()
        }
        fn peek(&self) -> io::Result<crate::ports::ClipMeta> {
            self.inner.peek()
        }
        fn read(&self) -> io::Result<crate::ports::ClipRead> {
            if let Some(kind) = self.read_error {
                return Err(kind.into());
            }
            self.inner.read()
        }
        fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
            self.inner.write_text(text, expect)
        }
        fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
            self.inner.write_files(paths, expect)
        }
        fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
            self.inner.clear_if_token(token)
        }
    }

    struct Host {
        clip: TestClipboard,
        sent: Vec<(DeviceId, Message)>,
        events: Vec<EngineEvent>,
        perms: BTreeMap<DeviceId, (Perms, Perms)>,
        focus: FocusView,
        t0: Instant,
    }

    fn all() -> Perms {
        Perms {
            control: true,
            broadcast: true,
            clip_read: true,
            clip_write: true,
            files_send: true,
            files_receive: true,
        }
    }

    impl HookHost for Host {
        fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), LinkSendError> {
            self.sent.push((peer, msg));
            Ok(())
        }
        fn data_dialer(&self, _: DeviceId) -> Option<DataDialer> {
            None
        }
        fn binding(&self, _: DeviceId) -> Option<ControlBinding> {
            None
        }
        fn route_class(&self, _: DeviceId) -> Option<RouteClass> {
            None
        }
        fn emit(&mut self, ev: EngineEvent) {
            self.events.push(ev);
        }
        fn perms(&self, peer: DeviceId) -> Option<(Perms, Perms)> {
            self.perms.get(&peer).copied()
        }
        fn peers(&self) -> Vec<DeviceId> {
            self.perms.keys().copied().collect()
        }
        fn focus(&self) -> FocusView {
            self.focus.clone()
        }
        fn is_controller(&self) -> bool {
            false
        }
        fn lease_active(&self, _: DeviceId) -> bool {
            false
        }
        fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
            &mut self.clip
        }
        fn spawn(&mut self, _: &str, _: Box<dyn FnOnce(JobTx) + Send>) {}
        fn now(&self) -> Instant {
            self.t0
        }
    }

    struct Rig {
        host: Host,
        h: ClipHandle,
        part: ClipPart,
    }

    macro_rules! cx {
        ($r:expr) => {
            &mut HookCtx::new(&mut $r.host)
        };
    }

    /// `hub_peer`: peer adalah hub saya (saya tujuan/sumber). Selain itu saya hub.
    fn rig(hub_peer: bool, focus: FocusView) -> Rig {
        rig_with_clipboard(hub_peer, focus, MemoryClipboard::new())
    }

    fn rig_with_clipboard(hub_peer: bool, focus: FocusView, clip: MemoryClipboard) -> Rig {
        let h = clip.handle();
        let peer = if hub_peer { HUB } else { T1 };
        let mut perms = BTreeMap::new();
        perms.insert(peer, (all(), all()));
        let mut r = Rig {
            host: Host {
                clip: TestClipboard {
                    inner: clip,
                    read_error: None,
                },
                sent: vec![],
                events: vec![],
                perms,
                focus,
                t0: Instant::now(),
            },
            h,
            part: ClipPart::new(ME, "saya".into(), false),
        };
        let s = ClipSession {
            name: "lawan".into(),
            peer_is_controller: hub_peer,
            generation: 1,
        };
        r.part.session_up(cx!(r), peer, s);
        r
    }

    impl Rig {
        fn at(&self, ms: u64) -> Instant {
            self.host.t0 + Duration::from_millis(ms)
        }
        fn tick(&mut self, ms: u64) -> Vec<ClipReq> {
            let now = self.at(ms);
            self.part.tick(cx!(self), now)
        }
        fn msg(&mut self, from: DeviceId, m: Message) -> Vec<ClipReq> {
            self.part.on_message(cx!(self), from, &m)
        }
        fn sent_kinds(&self) -> Vec<&Message> {
            self.host.sent.iter().map(|(_, m)| m).collect()
        }
    }

    fn offer_text(version: u64, explicit: bool, text: &str) -> Message {
        Message::ClipOffer {
            version,
            origin: Origin {
                id: [9; 32],
                name: "asal-b".into(),
            },
            explicit,
            payload: ClipPayload::Text(text.into()),
        }
    }

    fn offer_files(version: u64, explicit: bool, offer: OfferId) -> Message {
        Message::ClipOffer {
            version,
            origin: Origin {
                id: [9; 32],
                name: "asal-b".into(),
            },
            explicit,
            payload: ClipPayload::Files { offer },
        }
    }

    #[test]
    fn polling_announces_and_respects_interval() {
        let mut r = rig(true, FocusView::Local);
        r.tick(0);
        let peeks = r.h.peek_count();
        r.h.external_set_text(SECRET);
        r.tick(100); // < 250 ms: tidak mengintip
        assert_eq!(r.h.peek_count(), peeks);
        assert!(r.sent_kinds().is_empty());
        r.tick(300);
        assert!(matches!(
            r.sent_kinds()[..],
            [Message::ClipAnnounce { version: 1, .. }]
        ));
        assert_eq!(r.host.sent[0].0, HUB);
        // ClipFetch -> ClipData
        r.msg(HUB, Message::ClipFetch { version: 1 });
        assert!(r
            .sent_kinds()
            .iter()
            .any(|m| matches!(m, Message::ClipData { text, .. } if text == SECRET)));
    }

    #[test]
    fn secret_text_never_reaches_events_or_debug() {
        let mut r = rig(true, FocusView::Local);
        r.h.external_set_text(SECRET);
        r.tick(300);
        r.msg(HUB, Message::ClipFetch { version: 1 });
        r.msg(HUB, offer_text(1, true, SECRET));
        assert!(!format!("{:?}", r.host.events).contains(SECRET));
        let v = format!("{:?}", r.part.view());
        assert!(!v.contains(SECRET));
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: [7; 32] });
        assert!(!format!("{:?}", r.host.events).contains(SECRET));
    }

    #[test]
    fn explicit_offer_without_lease_is_written_and_view_filled() {
        let mut r = rig(true, FocusView::Local);
        r.msg(HUB, offer_text(1, true, "halo"));
        assert_eq!(r.h.content(), ClipContent::Text("halo".into()));
        assert!(matches!(
            r.host.sent.last().unwrap().1,
            Message::ClipResult {
                version: 1,
                applied: true
            }
        ));
        let v = r.part.view();
        assert_eq!(v.status, ClipboardStatus::Applied);
        let o = v.origin.unwrap();
        assert_eq!((o.device, o.name.as_str()), ([9; 32], "asal-b"));
        assert_eq!(v.recipient.unwrap().device, ME);
    }

    #[test]
    fn implicit_offer_needs_focus_lease() {
        let mut r = rig(true, FocusView::Local);
        r.msg(HUB, offer_text(1, false, "tolak"));
        assert!(r.h.writes().is_empty());
        assert!(matches!(
            r.host.sent.last().unwrap().1,
            Message::ClipResult { applied: false, .. }
        ));
        r.part
            .on_target_lease_changed(cx!(r), Some((HUB, LeasePurpose::Focus)));
        r.msg(HUB, offer_text(2, false, "terima"));
        assert_eq!(r.h.content(), ClipContent::Text("terima".into()));
    }

    #[test]
    fn pause_blocks_triggers_and_updates_view() {
        let mut r = rig(true, FocusView::Local);
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardPause(true));
        assert!(r.part.view().paused);
        r.h.external_set_text("x");
        r.tick(300);
        assert!(r.sent_kinds().is_empty());
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardPause(false));
        assert!(!r.part.view().paused);
        r.h.external_set_text("y");
        r.tick(600);
        assert!(matches!(r.sent_kinds()[..], [Message::ClipAnnounce { .. }]));
    }

    #[test]
    fn broadcast_does_not_auto_send_but_explicit_does() {
        let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
        r.h.external_set_text("siar");
        r.tick(300);
        assert!(r.sent_kinds().is_empty());
        assert_eq!(r.h.read_count(), 0);
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.host.sent.last().unwrap(),
            (T1, Message::ClipOffer { explicit: true, .. })
        ));
        let v = r.part.view();
        assert_eq!(v.recipient.unwrap().device, T1);
        let o = v.origin.unwrap();
        assert_eq!((o.device, o.name.as_str()), (ME, "saya"));
        assert_eq!(v.status, ClipboardStatus::Sending);
        let Message::ClipOffer { version, .. } = r.host.sent.last().unwrap().1 else {
            unreachable!()
        };
        r.msg(
            T1,
            Message::ClipResult {
                version: version + 1,
                applied: true,
            },
        );
        assert_eq!(r.part.view().status, ClipboardStatus::Sending);
        r.msg(
            T1,
            Message::ClipResult {
                version,
                applied: true,
            },
        );
        assert_eq!(r.part.view().status, ClipboardStatus::Applied);
        r.msg(
            T1,
            Message::ClipResult {
                version,
                applied: false,
            },
        );
        assert_eq!(r.part.view().status, ClipboardStatus::Applied);
    }

    #[test]
    fn startup_clipboard_is_only_sent_when_requested() {
        let mut r = rig_with_clipboard(false, FocusView::Local, MemoryClipboard::with_text("awal"));
        r.part.on_focus_changed(cx!(r), FocusView::Peer(T1));
        r.tick(300);
        assert!(r.host.sent.is_empty());
        assert_eq!(r.h.read_count(), 0);

        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.sent_kinds().as_slice(),
            [Message::ClipOffer { explicit: true, payload: ClipPayload::Text(text), .. }] if text == "awal"
        ));
    }

    #[test]
    fn focus_change_sends_the_copy_made_before_next_poll() {
        let mut r = rig(false, FocusView::Local);
        r.h.external_set_text("lama");
        r.tick(300);
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        r.host.sent.clear();

        r.h.external_set_text("baru");
        r.part.on_focus_changed(cx!(r), FocusView::Peer(T1));
        assert!(matches!(
            r.sent_kinds().as_slice(),
            [Message::ClipOffer { explicit: false, payload: ClipPayload::Text(text), .. }] if text == "baru"
        ));
    }

    #[test]
    fn hub_send_error_is_a_notice_with_known_code() {
        let mut r = rig(false, FocusView::Local);
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.host.events[..],
            [EngineEvent::Notice {
                code: "belum_tersedia",
                ..
            }]
        ));
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    }

    fn waiting_for_t1() -> (Rig, u64) {
        let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
        r.h.external_set_text("pertama");
        r.tick(300);
        r.part
            .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        let Some((T1, Message::ClipOffer { version, .. })) = r.host.sent.last() else {
            panic!("tawaran ke T1");
        };
        let version = *version;
        assert_eq!(r.part.view().status, ClipboardStatus::Sending);
        (r, version)
    }

    #[test]
    fn late_clip_result_preserves_new_local_copy_status() {
        for applied in [false, true] {
            for (text, expected) in [
                ("baru".to_string(), ClipboardStatus::Idle),
                (
                    "b".repeat(crate::proto::MAX_CLIP_TEXT_BYTES + 1),
                    ClipboardStatus::TooLarge,
                ),
            ] {
                let (mut r, version) = waiting_for_t1();
                r.h.external_set_text(&text);
                r.tick(600);
                let latest = r.part.view();
                assert_eq!(latest.status, expected);
                assert!(latest.origin.is_none() && latest.recipient.is_none());
                r.msg(T1, Message::ClipResult { version, applied });
                assert_eq!(r.part.view(), latest);
            }
        }
    }

    fn announce_text_from_t2(r: &mut Rig) {
        r.host.perms.insert(T2, (all(), all()));
        r.part.session_up(
            cx!(r),
            T2,
            ClipSession {
                name: "tujuan kedua".into(),
                peer_is_controller: false,
                generation: 1,
            },
        );
        r.msg(
            T2,
            Message::ClipAnnounce {
                version: 1,
                kind: crate::proto::ClipKind::Text { bytes: 4 },
            },
        );
    }

    #[test]
    fn local_publish_and_forward_waits_for_recipient_ack() {
        for (local_write_fails, applied) in [(false, false), (true, true)] {
            let mut r = rig(false, FocusView::Local);
            announce_text_from_t2(&mut r);
            r.part
                .on_command(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
            r.h.set_fail_io(local_write_fails);
            r.msg(
                T2,
                Message::ClipData {
                    version: 1,
                    text: "baru".into(),
                },
            );
            assert_eq!(
                r.h.content() == ClipContent::Text("baru".into()),
                !local_write_fails
            );
            let view = r.part.view();
            assert_eq!(view.origin.unwrap().device, T2);
            assert_eq!(view.recipient.unwrap().device, T1);
            assert_eq!(view.status, ClipboardStatus::Sending);
            let (T1, Message::ClipOffer { version, .. }) = r.host.sent.last().unwrap() else {
                panic!("tawaran ke T1");
            };
            r.msg(
                T1,
                Message::ClipResult {
                    version: *version,
                    applied,
                },
            );
            let expected = if applied {
                ClipboardStatus::Applied
            } else {
                ClipboardStatus::Failed
            };
            assert_eq!(r.part.view().status, expected);
        }
    }

    #[test]
    fn late_clip_result_preserves_new_fetch_and_publication_route() {
        for applied in [false, true] {
            for after_publish in [false, true] {
                let (mut r, version) = waiting_for_t1();
                announce_text_from_t2(&mut r);
                r.part.on_focus_changed(cx!(r), FocusView::Local);
                if after_publish {
                    r.msg(
                        T2,
                        Message::ClipData {
                            version: 1,
                            text: "baru".into(),
                        },
                    );
                }
                let latest = r.part.view();
                assert_eq!(latest.origin.as_ref().unwrap().device, T2);
                assert_eq!(latest.recipient.as_ref().unwrap().device, ME);
                assert_eq!(
                    latest.status,
                    if after_publish {
                        ClipboardStatus::Applied
                    } else {
                        ClipboardStatus::Receiving
                    }
                );
                r.msg(T1, Message::ClipResult { version, applied });
                assert_eq!(r.part.view(), latest);
            }
        }
    }

    #[test]
    fn losing_the_pending_recipient_finishes_only_its_send() {
        for how in ["disconnect", "revoke", "permission", "unrelated"] {
            let (mut r, version) = waiting_for_t1();
            match how {
                "disconnect" => {
                    r.part.session_down(cx!(r), T1);
                }
                "revoke" => {
                    r.part.revoke(cx!(r), T1);
                }
                "permission" => {
                    r.host.perms.get_mut(&T1).unwrap().1.clip_write = false;
                    r.tick(600);
                }
                _ => {
                    r.part.session_down(cx!(r), [4; 32]);
                }
            }
            let expected = if how == "unrelated" {
                ClipboardStatus::Sending
            } else {
                ClipboardStatus::Failed
            };
            assert_eq!(r.part.view().status, expected, "{how}");
            r.msg(
                T1,
                Message::ClipResult {
                    version,
                    applied: true,
                },
            );
            let expected = if how == "unrelated" {
                ClipboardStatus::Applied
            } else {
                ClipboardStatus::Failed
            };
            assert_eq!(r.part.view().status, expected, "{how}");
        }
    }

    #[test]
    fn marker_from_history_is_new_copy_but_own_echo_and_bounce_are_not() {
        let mut r = rig(true, FocusView::Local);
        r.msg(HUB, offer_text(1, true, "dari-hub"));
        let own = r.h.token();
        // gema tulisan kita sendiri
        r.tick(300);
        assert_eq!(r.h.token(), own);
        assert!(r
            .sent_kinds()
            .iter()
            .all(|m| matches!(m, Message::ClipResult { .. })));
        // instans lain di host sama menulis (ours, token asing) tepat sesudahnya: tidak memantul
        r.h.external_set_text("tulisan-instans-2");
        r.h.set_ours(true);
        r.tick(600);
        assert!(r
            .sent_kinds()
            .iter()
            .all(|m| !matches!(m, Message::ClipAnnounce { .. })));
        // pengguna menyalin ulang dari riwayat (penanda ours lama) jauh sesudahnya: salinan baru
        r.h.external_set_text("dari-riwayat");
        r.h.set_ours(true);
        r.tick(10_000);
        let Some((HUB, Message::ClipAnnounce { version, .. })) = r.host.sent.last() else {
            panic!("salinan riwayat harus diumumkan");
        };
        let version = *version;
        r.msg(HUB, Message::ClipFetch { version });
        assert!(matches!(
            r.host.sent.last(),
            Some((HUB, Message::ClipData { version: sent, text })) if *sent == version && text == "dari-riwayat"
        ));
    }

    #[test]
    fn changed_token_never_overwrites_local_copy() {
        let mut r = rig(true, FocusView::Local);
        let offer = [5; 16];
        r.msg(HUB, offer_files(1, true, offer));
        assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
        assert!(r.part.expects_files(HUB, offer));
        // salinan lokal baru, polling belum jalan: tulis ber-token harapan usang gagal
        r.h.external_set_text("lokal");
        r.part
            .files_ready(cx!(r), HUB, offer, vec![PathBuf::from("/tmp/a")]);
        assert_eq!(r.h.content(), ClipContent::Text("lokal".into()));
        assert!(r.h.writes().is_empty());
        assert!(matches!(
            r.host.sent.last().unwrap().1,
            Message::ClipResult { applied: false, .. }
        ));
    }

    #[test]
    fn local_copy_cancels_file_publication() {
        let mut r = rig(true, FocusView::Local);
        let offer = [5; 16];
        r.msg(HUB, offer_files(1, true, offer));
        r.h.external_set_text("lokal");
        let reqs = r.tick(300);
        assert!(reqs
            .iter()
            .any(|q| matches!(q, ClipReq::CancelFiles { offer: o, .. } if *o == offer)));
        assert!(!r.part.expects_files(HUB, offer));
        r.part
            .files_ready(cx!(r), HUB, offer, vec![PathBuf::from("/tmp/a")]);
        assert!(r.h.writes().is_empty());
    }

    #[test]
    fn files_ready_writes_files_and_reports_ready() {
        let mut r = rig(true, FocusView::Local);
        let offer = [6; 16];
        r.msg(HUB, offer_files(4, true, offer));
        assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
        let paths = vec![PathBuf::from("/tmp/x"), PathBuf::from("/tmp/y")];
        r.part.files_ready(cx!(r), HUB, offer, paths.clone());
        assert_eq!(r.h.writes(), vec![ClipContent::Files(paths)]);
        assert_eq!(r.part.view().status, ClipboardStatus::Applied);
        assert!(matches!(
            r.host.sent.last().unwrap().1,
            Message::ClipResult {
                version: 4,
                applied: true
            }
        ));
        assert_eq!(r.part.view().origin.unwrap().name, "asal-b");
    }

    #[test]
    fn lease_end_cancels_implicit_file_offer() {
        let mut r = rig(true, FocusView::Local);
        r.part
            .on_target_lease_changed(cx!(r), Some((HUB, LeasePurpose::Focus)));
        let offer = [8; 16];
        r.msg(HUB, offer_files(1, false, offer));
        assert!(r.part.expects_files(HUB, offer));
        let reqs = r.part.on_target_lease_changed(cx!(r), None);
        assert!(reqs
            .iter()
            .any(|q| matches!(q, ClipReq::CancelFiles { offer: o, .. } if *o == offer)));
        assert!(!r.part.expects_files(HUB, offer));
    }

    #[test]
    fn k2_request_retries_only_live_key() {
        let mut r = rig(true, FocusView::Local);
        let paths = vec![PathBuf::from("/tmp/item")];
        r.h.external_set_files(paths.clone());
        r.tick(300);
        let key = RequestKey {
            hub: HUB,
            generation: 1,
            offer: [1; 16],
        };
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        for _ in 0..2 {
            assert_eq!(
                r.part.begin_request(cx!(r), key, 1, T1),
                ReadState::PendingRetry
            );
        }
        assert!(matches!(
            r.part.begin_request(cx!(r), key, 1, T2),
            ReadState::Failed(_)
        ));
        r.part.cancel_request(key);
        r.host.clip.read_error = None;
        let now = r.at(301);
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
        let key = RequestKey {
            offer: [2; 16],
            ..key
        };
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        assert_eq!(
            r.part.begin_request(cx!(r), key, 1, T1),
            ReadState::PendingRetry
        );
        r.host.clip.read_error = None;
        assert!(
            matches!(&r.part.tick_k2(cx!(r),now)[..],[ClipReqK2::RequestFilesReady(k,p)] if *k==key && *p==paths)
        );
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
    }

    #[test]
    fn k2_local_busy_exhausts_then_explicit_retry_succeeds() {
        let mut r = rig(false, FocusView::Peer(T1));
        r.h.external_set_files(vec![PathBuf::from("/tmp/item")]);
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        let now = r.at(300);
        for _ in 0..3 {
            assert!(r.part.tick_k2(cx!(r), now).is_empty());
            assert_eq!(r.part.status, ClipboardStatus::Receiving);
        }
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Failed);
        r.host.clip.read_error = None;
        let reqs = r
            .part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        let [ClipReqK2::NeedFiles { job, .. }] = reqs.as_slice() else {
            panic!()
        };
        assert!(job.explicit && job.id > 1);
        assert!(r.part.reserve(cx!(r), job.id - 1, [5; 16]).is_none());
        r.part.fail_start(cx!(r), job.id - 1, "job lama");
        assert_eq!(r.part.status, ClipboardStatus::Receiving);
        let offer = [6; 16];
        r.part.reserve(cx!(r), job.id, offer).unwrap();
        let key = FileKey::Job(job.id, offer);
        let prog = FileProgress::Preparing {
            entries: 1,
            bytes: 4,
        };
        assert!(!r
            .part
            .file_progress(cx!(r), key, Endpoint::Peer(T1), 2, prog));
        assert!(r
            .part
            .file_progress(cx!(r), key, Endpoint::Peer(T1), 1, prog));
        assert!(!r
            .part
            .file_progress(cx!(r), key, Endpoint::Peer(T1), 1, prog));
        for phase in [FileProgress::Manifest, FileProgress::TransferDone] {
            assert!(r
                .part
                .file_progress(cx!(r), key, Endpoint::Peer(T1), 1, phase));
        }
        assert_eq!(
            r.part
                .file_terminal(cx!(r), key, Endpoint::Peer(T1), 1, Err("gagal"))
                .len(),
            1
        );
        assert!(r
            .part
            .file_terminal(cx!(r), key, Endpoint::Peer(T1), 1, Err("gagal"))
            .is_empty());
    }

    #[test]
    fn k3_missing_file_permission_explains_and_recovers() {
        let mut r = rig(false, FocusView::Peer(T1));
        let mut mine = all();
        mine.files_send = false;
        r.host.perms.insert(T1, (mine, all()));
        r.h.external_set_files(vec![PathBuf::from("/tmp/item")]);
        assert!(r.tick(300).is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Failed);
        assert!(r.host.events.iter().any(
            |e| matches!(e,EngineEvent::Notice {message,..} if message.contains("files_send"))
        ));
        r.host.perms.insert(T1, (all(), all()));
        assert!(matches!(&r.tick(600)[..], [ClipReq::NeedFiles { .. }]));
    }

    #[test]
    fn k2_read_failure_supersedes_receiving_and_focus_cancels_busy_read() {
        let mut r = rig(false, FocusView::Peer(T1));
        r.host.clip.read_error = Some(io::ErrorKind::Other);
        r.h.external_set_files(vec!["/tmp/item".into()]);
        let now = r.at(300);
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Failed);
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        r.h.external_set_files(vec!["/tmp/new".into()]);
        let now = r.at(600);
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Receiving);
        r.part.on_focus_changed_k2(cx!(r), FocusView::Local);
        r.host.clip.read_error = None;
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Idle);
    }

    #[test]
    fn k2_progress_extends_only_current_phase_until_clip_result() {
        let mut r = rig(true, FocusView::Local);
        let offer = [1; 16];
        r.msg(HUB, offer_files(4, true, offer));
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        let leg = Endpoint::Peer(HUB);
        r.host.t0 += Duration::from_secs(59);
        assert!(r.part.file_progress(
            cx!(r),
            key,
            leg,
            1,
            FileProgress::Preparing {
                entries: 2,
                bytes: 1
            }
        ));
        r.host.t0 += Duration::from_secs(59);
        let now = r.host.t0;
        r.part.tick_k2(cx!(r), now);
        assert!(r.part.expects_files(HUB, offer));
        assert!(!r.part.file_progress(
            cx!(r),
            key,
            leg,
            1,
            FileProgress::Preparing {
                entries: 1,
                bytes: 10
            }
        ));
        assert!(r
            .part
            .file_progress(cx!(r), key, leg, 1, FileProgress::Manifest));
        r.host.t0 += Duration::from_secs(120);
        let now = r.host.t0;
        r.part.tick_k2(cx!(r), now);
        assert!(r
            .part
            .file_progress(cx!(r), key, leg, 1, FileProgress::TransferDone));
        r.part
            .file_terminal(cx!(r), key, leg, 2, Ok(vec!["/tmp/stale".into()]));
        assert!(r.h.writes().is_empty());
        r.part
            .file_terminal(cx!(r), key, leg, 1, Ok(vec!["/tmp/verified".into()]));
        assert_eq!(r.h.writes().len(), 1);
        assert_eq!(r.part.status, ClipboardStatus::Applied);
    }

    #[test]
    fn k2_revoked_file_permission_prevents_verified_publication() {
        let mut r = rig(true, FocusView::Local);
        let offer = [4; 16];
        r.msg(HUB, offer_files(1, true, offer));
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        let mut mine = all();
        mine.files_receive = false;
        r.host.perms.insert(HUB, (mine, all()));
        let reqs = r.part.file_terminal(
            cx!(r),
            key,
            Endpoint::Peer(HUB),
            1,
            Ok(vec!["/tmp/item".into()]),
        );
        assert!(matches!(&reqs[..], [ClipReqK2::CancelFiles { .. }]));
        assert!(r.h.writes().is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Failed);
        assert!(r.host.events.iter().any(
            |e| matches!(e,EngineEvent::Notice {message,..} if message.contains("files_receive"))
        ));
    }

    #[test]
    fn k2_idle_file_offer_fails_once() {
        let mut r = rig(true, FocusView::Local);
        let offer = [7; 16];
        r.msg(HUB, offer_files(1, true, offer));
        assert!(r.part.expects_files(HUB, offer));
        let now = r.at(60_000);
        r.part.tick_k2(cx!(r), now);
        r.part.tick_k2(cx!(r), now);
        assert!(!r.part.expects_files(HUB, offer));
        assert_eq!(
            r.host
                .sent
                .iter()
                .filter(|(_, m)| matches!(
                    m,
                    Message::ClipResult {
                        version: 1,
                        applied: false
                    }
                ))
                .count(),
            1
        );
    }

    #[test]
    fn files_failed_answers_hub_and_stops_expecting() {
        let mut r = rig(true, FocusView::Local);
        let offer = [3; 16];
        r.msg(HUB, offer_files(2, true, offer));
        r.part.files_failed(cx!(r), HUB, offer);
        assert!(!r.part.expects_files(HUB, offer));
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        assert!(matches!(
            r.host.sent.last().unwrap().1,
            Message::ClipResult {
                version: 2,
                applied: false
            }
        ));
        r.part
            .files_ready(cx!(r), HUB, offer, vec![PathBuf::from("/tmp/a")]);
        assert!(r.h.writes().is_empty());
    }

    #[test]
    fn hub_local_files_need_files_carries_local_paths() {
        let mut r = rig(false, FocusView::Peer(T1));
        let paths = vec![PathBuf::from("/tmp/p1")];
        r.h.external_set_files(paths.clone());
        let reqs = r.tick(300);
        match &reqs[..] {
            [ClipReq::NeedFiles {
                source: Endpoint::Local,
                dst: Endpoint::Peer(T1),
                paths: p,
                ..
            }] => assert_eq!(p, &paths),
            other => panic!("tak terduga: {other:?}"),
        }
    }

    #[test]
    fn permission_revoked_is_picked_up_without_permschanged() {
        let mut r = rig(true, FocusView::Local);
        let mut p = all();
        p.clip_write = false;
        r.host.perms.insert(HUB, (p, all()));
        r.msg(HUB, offer_text(1, true, "tolak"));
        assert!(r.h.writes().is_empty());
    }

    #[test]
    fn files_for_request_matches_version_and_token() {
        let mut r = rig(true, FocusView::Local);
        r.tick(0);
        let paths = vec![PathBuf::from("/tmp/req1")];
        r.h.external_set_files(paths.clone());
        r.tick(300);
        let version = r
            .host
            .sent
            .iter()
            .find_map(|(_, m)| match m {
                Message::ClipAnnounce { version, .. } => Some(*version),
                _ => None,
            })
            .expect("pengumuman berkas");
        assert_eq!(r.part.files_for_request(cx!(r), version), Some(paths));
        assert_eq!(r.part.files_for_request(cx!(r), version + 1), None);
        // Salinan lokal baru: versi lama tidak lagi dilayani.
        r.h.external_set_text("lain");
        r.tick(600);
        assert_eq!(r.part.files_for_request(cx!(r), version), None);
    }
}
