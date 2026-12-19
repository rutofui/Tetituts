//! Bagian clipboard subsistem berbagi: `ClipSync` + pemantau
//! clipboard (polling token 250 ms lewat `peek`) + tulis clipboard OS dengan token
//! harapan. Tanpa I/O jaringan/disk di thread engine.
//!
//! Catatan perilaku:
//! - `ClipSync` dibuat malas pada panggilan pertama (butuh `cx.clipboard().caps()`).
//! - Format clipboard dan dukungan mesh mengikuti negosiasi setiap sesi.
//! - Izin peer dibaca ulang dari `cx.perms` tiap panggilan (PermsChanged tidak sampai
//!   ke kait, TIKET T3) lalu diteruskan sebagai `peer_updated`.
//! - Penanda `ours` dari adaptor hanya dipercaya untuk token tulisan terakhir kita
//!   (lihat `FOREIGN_OURS_QUIET`).
//! - Teks clipboard tidak pernah masuk log/Notice/galat.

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
pub(crate) enum ClipReqK2 {
    NeedFiles { job: FileJob, paths: Vec<PathBuf> },
    CancelFiles { peer: Endpoint, offer: OfferId },
    RequestFilesReady(RequestKey, Vec<PathBuf>),
    RequestFilesFailed(RequestKey, &'static str),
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
    pub caps: Caps,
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
    /// Token yang kegagalan bacanya sudah diberitahukan (satu Notice per salinan).
    read_fail_token: Option<u64>,
    written_offer: Option<OfferId>,
    quiet_until: Option<Instant>,
    status: ClipboardStatus,
    origin: Option<PeerName>,
    recipient: Option<PeerName>,
    /// Jalur berkas siap tulis per tawaran (dari `files_ready`).
    files: BTreeMap<OfferId, Vec<PathBuf>>,
    last_denial: BTreeMap<Endpoint, PermissionIssue>,
    /// (versi `ClipAnnounce`, token salinan lokal) terakhir yang kita umumkan: dasar
    /// pencocokan `TransferRequest` hub.
    announced: BTreeMap<DeviceId, (u64, u64)>,
    pending_requests: BTreeMap<RequestKey, (u64, DeviceId, Retry)>,
    pending_local: BTreeMap<u64, Retry>,
    pending_text: Option<(u64, Retry)>,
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
            pending_text: None,
            write_token: None,
            read_fail_token: None,
            written_offer: None,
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
        let caps = cx.clipboard().caps();
        if let Some(sync) = self.sync.as_mut() {
            sync.set_caps(caps);
            return;
        }
        let mut s = ClipSync::new(self.me, self.name.clone(), caps);
        let env = Self::env(cx);
        self.initial_token = Some(env.token);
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

    pub(super) fn rename_peer(&mut self, peer: DeviceId, name: &str) {
        if let Some(record) = self.peers.get_mut(&peer) {
            name.clone_into(&mut record.name);
        }
        if let Some(sync) = self.sync.as_mut() {
            sync.rename_peer(peer, name);
        }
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

    /// Baca ulang izin peer; teruskan perubahan ke `ClipSync`.
    fn refresh_perms(&mut self, cx: &mut HookCtx<'_>) -> Vec<ClipReqK2> {
        // Dipanggil di awal setiap pintu masuk: peran pengendali ikut disegarkan.
        self.ensure(cx);
        let controller = cx.is_controller();
        self.sync().set_controller(controller);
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
                    let pending = match &msg {
                        Message::ClipOffer {
                            payload, version, ..
                        } => Some((
                            *version,
                            match payload {
                                crate::proto::ClipPayload::Files { offer } => Some(*offer),
                                crate::proto::ClipPayload::Text(_) => None,
                            },
                        )),
                        _ => None,
                    };
                    match cx.send(to, msg) {
                        Ok(()) => {
                            if let Some(a) = announcement {
                                self.announced.insert(to, a);
                            }
                        }
                        Err(_) => {
                            if let Some((version, file)) = pending {
                                let result = Message::ClipResult {
                                    version,
                                    applied: false,
                                };
                                let env = Self::env(cx);
                                q.extend(self.sync().on_message(to, &result, env));
                                let Some(offer) = file else { continue };
                                reqs.push(ClipReqK2::CancelFiles {
                                    peer: Endpoint::Peer(to),
                                    offer,
                                });
                                file_notice(
                                    cx,
                                    "Could not send the clipboard offer to the destination",
                                );
                            }
                        }
                    }
                }
                Output::ReadLocal { version } => {
                    let previous = self.pending_text.take().filter(|(v, _)| *v == version);
                    let read = cx.clipboard().read();
                    let env = Self::env(cx);
                    let outs = match read {
                        Ok(mut read) if read.token == env.token => {
                            if Some(read.token) == self.local_token {
                                // Pemantau sudah menerima token ini sebagai salinan pengguna.
                                read.ours = false;
                            }
                            self.sync().on_local_read(version, read, env)
                        }
                        Ok(_) => self.sync().on_local_read_failed(version, env),
                        Err(e) => {
                            if e.kind() == io::ErrorKind::WouldBlock
                                && self.sync().needs_text_read(version, env.token)
                            {
                                let mut retry = previous.map_or_else(
                                    || Retry::new(env.token, env.now),
                                    |(_, retry)| retry,
                                );
                                if retry.remaining > 0 {
                                    retry.remaining -= 1;
                                    self.pending_text = Some((version, retry));
                                    continue;
                                }
                            }
                            // Beberapa peer bisa meminta salinan yang sama.
                            if self.read_fail_token.replace(env.token) != Some(env.token) {
                                cx.emit(EngineEvent::Notice {
                                    code: codes::NOT_AVAILABLE,
                                    message: if e.kind() == io::ErrorKind::PermissionDenied {
                                        "The operating system denied read access to the clipboard."
                                    } else {
                                        "Could not read the local clipboard."
                                    }
                                    .to_owned(),
                                });
                            }
                            self.sync().on_local_read_failed(version, env)
                        }
                    };
                    q.extend(outs);
                }
                Output::Publish(p) => {
                    let result = self.write(cx, &p.payload, p.expect_token);
                    if let Ok(t) = result {
                        self.write_token = Some(t);
                        self.written_offer = match p.payload {
                            crate::clipboard::Payload::Files(offer) => Some(offer),
                            crate::clipboard::Payload::Text(_) => None,
                        };
                        self.quiet_until = Some(cx.now() + FOREIGN_OURS_QUIET);
                    }
                    if !matches!(result, Err(PublishFailure::Busy)) {
                        if let crate::clipboard::Payload::Files(offer) = &p.payload {
                            self.files.remove(offer);
                        }
                    }
                    // Isi dari pengendali bisa berupa terusan; asalnya sudah dicatat dari
                    // tawarannya. Selain itu asalnya adalah peer sumber itu sendiri.
                    if self
                        .peers
                        .get(&p.source)
                        .is_some_and(|r| r.role != Role::Controller)
                    {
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
                    // A cancelled staging operation has no later file result.
                    // Keep the current route if another operation took over.
                    if self.status == ClipboardStatus::Receiving
                        && !self.sync().has_pending_receive()
                    {
                        self.status = ClipboardStatus::Idle;
                        self.origin = None;
                        self.recipient = None;
                    }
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
                    if s == SyncStatus::Idle {
                        self.origin = None;
                        self.recipient = None;
                    }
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
            let kind = if issue.files { "files" } else { "text" };
            cx.emit(EngineEvent::Notice {
                code: codes::NOT_PERMITTED,
                message: format!(
                    "Clipboard {kind}: {}. Check permissions in Workspace → Devices.",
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
            return ReadState::Failed("The source clipboard content changed");
        }
        let r = match cx.clipboard().read() {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return ReadState::PendingRetry,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return ReadState::Failed(
                    "The operating system denied read access to the source clipboard",
                )
            }
            Err(_) => return ReadState::Failed("Could not read files from the source clipboard"),
        };
        if r.token != token || cx.clipboard().change_token() != token {
            return ReadState::Failed("The source clipboard content changed");
        }
        if r.sensitive {
            return ReadState::Failed("The source clipboard contains sensitive content");
        }
        match r.content {
            ClipContent::Files(paths) if !paths.is_empty() => ReadState::Ready(paths),
            _ => ReadState::Failed("The source clipboard contains no files"),
        }
    }

    pub fn reserve(
        &mut self,
        cx: &mut HookCtx<'_>,
        id: u64,
        offer: OfferId,
    ) -> Option<Vec<ClipReqK2>> {
        let job = self.sync().waiting_id(id)?;
        Some(self.drive(cx, |s, env| {
            s.files_offered(job.dst, job.source, job.version, offer, env)
        }))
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

    pub fn publication_pending(&self, offer: OfferId) -> bool {
        self.sync
            .as_ref()
            .is_some_and(|s| s.has_inflight_files(offer))
    }

    pub fn cache_in_use(&self, offer: OfferId, os_token: u64) -> bool {
        self.publication_pending(offer)
            || (self.written_offer == Some(offer) && self.write_token == Some(os_token))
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
                if self.sync().staging_offer(key, leg, generation).is_some() {
                    self.files.insert(offer, paths);
                    reqs.extend(self.drive(cx, |s, env| s.files_ready(peer, offer, env)));
                }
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
            caps: s.caps,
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
                message: "The other device did not accept the clipboard. In Sharing, check read and write permissions on both computers. Make sure both versions of Tetituts support this transfer."
                    .into(),
            });
        }
        reqs.extend(self.run(cx, outs));
        if let Message::ClipOffer { origin, .. } = msg {
            if accepted {
                // Hanya pengendali yang boleh menyebut asal lain (terusan hub).
                let relayed = self
                    .peers
                    .get(&peer)
                    .is_some_and(|r| r.role == Role::Controller);
                self.origin = Some(if relayed {
                    PeerName {
                        device: origin.id,
                        name: origin.name.clone(),
                    }
                } else {
                    self.peer_name(peer)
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
                        self.sync().supersede_send_status();
                        self.status = ClipboardStatus::Failed;
                        self.origin = None;
                        self.recipient = Some(self.peer_name(*peer));
                        cx.emit(EngineEvent::Notice {
                            code: codes::NOT_AVAILABLE,
                            message: "Could not read the local clipboard.".to_owned(),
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
        let resumed = self.paused && !on;
        self.paused = on;
        if on {
            self.announced.clear();
        }
        let reqs = self.drive(cx, |s, env| s.set_paused(on, env));
        if resumed {
            // Seperti isi saat aplikasi mulai: isi yang ada saat jeda berakhir tidak dibagikan
            // otomatis, tetapi boleh diambil lewat perintah Kirim.
            self.initial_token = Some(cx.clipboard().change_token());
            self.seen_token = None;
        }
        reqs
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

    // ------------------------------------------------------------ pemantau

    pub fn tick_k2(&mut self, cx: &mut HookCtx<'_>, now: Instant) -> Vec<ClipReqK2> {
        let mut reqs = self.refresh_perms(cx);
        self.ensure(cx);
        let env = Env {
            now,
            token: cx.clipboard().change_token(),
        };
        let expired = self.sync().expire_files(env);
        if expired.contains(&Output::Status(SyncStatus::Failed)) {
            file_notice(
                cx,
                "No file progress or clipboard publication result was received",
            );
        }
        reqs.extend(self.run(cx, expired));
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
        let held = self.initial_token == Some(meta.token);
        if self.seen_token == Some(meta.token)
            || (held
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
        // Isi tertahan (awal/jeda) yang diminta lewat Kirim tidak disebar ke peer mesh.
        let outs = self.sync().record_local_change(meta, focus_env, !held);
        Ok(self.run(cx, outs))
    }

    // ------------------------------------------------------------ berkas

    pub fn request_token(
        &self,
        cx: &mut HookCtx<'_>,
        key: RequestKey,
        version: u64,
    ) -> Result<u64, &'static str> {
        self.peers
            .get(&key.hub)
            .filter(|p| p.role == Role::Controller && p.generation == key.generation)
            .ok_or("The controller session changed")?;
        if self.paused {
            return Err("Clipboard sharing is paused");
        }
        let (mine, theirs) = cx
            .perms(key.hub)
            .ok_or("The other device's permissions are unavailable")?;
        if !mine.clip_read {
            return Err("The source needs clipboard read permission");
        }
        if !mine.files_send {
            return Err("The source needs permission to send files");
        }
        if !theirs.clip_write {
            return Err("The controller needs clipboard write permission");
        }
        if !theirs.files_receive {
            return Err("The controller needs permission to receive files");
        }
        self.announced
            .get(&key.hub)
            .filter(|(v, t)| {
                *v == version && Some(*t) == self.local_token && cx.clipboard().change_token() == *t
            })
            .map(|(_, t)| *t)
            .ok_or("The source clipboard version changed")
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
                ReadState::Failed("File reservations conflict")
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
            return ReadState::Failed("Reading the source clipboard timed out");
        }
        retry.remaining -= 1;
        match Self::read_files(cx, retry.token) {
            ReadState::PendingRetry if retry.remaining == 0 => {
                ReadState::Failed("The source clipboard is still busy after three retries")
            }
            result => result,
        }
    }

    fn retry_reads(&mut self, cx: &mut HookCtx<'_>, now: Instant) -> Vec<ClipReqK2> {
        let mut out = Vec::new();
        if let Some((version, retry)) = self.pending_text {
            let env = Env {
                now,
                token: cx.clipboard().change_token(),
            };
            if retry.token == env.token
                && now.saturating_duration_since(retry.since) < crate::clip_sync::FETCH_TIMEOUT
                && self.sync().needs_text_read(version, env.token)
            {
                out.extend(self.run(cx, vec![Output::ReadLocal { version }]));
            } else {
                self.pending_text = None;
                let failed = self.sync().on_local_read_failed(version, env);
                out.extend(self.run(cx, failed));
            }
        }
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
                Ok(_) => ReadState::Failed("The source clipboard content changed"),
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
        message: format!("Clipboard files: {reason}"),
    });
}

fn send_notice(e: SendError) -> EngineEvent {
    let (code, message) = match e {
        SendError::NotController => (
            codes::NOT_CONTROLLER,
            "The other device cannot receive the clipboard from this computer. Update Tetituts on it.",
        ),
        SendError::UnknownPeer => (codes::UNKNOWN_PEER, "The destination device is unknown."),
        SendError::Permission => (
            codes::NOT_PERMITTED,
            "Clipboard permissions do not allow sending.",
        ),
        SendError::NothingToSend => (
            codes::NOT_AVAILABLE,
            "There is no clipboard content to send.",
        ),
        SendError::Paused => (codes::NOT_AVAILABLE, "Clipboard sharing is paused"),
        SendError::Unsupported => (
            codes::NOT_AVAILABLE,
            "The destination does not support this content type.",
        ),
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
        first_peek_busy: std::cell::Cell<bool>,
        replace_during_read: std::cell::Cell<bool>,
        read_error: Option<io::ErrorKind>,
        write_busy: bool,
    }

    impl ClipboardBackend for TestClipboard {
        fn caps(&self) -> crate::ports::ClipCaps {
            self.inner.caps()
        }
        fn change_token(&self) -> u64 {
            self.inner.change_token()
        }
        fn peek(&self) -> io::Result<crate::ports::ClipMeta> {
            if self.first_peek_busy.replace(false) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.inner.peek()
        }
        fn read(&self) -> io::Result<crate::ports::ClipRead> {
            if let Some(kind) = self.read_error {
                return Err(kind.into());
            }
            let mut read = self.inner.read()?;
            if self.replace_during_read.replace(false) {
                let handle = self.inner.handle();
                handle.external_set_text(SECRET);
                handle.set_sensitive(true);
                // Simulasikan isi baru dengan token dan tipe lama dari awal pembacaan.
                read.content = ClipContent::Text(SECRET.into());
            }
            Ok(read)
        }
        fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
            if self.write_busy {
                return Err(ClipWriteError::Io(io::ErrorKind::WouldBlock.into()));
            }
            self.inner.write_text(text, expect)
        }
        fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
            if self.write_busy {
                return Err(ClipWriteError::Io(io::ErrorKind::WouldBlock.into()));
            }
            self.inner.write_files(paths, expect)
        }
        fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
            self.inner.clear_if_token(token)
        }
    }

    struct Host {
        clip: TestClipboard,
        sent: Vec<(DeviceId, Message)>,
        reject_offer: bool,
        events: Vec<EngineEvent>,
        perms: BTreeMap<DeviceId, (Perms, Perms)>,
        focus: FocusView,
        t0: Instant,
        controller: bool,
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
            if self.reject_offer && matches!(msg, Message::ClipOffer { .. }) {
                return Err(LinkSendError::Backpressure);
            }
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
            self.controller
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
        rig_with_startup_peek(hub_peer, focus, clip, false)
    }

    fn rig_with_startup_peek(
        hub_peer: bool,
        focus: FocusView,
        clip: MemoryClipboard,
        first_peek_busy: bool,
    ) -> Rig {
        let h = clip.handle();
        let peer = if hub_peer { HUB } else { T1 };
        let mut perms = BTreeMap::new();
        perms.insert(peer, (all(), all()));
        let mut r = Rig {
            host: Host {
                clip: TestClipboard {
                    inner: clip,
                    first_peek_busy: std::cell::Cell::new(first_peek_busy),
                    replace_during_read: std::cell::Cell::new(false),
                    read_error: None,
                    write_busy: false,
                },
                sent: vec![],
                reject_offer: false,
                events: vec![],
                perms,
                focus,
                t0: Instant::now(),
                controller: !hub_peer,
            },
            h,
            part: ClipPart::new(ME, "saya".into(), false),
        };
        let s = ClipSession {
            name: "lawan".into(),
            peer_is_controller: hub_peer,
            generation: 1,
            caps: Caps::CLIP_TEXT | Caps::CLIP_FILES,
        };
        r.part.session_up_k2(cx!(r), peer, s);
        r
    }

    impl Rig {
        fn at(&self, ms: u64) -> Instant {
            self.host.t0 + Duration::from_millis(ms)
        }
        fn tick(&mut self, ms: u64) -> Vec<ClipReqK2> {
            let now = self.at(ms);
            self.part.tick_k2(cx!(self), now)
        }
        fn msg(&mut self, from: DeviceId, m: Message) -> Vec<ClipReqK2> {
            self.part.on_message_k2(cx!(self), from, &m)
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
    fn text_changed_during_read_is_not_sent_under_previous_token() {
        let mut r = rig(true, FocusView::Local);
        r.h.external_set_text("salinan awal");
        r.tick(300);
        r.host.clip.replace_during_read.set(true);
        r.msg(HUB, Message::ClipFetch { version: 1 });
        assert!(!r
            .sent_kinds()
            .iter()
            .any(|m| matches!(m, Message::ClipData { .. })));

        r.h.external_set_text("salinan berikutnya");
        r.h.set_sensitive(false);
        r.tick(600);
        r.msg(HUB, Message::ClipFetch { version: 2 });
        assert!(matches!(
            r.sent_kinds().last(),
            Some(Message::ClipData { version: 2, text }) if text == "salinan berikutnya"
        ));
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
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: [7; 32] });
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
            .on_target_lease_changed_k2(cx!(r), Some((HUB, LeasePurpose::Focus)));
        r.msg(HUB, offer_text(2, false, "terima"));
        assert_eq!(r.h.content(), ClipContent::Text("terima".into()));
    }

    #[test]
    fn explicit_offer_from_ordinary_peer_applies_and_cannot_forge_origin() {
        // T1 bukan pengendali perangkat ini. Tawaran otomatisnya ditolak, tawaran
        // eksplisitnya diterima, dan asal yang ditampilkan selalu T1 sendiri.
        let mut r = rig(false, FocusView::Local);
        r.msg(T1, offer_text(1, false, "tolak"));
        assert!(r.h.writes().is_empty());
        r.msg(T1, offer_text(2, true, "terima"));
        assert_eq!(r.h.content(), ClipContent::Text("terima".into()));
        assert_eq!(r.part.view().origin.unwrap().device, T1);
    }

    #[test]
    fn pause_blocks_triggers_and_updates_view() {
        let mut r = rig(true, FocusView::Local);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
        assert!(r.part.view().paused);
        r.h.external_set_text("x");
        r.tick(300);
        assert!(r.sent_kinds().is_empty());
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(false));
        assert!(!r.part.view().paused);
        r.h.external_set_text("y");
        r.tick(600);
        assert!(matches!(r.sent_kinds()[..], [Message::ClipAnnounce { .. }]));
    }

    #[test]
    fn copy_made_while_paused_is_only_sent_when_requested() {
        let mut r = rig(false, FocusView::Local);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
        r.h.external_set_text("jeda");
        r.tick(300);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(false));
        r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
        r.tick(600);
        assert!(r.host.sent.is_empty());

        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.sent_kinds().as_slice(),
            [Message::ClipOffer { explicit: true, payload: ClipPayload::Text(text), .. }] if text == "jeda"
        ));
    }

    #[test]
    fn broadcast_does_not_auto_send_but_explicit_does() {
        let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
        r.h.external_set_text("siar");
        r.tick(300);
        assert!(r.sent_kinds().is_empty());
        assert_eq!(r.h.read_count(), 0);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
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
        r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
        r.tick(300);
        assert!(r.host.sent.is_empty());
        assert_eq!(r.h.read_count(), 0);

        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.sent_kinds().as_slice(),
            [Message::ClipOffer { explicit: true, payload: ClipPayload::Text(text), .. }] if text == "awal"
        ));
    }

    #[test]
    fn startup_busy_peek_does_not_share_old_clipboard() {
        let mut r = rig_with_startup_peek(
            false,
            FocusView::Local,
            MemoryClipboard::with_text("awal"),
            true,
        );
        r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
        r.tick(300);
        assert!(r.host.sent.is_empty());
        assert_eq!(r.h.read_count(), 0);

        r.h.external_set_text("baru");
        r.tick(600);
        assert!(matches!(
            r.sent_kinds().as_slice(),
            [Message::ClipOffer { explicit: false, payload: ClipPayload::Text(text), .. }] if text == "baru"
        ));
    }

    #[test]
    fn focus_change_sends_the_copy_made_before_next_poll() {
        let mut r = rig(false, FocusView::Local);
        r.h.external_set_text("lama");
        r.tick(300);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        r.host.sent.clear();

        r.h.external_set_text("baru");
        r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
        assert!(matches!(
            r.sent_kinds().as_slice(),
            [Message::ClipOffer { explicit: false, payload: ClipPayload::Text(text), .. }] if text == "baru"
        ));
    }

    #[test]
    fn hub_send_error_is_a_notice_with_known_code() {
        let mut r = rig(false, FocusView::Local);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.host.events[..],
            [EngineEvent::Notice {
                code: "belum_tersedia",
                ..
            }]
        ));
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    }

    #[test]
    fn text_offer_backpressure_fails_without_retrying() {
        let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
        r.host.reject_offer = true;
        r.h.external_set_text("one copy");
        r.tick(300);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        r.host.reject_offer = false;
        r.tick(90_000);
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        assert!(!r
            .sent_kinds()
            .iter()
            .any(|m| matches!(m, Message::ClipOffer { .. })));
    }

    #[test]
    fn timeout_is_unconfirmed_and_late_results_do_not_retry_or_overwrite() {
        let (mut r, version) = waiting_for_t1();
        let before = r.host.sent.len();
        r.tick(59_999);
        assert_eq!(r.part.view().status, ClipboardStatus::Sending);
        r.tick(60_000);
        assert_eq!(r.part.view().status, ClipboardStatus::Unconfirmed);
        r.msg(
            T1,
            Message::ClipResult {
                version,
                applied: true,
            },
        );
        assert_eq!(r.part.view().status, ClipboardStatus::Unconfirmed);
        assert_eq!(r.host.sent.len(), before);
        let (mut r, version) = waiting_for_t1();
        r.host.t0 += Duration::from_secs(60);
        r.msg(
            T1,
            Message::ClipResult {
                version,
                applied: false,
            },
        );
        assert_eq!(r.part.view().status, ClipboardStatus::Unconfirmed);
    }

    #[test]
    fn old_text_result_cannot_confirm_new_offer_after_reconnect() {
        let (mut r, old) = waiting_for_t1();
        r.part.session_down_k2(cx!(r), T1);
        r.part.session_up_k2(
            cx!(r),
            T1,
            ClipSession {
                name: "lawan".into(),
                peer_is_controller: false,
                generation: 2,
                caps: Caps::CLIP_TEXT | Caps::CLIP_FILES,
            },
        );
        r.h.external_set_text("new");
        r.tick(600);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        let Some((T1, Message::ClipOffer { version, .. })) = r.host.sent.last() else {
            panic!()
        };
        let version = *version;
        assert_ne!(version, old);
        r.msg(
            T1,
            Message::ClipResult {
                version: old,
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
    }

    #[test]
    fn new_explicit_send_with_failed_peek_owns_status_even_after_old_result_or_timeout() {
        for result in [Some(true), Some(false), None] {
            let (mut r, version) = waiting_for_t1();
            r.host.clip.first_peek_busy.set(true);
            r.part
                .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T2 });
            let failed = r.part.view();
            assert_eq!(failed.status, ClipboardStatus::Failed);
            assert_eq!(failed.recipient.as_ref().unwrap().device, T2);
            if let Some(applied) = result {
                r.msg(T1, Message::ClipResult { version, applied });
            }
            r.tick(61_000);
            assert_eq!(r.part.view(), failed);
        }
    }

    #[test]
    fn rejected_clipboard_gives_permission_advice_without_requiring_control() {
        let (mut r, version) = waiting_for_t1();
        r.msg(
            T1,
            Message::ClipResult {
                version,
                applied: false,
            },
        );
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        assert!(r.host.events.iter().any(
            |e| matches!(e, EngineEvent::Notice { message, .. } if message.contains("read and write permissions")
                && !message.to_lowercase().contains("control"))
        ));
    }

    fn waiting_for_t1() -> (Rig, u64) {
        let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
        r.h.external_set_text("pertama");
        r.tick(300);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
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

    fn announce_text_from_t2(r: &mut Rig, mesh: bool) {
        r.host.perms.insert(T2, (all(), all()));
        r.part.session_up_k2(
            cx!(r),
            T2,
            ClipSession {
                name: "tujuan kedua".into(),
                peer_is_controller: false,
                generation: 1,
                caps: Caps::CLIP_TEXT | if mesh { Caps::CLIP_MESH } else { Caps::empty() },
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
    fn busy_text_read_recovers_once_for_explicit_send_and_remote_fetch() {
        for remote_fetch in [false, true] {
            let mut r = rig(remote_fetch, FocusView::Local);
            r.h.external_set_text("copy");
            r.tick(300);
            r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
            if remote_fetch {
                r.msg(HUB, Message::ClipFetch { version: 1 });
            } else {
                r.part
                    .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
            }
            r.tick(350);
            r.host.clip.read_error = None;
            r.tick(400);
            r.tick(450);
            assert_eq!(r.h.read_count(), 1);
            assert!(r.host.events.is_empty());
            if remote_fetch {
                assert!(
                    matches!(r.host.sent.last(), Some((HUB, Message::ClipData { text, .. })) if text == "copy")
                );
            } else {
                assert!(matches!(
                    r.host.sent.last(),
                    Some((T1, Message::ClipOffer { explicit: true, .. }))
                ));
            }
        }
    }

    #[test]
    fn busy_text_read_stops_on_new_copy_pause_revocation_or_timeout() {
        for stop in 0..4 {
            let mut r = rig(true, FocusView::Local);
            r.h.external_set_text("original");
            r.tick(300);
            r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
            r.msg(HUB, Message::ClipFetch { version: 1 });
            r.host.clip.read_error = None;
            match stop {
                0 => {
                    r.h.external_set_text("replacement");
                }
                1 => {
                    r.part
                        .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
                }
                2 => r.host.perms.get_mut(&HUB).unwrap().0.clip_read = false,
                _ => {}
            }
            r.tick(if stop == 3 { 6000 } else { 350 });
            assert_eq!(r.h.read_count(), 0);
            assert!(r.part.pending_text.is_none());
            assert!(!r
                .sent_kinds()
                .iter()
                .any(|msg| matches!(msg, Message::ClipData { .. })));
        }
    }

    #[test]
    fn busy_text_read_exhausts_retries_then_allows_manual_retry() {
        let mut r = rig(false, FocusView::Local);
        r.h.external_set_text("original");
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        let send = EngineCommand::ClipboardSend { peer: T1 };
        r.part.on_command_k2(cx!(r), &send);
        for time in [50, 100, 150, 200] {
            r.tick(time);
        }
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        assert_eq!(r.host.events.len(), 1);
        assert!(r.host.sent.is_empty());
        r.host.clip.read_error = None;
        r.part.on_command_k2(cx!(r), &send);
        assert_eq!(r.part.view().status, ClipboardStatus::Sending);
    }

    #[test]
    fn clipboard_regression_legacy_fetch_response_does_not_wait_for_a_result() {
        let mut r = rig(true, FocusView::Local);
        r.h.external_set_text("local");
        r.tick(300);
        r.msg(HUB, Message::ClipFetch { version: 1 });
        assert!(matches!(
            r.host.sent.last(),
            Some((HUB, Message::ClipData { .. }))
        ));
        assert_eq!(r.part.view().status, ClipboardStatus::Idle);
    }

    #[test]
    fn clipboard_regression_pause_or_permission_loss_ends_fetch_and_discards_reply() {
        for pause in [true, false] {
            let mut r = rig(false, FocusView::Local);
            announce_text_from_t2(&mut r, true);
            if pause {
                r.part
                    .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
                r.part
                    .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(false));
                assert_eq!(r.part.view().status, ClipboardStatus::Idle);
                assert!(r.part.view().origin.is_none());
            } else {
                r.host.perms.get_mut(&T2).unwrap().0.clip_write = false;
                r.tick(1);
                assert_eq!(r.part.view().status, ClipboardStatus::Failed);
            }
            r.msg(
                T2,
                Message::ClipData {
                    version: 1,
                    text: "late".into(),
                },
            );
            assert!(r.h.writes().is_empty());
        }
    }

    #[test]
    fn clipboard_regression_local_format_changes_do_not_require_restart() {
        let mut r = rig(true, FocusView::Local);
        r.h.set_caps(crate::ports::ClipCaps::default());
        r.msg(HUB, offer_text(1, true, "unsupported"));
        assert!(r.h.writes().is_empty());
        r.h.set_caps(crate::ports::ClipCaps {
            text: true,
            files: false,
        });
        r.msg(HUB, offer_text(2, true, "supported"));
        assert_eq!(r.h.content(), ClipContent::Text("supported".into()));
    }

    #[test]
    fn remote_fetch_survives_our_own_busy_retry_but_not_a_subsequent_local_edit() {
        for edit in [false, true] {
            let mut r = rig(false, FocusView::Local);
            r.host.clip.write_busy = true;
            r.msg(T1, offer_text(1, true, "older"));
            announce_text_from_t2(&mut r, true);
            r.host.clip.write_busy = false;
            r.tick(300);
            assert_eq!(r.h.content(), ClipContent::Text("older".into()));
            if edit {
                r.h.external_set_text("local");
            }
            r.msg(
                T2,
                Message::ClipData {
                    version: 1,
                    text: "next".into(),
                },
            );
            assert_eq!(
                r.h.content(),
                ClipContent::Text(if edit { "local" } else { "next" }.into())
            );
        }
    }

    #[test]
    fn clipboard_regression_new_local_copy_wins_during_remote_fetch_before_poll() {
        for mesh in [false, true] {
            let mut r = rig(false, FocusView::Local);
            r.tick(0);
            announce_text_from_t2(&mut r, mesh);
            assert!(matches!(
                r.host.sent.last(),
                Some((T2, Message::ClipFetch { .. }))
            ));
            r.h.external_set_text("local edit");
            r.msg(
                T2,
                Message::ClipData {
                    version: 1,
                    text: "late".into(),
                },
            );
            assert_eq!(r.h.content(), ClipContent::Text("local edit".into()));
            assert!(r.h.writes().is_empty());
            r.tick(300);
            r.part
                .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
            assert!(matches!(
                r.host.sent.last(),
                Some((T1, Message::ClipOffer { payload: ClipPayload::Text(text), .. })) if text == "local edit"
            ));
        }
    }

    #[test]
    fn clipboard_regression_sensitive_marker_invalidates_cached_local_text() {
        let (mut r, _) = waiting_for_t1();
        let sent = r.host.sent.len();
        r.h.set_sensitive(true);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert_eq!(r.host.sent.len(), sent);
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        r.h.external_set_text("shareable");
        r.h.set_sensitive(false);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.host.sent.last(),
            Some((T1, Message::ClipOffer { payload: ClipPayload::Text(text), .. })) if text == "shareable"
        ));
    }

    #[test]
    fn clipboard_regression_disconnected_source_cannot_leave_receiving_stuck() {
        let mut r = rig(false, FocusView::Local);
        announce_text_from_t2(&mut r, true);
        assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
        r.part.session_down_k2(cx!(r), T2);
        r.tick(10_000);
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    }

    #[test]
    fn busy_mesh_retry_keeps_its_local_status_after_relay_rejection_or_timeout() {
        for reject in [true, false] {
            let mut r = rig(false, FocusView::Peer(T1));
            announce_text_from_t2(&mut r, true);
            r.host.clip.write_busy = true;
            r.msg(
                T2,
                Message::ClipData {
                    version: 1,
                    text: "baru".into(),
                },
            );
            let Some(&(T1, Message::ClipOffer { version, .. })) = r.host.sent.last() else {
                panic!("expected a relay to T1");
            };
            assert_eq!(r.part.view().status, ClipboardStatus::Sending);

            r.host.clip.write_busy = false;
            r.tick(300);
            assert_eq!(r.h.content(), ClipContent::Text("baru".into()));
            let local = r.part.view();
            assert_eq!(local.origin.as_ref().unwrap().device, T2);
            assert_eq!(local.recipient.as_ref().unwrap().device, ME);
            assert_eq!(local.status, ClipboardStatus::Applied);
            if reject {
                r.msg(
                    T1,
                    Message::ClipResult {
                        version,
                        applied: false,
                    },
                );
            }
            r.tick(61_000);
            assert_eq!(r.part.view(), local);
            assert!(r.host.events.is_empty());
        }
    }

    #[test]
    fn local_publish_and_forward_waits_for_recipient_ack() {
        for (local_write_fails, applied) in [(false, false), (true, true)] {
            let mut r = rig(false, FocusView::Local);
            announce_text_from_t2(&mut r, false);
            r.part
                .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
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
                announce_text_from_t2(&mut r, false);
                r.part.on_focus_changed_k2(cx!(r), FocusView::Local);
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
                    r.part.session_down_k2(cx!(r), T1);
                }
                "revoke" => {
                    r.part.revoke_k2(cx!(r), T1);
                }
                "permission" => {
                    r.host.perms.get_mut(&T1).unwrap().1.clip_write = false;
                    r.tick(600);
                }
                _ => {
                    r.part.session_down_k2(cx!(r), [4; 32]);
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
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
        assert!(r.part.staging_key(HUB, 1, offer).is_some());
        // salinan lokal baru, polling belum jalan: tulis ber-token harapan usang gagal
        r.h.external_set_text("lokal");
        r.part.file_terminal(
            cx!(r),
            key,
            Endpoint::Peer(HUB),
            1,
            Ok(vec![PathBuf::from("/tmp/a")]),
        );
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
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        r.h.external_set_text("lokal");
        let reqs = r.tick(300);
        assert!(reqs
            .iter()
            .any(|q| matches!(q, ClipReqK2::CancelFiles { offer: o, .. } if *o == offer)));
        assert!(r.part.staging_key(HUB, 1, offer).is_none());
        r.part.file_terminal(
            cx!(r),
            key,
            Endpoint::Peer(HUB),
            1,
            Ok(vec![PathBuf::from("/tmp/a")]),
        );
        assert!(r.h.writes().is_empty());
    }

    #[test]
    fn files_ready_writes_files_and_reports_ready() {
        let mut r = rig(true, FocusView::Local);
        let offer = [6; 16];
        r.msg(HUB, offer_files(4, true, offer));
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
        let paths = vec![PathBuf::from("/tmp/x"), PathBuf::from("/tmp/y")];
        r.part
            .file_terminal(cx!(r), key, Endpoint::Peer(HUB), 1, Ok(paths.clone()));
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
    fn lease_end_cancels_implicit_file_offer_and_rejects_later_implicit_text() {
        let mut r = rig(true, FocusView::Local);
        r.part
            .on_target_lease_changed_k2(cx!(r), Some((HUB, LeasePurpose::Focus)));
        let offer = [8; 16];
        r.msg(HUB, offer_files(1, false, offer));
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        let reqs = r.part.on_target_lease_changed_k2(cx!(r), None);
        assert!(matches!(
            reqs.as_slice(),
            [ClipReqK2::CancelFiles { peer: Endpoint::Peer(HUB), offer: o }] if *o == offer
        ));
        assert!(r.part.staging_key(HUB, 1, offer).is_none());
        assert_eq!(r.part.view().status, ClipboardStatus::Idle);

        r.part.file_terminal(
            cx!(r),
            key,
            Endpoint::Peer(HUB),
            1,
            Ok(vec![PathBuf::from("/tmp/late")]),
        );
        r.msg(HUB, offer_text(2, false, "terlambat"));
        assert!(r.h.writes().is_empty());
        assert_eq!(
            r.host.sent,
            [1, 2].map(|version| (
                HUB,
                Message::ClipResult {
                    version,
                    applied: false
                }
            ))
        );

        // Izin clipboard tetap berlaku untuk kiriman eksplisit dari sesi yang sama.
        r.msg(HUB, offer_text(3, true, "eksplisit"));
        assert_eq!(r.h.content(), ClipContent::Text("eksplisit".into()));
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
            |e| matches!(e,EngineEvent::Notice {message,..} if message.contains("permission to send files"))
        ));
        r.host.perms.insert(T1, (all(), all()));
        assert!(matches!(&r.tick(600)[..], [ClipReqK2::NeedFiles { .. }]));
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
        assert!(r.part.staging_key(HUB, 1, offer).is_some());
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
            |e| matches!(e,EngineEvent::Notice {message,..} if message.contains("permission to receive files"))
        ));
    }

    #[test]
    fn k2_busy_publication_matches_key_and_os_owner() {
        let mut r = rig(true, FocusView::Local);
        let offer = [4; 16];
        let leg = Endpoint::Peer(HUB);
        let paths = vec![PathBuf::from("/tmp/verified")];
        r.msg(HUB, offer_files(1, true, offer));
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        r.host.clip.write_busy = true;
        r.part.file_terminal(cx!(r), key, leg, 1, Ok(paths.clone()));
        assert!(r.part.publication_pending(offer));
        assert!(r.part.cache_in_use(offer, r.h.token()));
        assert!(!r.part.cache_in_use([8; 16], r.h.token()));
        r.part.file_terminal(cx!(r), key, leg, 2, Err("lama"));
        assert!(r.part.publication_pending(offer));
        r.host.clip.write_busy = false;
        let now = r.at(300);
        r.part.tick_k2(cx!(r), now);
        assert!(!r.part.publication_pending(offer));
        assert!(r.part.cache_in_use(offer, r.h.token()));
        r.msg(HUB, offer_text(2, true, "teks"));
        assert!(!r.part.cache_in_use(offer, r.h.token()));
        r.msg(HUB, offer_files(3, true, offer));
        let newer = r.part.staging_key(HUB, 1, offer).unwrap();
        r.host.clip.write_busy = true;
        r.part.file_terminal(cx!(r), newer, leg, 1, Ok(paths));
        r.part.file_terminal(cx!(r), key, leg, 1, Err("lama"));
        assert!(r.part.publication_pending(offer));
        r.h.external_set_text("salinan baru");
        for _ in 0..2 {
            r.part.file_terminal(cx!(r), newer, leg, 1, Err("batal"));
        }
        assert!(!r.part.cache_in_use(offer, r.h.token()));
        r.host.clip.write_busy = false;
        let now = r.at(600);
        r.part.tick_k2(cx!(r), now);
        assert_eq!(r.h.content(), ClipContent::Text("salinan baru".into()));
        assert_eq!(
            r.host
                .sent
                .iter()
                .filter(|(_, m)| matches!(
                    m,
                    Message::ClipResult {
                        version: 3,
                        applied: false
                    }
                ))
                .count(),
            1
        );
    }

    #[test]
    fn k2_new_text_supersedes_busy_text() {
        let mut r = rig(true, FocusView::Local);
        r.host.clip.write_busy = true;
        r.msg(HUB, offer_text(1, true, "lama"));
        r.msg(HUB, offer_text(2, true, "baru"));
        r.host.clip.write_busy = false;
        for ms in [300, 600] {
            let now = r.at(ms);
            r.part.tick_k2(cx!(r), now);
        }
        assert_eq!(r.h.content(), ClipContent::Text("baru".into()));
        let results: Vec<_> = r
            .host
            .sent
            .iter()
            .filter_map(|(peer, m)| match m {
                Message::ClipResult { version, applied } if *peer == HUB => {
                    Some((*version, *applied))
                }
                _ => None,
            })
            .collect();
        assert_eq!(results, [(1, false), (2, true)]);
    }

    #[test]
    fn k2_new_text_supersedes_busy_file_before_late_cancel() {
        let mut r = rig(true, FocusView::Local);
        let offer = [7; 16];
        r.msg(HUB, offer_files(1, true, offer));
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        r.host.clip.write_busy = true;
        r.part.file_terminal(
            cx!(r),
            key,
            Endpoint::Peer(HUB),
            1,
            Ok(vec!["/verified".into()]),
        );
        r.host.clip.write_busy = false;
        r.msg(HUB, offer_text(2, true, "baru"));
        assert!(!r.part.publication_pending(offer));
        let token = r.h.token();
        r.part
            .file_terminal(cx!(r), key, Endpoint::Peer(HUB), 1, Err("lama"));
        r.tick(600);
        assert_eq!(r.h.token(), token);
        assert_eq!(r.part.status, ClipboardStatus::Applied);
        assert_eq!(r.h.content(), ClipContent::Text("baru".into()));
    }

    #[test]
    fn k2_idle_file_offer_fails_once() {
        let mut r = rig(true, FocusView::Local);
        let offer = [7; 16];
        r.msg(HUB, offer_files(1, true, offer));
        assert!(r.part.staging_key(HUB, 1, offer).is_some());
        let now = r.at(60_000);
        r.part.tick_k2(cx!(r), now);
        r.part.tick_k2(cx!(r), now);
        assert!(r.part.staging_key(HUB, 1, offer).is_none());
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
        let key = r.part.staging_key(HUB, 1, offer).unwrap();
        r.part
            .file_terminal(cx!(r), key, Endpoint::Peer(HUB), 1, Err("gagal"));
        assert!(r.part.staging_key(HUB, 1, offer).is_none());
        assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        assert!(matches!(
            r.host.sent.last().unwrap().1,
            Message::ClipResult {
                version: 2,
                applied: false
            }
        ));
        r.part.file_terminal(
            cx!(r),
            key,
            Endpoint::Peer(HUB),
            1,
            Ok(vec![PathBuf::from("/tmp/a")]),
        );
        assert!(r.h.writes().is_empty());
    }

    #[test]
    fn hub_local_files_need_files_carries_local_paths() {
        let mut r = rig(false, FocusView::Peer(T1));
        let paths = vec![PathBuf::from("/tmp/p1")];
        r.h.external_set_files(paths.clone());
        let reqs = r.tick(300);
        match &reqs[..] {
            [ClipReqK2::NeedFiles {
                job:
                    FileJob {
                        source: Endpoint::Local,
                        dst: Endpoint::Peer(T1),
                        ..
                    },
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
        let key = RequestKey {
            hub: HUB,
            generation: 1,
            offer: [1; 16],
        };
        assert_eq!(
            r.part.begin_request(cx!(r), key, version, T1),
            ReadState::Ready(paths)
        );
        assert!(matches!(
            r.part.begin_request(cx!(r), key, version + 1, T1),
            ReadState::Failed(_)
        ));
        // Salinan lokal baru: versi lama tidak lagi dilayani.
        r.h.external_set_text("lain");
        r.tick(600);
        assert!(matches!(
            r.part.begin_request(cx!(r), key, version, T1),
            ReadState::Failed(_)
        ));
    }
}
