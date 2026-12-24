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
                    if !(m.clip_read && t.clip_write && m.files_send && t.files_receive) {
                        // An old file request must not become valid again after a regrant.
                        self.announced.remove(p);
                    }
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
                    "Clipboard {kind}: {}. Check permissions in Workspace → Devices, then copy again.",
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

    pub(super) fn update_caps_k2(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        caps: Caps,
    ) -> Vec<ClipReqK2> {
        if !caps.contains(Caps::CLIP_FILES) {
            self.forget_files(peer);
        }
        self.drive(cx, |sync, env| sync.update_peer_caps(peer, caps, env))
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
            self.status = ClipboardStatus::Idle;
            self.origin = None;
            self.recipient = None;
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
        let outs = self
            .sync()
            .tick_with_progress(env, |peer, version| cx.last_clip_part(peer, version));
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
        // Paused content stays local. On resume set_paused records a
        // fresh token so it can only be sent by an explicit user action.
        if self.paused {
            return Ok(Vec::new());
        }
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
mod tests;
