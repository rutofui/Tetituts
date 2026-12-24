//! Subsistem berbagi (clipboard, transfer, clipboard-file, zona drop) lewat
//! `engine::api::SharingHooks`.
//!
//! Susunan:
//! - `sharing.rs` (berkas ini): [`Sharing`] = koordinator. Melacak sesi per peer
//!   (generasi `cx.binding(peer).generation()`), meneruskan kait ke bagian clipboard
//!   (`clip`) dan transfer (`xfer`), menjembatani pekerjaan clipboard berkas, dan
//!   menerbitkan tampilan parsial `AppState.transfers`/`clipboard`.
//! - `sharing/clip.rs`: `ClipSync` + pemantau clipboard + tulis clipboard OS.
//! - `sharing/xfer.rs`: `TransferMgr` + pekerja kanal data, parkir, relay.
//!
//! Sebelum `Hello` tiba, peer dianggap pengendali jika izin `mine.control`
//! aktif dan perangkat lokal bukan pengendali. Klaim dalam `Hello` hanya
//! boleh mempersempit izin itu.

mod clip;
mod xfer;

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::engine::api::{
    AppState, EngineCommand, EngineConfig, EngineEvent, HookCtx, MeView, Settings, SharingHooks,
    TailscaleState, TailscaleView, TransferView,
};
use crate::ports::{PermState, PermStatus};
use crate::proto::{DeviceId, FocusView, LeasePurpose, Message, OfferId};
use crate::transport::Connection;

use crate::clip_sync::{Endpoint, FileJob, FileKey, FileProgress, FILE_IDLE};
use crate::proto::{CancelReason, Caps, ClipPayload, Purpose, RejectReason};
use clip::{ClipReqK2, ClipSession, ReadState, RequestKey};
use std::path::PathBuf;

use xfer::Bridge;

type Leg = (DeviceId, u64);

#[derive(Clone, Copy)]
enum Owner {
    Job(FileJob),
    Received(FileKey),
    Request {
        key: RequestKey,
        version: u64,
        destination: DeviceId,
        token: u64,
    },
}

struct Reservation {
    owner: Owner,
    source: Option<Leg>,
    target: Option<Leg>,
    started: Instant,
    advanced: Instant,
    counters: (u32, u64),
    sent: Option<((u32, u64), Instant)>,
    manifest: bool,
    outgoing_version: Option<u64>,
    transfer_done: bool,
    source_notified: bool,
}
impl Reservation {
    fn new(owner: Owner, source: Option<Leg>, target: Option<Leg>, now: Instant) -> Self {
        Self {
            owner,
            source,
            target,
            started: now,
            advanced: now,
            counters: (0, 0),
            sent: None,
            manifest: false,
            outgoing_version: None,
            transfer_done: false,
            source_notified: !matches!(owner, Owner::Job(_)),
        }
    }
    fn preparing_expired(&self, now: Instant) -> bool {
        !self.manifest
            && (now.saturating_duration_since(self.advanced) >= FILE_IDLE
                || now.saturating_duration_since(self.started) >= Duration::from_secs(86400))
    }

    fn callback(&self, offer: OfferId) -> Option<(FileKey, Endpoint, u64)> {
        let (key, leg) = match self.owner {
            Owner::Job(job) => (FileKey::Job(job.id, offer), self.target.or(self.source)?),
            Owner::Received(key) => (key, self.source?),
            Owner::Request { .. } => return None,
        };
        Some((key, Endpoint::Peer(leg.0), leg.1))
    }
}

/// Laju terbit tampilan untuk perubahan progres semata (4 Hz).
const STATE_EVERY: Duration = Duration::from_millis(250);

struct Sess {
    /// Klaim peran dari `Hello`, bila sudah tiba.
    reported_controller: Option<bool>,
    clip_session: ClipSession,
}

/// Kait berbagi clipboard dan berkas untuk sesi kendali aktif.
pub struct Sharing {
    me: DeviceId,
    files: HashMap<OfferId, Reservation>,
    retired: HashMap<Leg, VecDeque<OfferId>>,
    quota: u64,
    clip: clip::ClipPart,
    xfer: xfer::XferPart,
    sessions: HashMap<DeviceId, Sess>,
    settings: Settings,
    last: Option<(Vec<TransferView>, crate::engine::api::ClipboardView)>,
    last_emit: Option<Instant>,
}

impl Sharing {
    /// `me` = id perangkat ini (sidik jari identitas); `cfg` memberi `cache_dir`,
    /// `limits`; `settings` memberi nama, `receive_dir`, `auto_accept_files`,
    /// `clipboard_paused`. Perubahan berikutnya lewat `on_command(UpdateSettings)`.
    pub fn new(me: DeviceId, cfg: &EngineConfig, settings: &Settings) -> Self {
        Sharing {
            me,
            files: HashMap::new(),
            retired: HashMap::new(),
            quota: cfg
                .limits
                .cache_quota_bytes
                .min(crate::transfer_manifest::MAX_TOTAL_BYTES),
            clip: clip::ClipPart::new(me, settings.name.clone(), settings.clipboard_paused),
            xfer: xfer::XferPart::new(me, cfg, settings),
            sessions: HashMap::new(),
            settings: settings.clone(),
            last: None,
            last_emit: None,
        }
    }

    // ------------------------------------------------------------ sesi

    fn controller_of(cx: &HookCtx<'_>, peer: DeviceId, reported: Option<bool>) -> bool {
        let mine = cx.perms(peer).map(|(m, _)| m).unwrap_or_default();
        // Klaim `Hello.controller` tak terautentikasi: hanya boleh MEMPERSEMPIT
        // izin lokal (`mine.control`), tak pernah memberi pengendali.
        mine.control && reported.unwrap_or(true) && !cx.is_controller()
    }

    fn end_session(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        if self.sessions.remove(&peer).is_some() {
            let down = self.clip.session_down_k2(cx, peer);
            self.pump(cx, down);
            self.cancel_for(cx, Some(peer));
            self.xfer.peer_gone(cx, peer);
            self.retired.retain(|(p, _), _| *p != peer);
        }
    }

    /// Rekonsiliasi `cx.peers()` + generasi sesi + izin/rute/lease ke clip dan xfer.
    fn reconcile(&mut self, cx: &mut HookCtx<'_>) {
        let live: Vec<(DeviceId, u64)> = cx
            .peers()
            .into_iter()
            .filter_map(|p| Self::leg(cx, p))
            .collect();
        let gone: Vec<_> = self
            .sessions
            .iter()
            .filter(|(p, s)| !live.contains(&(**p, s.clip_session.generation)))
            .map(|(p, _)| *p)
            .collect();
        for p in gone {
            self.end_session(cx, p);
        }
        // Close old bindings before any manager effects can reach a replacement session.
        let stale: Vec<_> = self
            .files
            .iter()
            .filter_map(|(&offer, r)| {
                let valid = [r.source, r.target]
                    .into_iter()
                    .enumerate()
                    .all(|(n, leg)| {
                        leg.is_none_or(|(peer, gen)| {
                            Self::leg(cx, peer) == Some((peer, gen))
                                && cx.perms(peer).is_some_and(|(m, t)| {
                                    if n == 0 {
                                        m.files_receive
                                            && m.clip_write
                                            && t.files_send
                                            && t.clip_read
                                    } else {
                                        m.files_send
                                            && m.clip_read
                                            && t.files_receive
                                            && t.clip_write
                                    }
                                })
                        })
                    });
                let copy_changed = !r.manifest
                    && match r.owner {
                        Owner::Request {
                            key,
                            version,
                            token,
                            ..
                        } => self.clip.request_token(cx, key, version) != Ok(token),
                        Owner::Job(job) => job
                            .token
                            .is_some_and(|t| cx.clipboard().change_token() != t),
                        Owner::Received(_) => false,
                    };
                if copy_changed {
                    Some((offer, "The source clipboard content changed"))
                } else if !valid {
                    Some((offer, "The session or file permissions changed"))
                } else if r.preparing_expired(cx.now()) {
                    Some((
                        offer,
                        "File preparation stopped reporting progress before the timeout",
                    ))
                } else {
                    None
                }
            })
            .collect();
        for (offer, reason) in stale {
            let reqs = self.abort(cx, offer, reason);
            self.pump(cx, reqs);
        }
        let mut reqs = Vec::new();
        for (p, gen) in live {
            let session = self.sessions.entry(p).or_insert_with(|| {
                let clip_session = ClipSession {
                    name: String::new(),
                    peer_is_controller: Self::controller_of(cx, p, None),
                    generation: gen,
                    caps: cx.negotiated_caps(p),
                };
                reqs.extend(self.clip.session_up_k2(cx, p, clip_session.clone()));
                Sess {
                    reported_controller: None,
                    clip_session,
                }
            });
            let ctrl = Self::controller_of(cx, p, session.reported_controller);
            let caps = cx.negotiated_caps(p);
            let changed = session.clip_session.caps ^ caps;
            session.clip_session.caps = caps;
            if session.clip_session.peer_is_controller != ctrl {
                session.clip_session.peer_is_controller = ctrl;
                let clip_session = session.clip_session.clone();
                reqs.extend(self.refresh_clip_session(cx, p, clip_session));
            } else if changed.intersects(Caps::CLIP_TEXT | Caps::CLIP_FILES) {
                if changed.contains(Caps::CLIP_FILES) && !caps.contains(Caps::CLIP_FILES) {
                    self.cancel_for(cx, Some(p));
                }
                reqs.extend(self.clip.update_caps_k2(cx, p, caps));
            }
            let mine = cx.perms(p).map(|(m, _)| m).unwrap_or_default();
            self.xfer.session(cx, p, gen, mine, ctrl);
        }
        self.pump(cx, reqs);
    }

    /// `Hello` tiba: pakai isinya; sesi clipboard disegarkan bila peran/nama berubah.
    fn on_hello(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId, name: &str, controller: bool) {
        let Some(s) = self.sessions.get_mut(&peer) else {
            return;
        };
        s.reported_controller = Some(controller);
        let ctrl = Self::controller_of(cx, peer, s.reported_controller);
        let caps = cx.negotiated_caps(peer);
        if s.clip_session.name == name
            && s.clip_session.peer_is_controller == ctrl
            && s.clip_session.caps == caps
        {
            return;
        }
        s.clip_session.caps = caps;
        s.clip_session.name = name.to_owned();
        s.clip_session.peer_is_controller = ctrl;
        let clip_session = s.clip_session.clone();
        let reqs = self.refresh_clip_session(cx, peer, clip_session);
        self.pump(cx, reqs);
    }

    fn refresh_clip_session(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        clip_session: ClipSession,
    ) -> Vec<ClipReqK2> {
        self.cancel_for(cx, Some(peer));
        let down = self.clip.session_down_k2(cx, peer);
        self.pump(cx, down);
        self.clip.session_up_k2(cx, peer, clip_session)
    }

    // ------------------------------------------------------------ jembatan

    fn leg(cx: &HookCtx<'_>, peer: DeviceId) -> Option<Leg> {
        cx.binding(peer)
            .filter(|b| b.is_alive())
            .map(|b| (peer, b.generation()))
    }

    fn remember_terminal(&mut self, leg: Leg, offer: OfferId) {
        let ids = self.retired.entry(leg).or_default();
        if !ids.contains(&offer) {
            if ids.len() == 256 {
                ids.pop_front();
            }
            ids.push_back(offer);
        }
    }

    fn was_retired(&self, leg: Leg, offer: OfferId) -> bool {
        self.retired
            .get(&leg)
            .is_some_and(|ids| ids.contains(&offer))
    }

    fn cancel_for(&mut self, cx: &mut HookCtx<'_>, peer: Option<DeviceId>) {
        let offers: Vec<_> = self
            .files
            .iter()
            .filter(|(_, r)| {
                peer.is_none_or(|p| {
                    [r.source, r.target]
                        .into_iter()
                        .flatten()
                        .any(|leg| leg.0 == p)
                })
            })
            .map(|(o, _)| *o)
            .collect();
        for o in offers {
            let reqs = self.abort(cx, o, "Clipboard session canceled");
            self.pump(cx, reqs);
        }
    }

    fn retire(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) -> Option<Reservation> {
        let r = self.files.remove(&offer)?;
        for leg in [r.source, r.target].into_iter().flatten() {
            self.remember_terminal(leg, offer);
        }
        if let Owner::Request { key, .. } = r.owner {
            self.clip.cancel_request(key);
        }
        self.xfer.release_clipboard_slot(cx, offer);
        Some(r)
    }

    fn abort(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        reason: &'static str,
    ) -> Vec<ClipReqK2> {
        let Some(r) = self.retire(cx, offer) else {
            return vec![];
        };
        self.xfer.cancel_clip(cx, offer);
        let target = r
            .target
            .filter(|_| !matches!(r.owner, Owner::Job(_)) || r.outgoing_version.is_some());
        for leg in [r.source.filter(|_| r.source_notified), target]
            .into_iter()
            .flatten()
        {
            if Self::leg(cx, leg.0) == Some(leg) {
                let _ = cx.send(
                    leg.0,
                    Message::TransferCancel {
                        offer,
                        why: CancelReason::Error,
                    },
                );
            }
        }
        r.callback(offer).map_or_else(Vec::new, |(key, leg, gen)| {
            self.clip.file_terminal(cx, key, leg, gen, Err(reason))
        })
    }

    fn reserve_job(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: FileJob,
        paths: Vec<PathBuf>,
    ) -> Vec<ClipReqK2> {
        let endpoint = |ep, gen| match ep {
            Endpoint::Local => Ok(None),
            Endpoint::Peer(p) if Self::leg(cx, p) == Some((p, gen)) => Ok(Some((p, gen))),
            _ => Err(()),
        };
        let offer = xfer::fresh_offer();
        let (Ok(src), Ok(dst)) = (
            endpoint(job.source, job.source_generation),
            endpoint(job.dst, job.dst_generation),
        ) else {
            return self.clip.fail_start(cx, job.id, "The session changed");
        };
        if self.files.contains_key(&offer)
            || !self.xfer.available(offer)
            || !self.xfer.reserve_clipboard_slot(offer)
        {
            return self
                .clip
                .fail_start(cx, job.id, "All transfer slots are in use");
        }
        self.files
            .insert(offer, Reservation::new(Owner::Job(job), src, dst, cx.now()));
        let Some(reqs) = self.clip.reserve(cx, job.id, offer) else {
            self.retire(cx, offer);
            return vec![];
        };
        if let Some((p, _)) = dst {
            self.files.get_mut(&offer).unwrap().outgoing_version = cx.file_offer_version(p, offer);
        }
        self.pump(cx, reqs);
        let Some(r) = self.files.get(&offer) else {
            return vec![];
        };
        if dst.is_some() && r.outgoing_version.is_none() {
            return self.abort(cx, offer, "Could not send the clipboard offer");
        }
        let dest = dst.map_or(self.me, |l| l.0);
        let ok = if let Some((source, _)) = src {
            cx.send(
                source,
                Message::TransferRequest {
                    offer,
                    version: job.version,
                    destination: dest,
                },
            )
            .is_ok()
        } else {
            self.xfer
                .send_via(cx, dest, offer, dest, paths, Purpose::Clipboard)
        };
        if ok {
            self.files.get_mut(&offer).unwrap().source_notified = true;
            vec![]
        } else {
            self.abort(cx, offer, "Could not start the transfer")
        }
    }

    fn request(
        &mut self,
        cx: &mut HookCtx<'_>,
        hub: DeviceId,
        offer: OfferId,
        version: u64,
        destination: DeviceId,
    ) -> Vec<ClipReqK2> {
        let Some(leg) = Self::leg(cx, hub) else {
            return vec![];
        };
        let key = RequestKey {
            hub,
            generation: leg.1,
            offer,
        };
        if let Some(r) = self.files.get(&offer) {
            if let Owner::Request {
                key: k,
                version: v,
                destination: d,
                ..
            } = r.owner
            {
                if k == key {
                    if v == version && d == destination {
                        return vec![];
                    }
                    return self.abort(cx, offer, "The requests conflict");
                }
            }
        }
        let allowed = destination != self.me
            && !self.files.contains_key(&offer)
            && !self.was_retired(leg, offer)
            && self.xfer.available(offer);
        if allowed {
            let token = self.clip.request_token(cx, key, version).ok();
            if let Some(token) = token.filter(|_| self.xfer.reserve_clipboard_slot(offer)) {
                self.files.insert(
                    offer,
                    Reservation::new(
                        Owner::Request {
                            key,
                            version,
                            destination,
                            token,
                        },
                        None,
                        Some(leg),
                        cx.now(),
                    ),
                );
                return match self.clip.begin_request(cx, key, version, destination) {
                    ReadState::Ready(paths) => vec![ClipReqK2::RequestFilesReady(key, paths)],
                    ReadState::PendingRetry => vec![],
                    ReadState::Failed(reason) => self.abort(cx, offer, reason),
                };
            }
        }
        self.remember_terminal(leg, offer);
        let _ = cx.send(
            hub,
            Message::TransferCancel {
                offer,
                why: CancelReason::Error,
            },
        );
        vec![]
    }

    fn pump(&mut self, cx: &mut HookCtx<'_>, reqs: Vec<ClipReqK2>) {
        let mut queue: VecDeque<_> = reqs.into();
        loop {
            while let Some(req) = queue.pop_front() {
                match req {
                    ClipReqK2::NeedFiles { job, paths } => {
                        queue.extend(self.reserve_job(cx, job, paths))
                    }
                    ClipReqK2::CancelFiles { offer, peer } => {
                        if self.files.get(&offer).is_some_and(|r| {
                            [r.source, r.target]
                                .into_iter()
                                .flatten()
                                .any(|l| peer == Endpoint::Peer(l.0))
                        }) {
                            queue.extend(self.abort(cx, offer, "Clipboard transfer canceled"));
                        }
                    }
                    ClipReqK2::RequestFilesReady(key, paths) => {
                        if let Some(Owner::Request {
                            key: k,
                            version,
                            destination,
                            token,
                        }) = self.files.get(&key.offer).map(|r| r.owner)
                        {
                            if k == key
                                && (self.clip.request_token(cx, key, version) != Ok(token)
                                    || !self.xfer.send_via(
                                        cx,
                                        key.hub,
                                        key.offer,
                                        destination,
                                        paths,
                                        Purpose::Clipboard,
                                    ))
                            {
                                queue.extend(self.abort(
                                    cx,
                                    key.offer,
                                    "Could not start the transfer",
                                ));
                            }
                        }
                    }
                    ClipReqK2::RequestFilesFailed(key, reason) => {
                        if matches!(self.files.get(&key.offer).map(|r|r.owner),Some(Owner::Request {key:k,..}) if k==key)
                        {
                            queue.extend(self.abort(cx, key.offer, reason));
                        }
                    }
                }
            }
            let bridges = self.xfer.take_bridges();
            if bridges.is_empty() {
                break;
            }
            for b in bridges {
                match b {
                    Bridge::Manifest(offer) => {
                        if let Some(r) = self.files.get_mut(&offer) {
                            r.manifest = true;
                            if let Some((key, leg, gen)) = r.callback(offer) {
                                self.clip
                                    .file_progress(cx, key, leg, gen, FileProgress::Manifest);
                            }
                        }
                    }
                    Bridge::Done(offer) => {
                        if let Some(r) = self.files.get_mut(&offer) {
                            r.transfer_done = true;
                            if let Some((key, leg, gen)) = r.callback(offer) {
                                self.clip.file_progress(
                                    cx,
                                    key,
                                    leg,
                                    gen,
                                    FileProgress::TransferDone,
                                );
                            }
                        }
                    }
                    Bridge::Ready { from, offer, paths } => {
                        if let Some(r) = self.files.get(&offer) {
                            if r.source == Self::leg(cx, from) {
                                if let Some((key, leg, gen)) = r.callback(offer) {
                                    queue.extend(self.clip.file_terminal(
                                        cx,
                                        key,
                                        leg,
                                        gen,
                                        Ok(paths),
                                    ));
                                }
                            }
                        }
                    }
                    Bridge::Failed { from, offer } => {
                        if self.files.get(&offer).is_some_and(|r| {
                            [r.source, r.target]
                                .into_iter()
                                .flatten()
                                .any(|l| l.0 == from)
                        }) {
                            queue.extend(self.abort(cx, offer, "File transfer failed"));
                        }
                    }
                }
            }
        }
    }

    fn preparing(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, counts: (u32, u64)) {
        let Some(r) = self.files.get_mut(&offer) else {
            return;
        };
        if r.manifest
            || counts.0 as usize > crate::transfer_manifest::MAX_ENTRIES
            || counts.1 > self.quota
            || counts.1
                > u64::from(counts.0).saturating_mul(crate::transfer_manifest::MAX_FILE_BYTES)
            || counts.0 < r.counters.0
            || counts.1 < r.counters.1
        {
            return;
        }
        let now = cx.now();
        if r.preparing_expired(now) {
            return;
        }
        if counts != r.counters {
            r.counters = counts;
            r.advanced = now;
            if let Some((key, leg, gen)) = r.callback(offer) {
                self.clip.file_progress(
                    cx,
                    key,
                    leg,
                    gen,
                    FileProgress::Preparing {
                        entries: counts.0,
                        bytes: counts.1,
                    },
                );
            }
        }
        if let Some((peer, gen)) = r.target {
            if counts != (0, 0)
                && Self::leg(cx, peer) == Some((peer, gen))
                && cx
                    .negotiated_caps(peer)
                    .contains(Caps::CLIP_PREPARE_PROGRESS)
                && r.sent.is_none_or(|(prev, t)| {
                    prev != counts && now.saturating_duration_since(t) >= Duration::from_secs(1)
                })
            {
                let sent = cx.send(
                    peer,
                    Message::ClipPrepareProgress {
                        offer,
                        entries_seen: counts.0,
                        bytes_hashed: counts.1,
                    },
                );
                r.sent = Some((counts, now));
                if sent.is_err() {
                    let reqs =
                        self.abort(cx, offer, "Could not send the file preparation progress");
                    self.pump(cx, reqs);
                }
            }
        }
    }

    // ------------------------------------------------------------ tampilan

    fn publish(&mut self, cx: &mut HookCtx<'_>) {
        let finished: Vec<_> = self
            .files
            .iter()
            .filter(|(o, r)| {
                r.transfer_done
                    && r.outgoing_version.is_none()
                    && !self.clip.publication_pending(**o)
            })
            .map(|(o, _)| *o)
            .collect();
        for offer in finished {
            self.retire(cx, offer);
        }
        let now = cx.now();
        let mut token = None;
        self.xfer.release_unused_cache(now, |offer| {
            self.clip.cache_in_use(
                offer,
                *token.get_or_insert_with(|| cx.clipboard().change_token()),
            )
        });
        let views = self.xfer.views();
        let cv = self.clip.view();
        let cur = (views, cv);
        if self.last.as_ref() == Some(&cur) {
            return;
        }
        let strip = |v: &[TransferView]| -> Vec<TransferView> {
            v.iter()
                .cloned()
                .map(|mut t| {
                    t.done = 0;
                    t.preparation = None;
                    // Beginning and ending setup are structural. Batch the
                    // intermediate counts at the usual snapshot cadence.
                    if let Some(setup) = &mut t.destination_progress {
                        setup.prepared = 0;
                    }
                    t.saving = None;
                    t
                })
                .collect()
        };
        let structural = self
            .last
            .as_ref()
            .is_none_or(|(lv, lc)| strip(lv) != strip(&cur.0) || *lc != cur.1);
        let due = self
            .last_emit
            .is_none_or(|t| now.saturating_duration_since(t) >= STATE_EVERY);
        if !(structural || due) {
            return;
        }
        let me = MeView {
            name: String::new(),
            id: [0; 32],
            listening: false,
            port: 0,
            controller: false,
            addresses: Vec::new(),
            tailscale: TailscaleView {
                state: TailscaleState::Unknown,
                addresses: Vec::new(),
                detail: None,
            },
        };
        let mut st = AppState::new(
            me,
            PermStatus::uniform(PermState::Unknown),
            self.settings.clone(),
        );
        st.transfers = cur.0.clone();
        st.clipboard = cur.1.clone();
        self.last = Some(cur);
        self.last_emit = Some(now);
        cx.emit(EngineEvent::State(st));
    }
}

impl SharingHooks for Sharing {
    fn shutdown(&mut self) {
        self.xfer.shutdown();
    }

    fn lifecycle_busy(&self) -> bool {
        use crate::engine::api::TransferState;
        !self.files.is_empty()
            || self.xfer.has_pending_sweep()
            || self.xfer.views().iter().any(|v| {
                !matches!(
                    v.state,
                    TransferState::Done { .. }
                        | TransferState::Failed { .. }
                        | TransferState::Declined
                        | TransferState::Cancelled
                )
            })
    }
    fn on_message(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId, msg: &Message) {
        self.reconcile(cx);
        let mut reqs = Vec::new();
        match msg {
            Message::Hello {
                name, controller, ..
            } => self.on_hello(cx, peer, name, *controller),
            Message::PeerMetadata { name, .. } => {
                if let Some(session) = self.sessions.get_mut(&peer) {
                    session.clip_session.name.clone_from(name);
                    self.clip.rename_peer(peer, name);
                }
            }
            Message::ClipAnnounce { .. } | Message::ClipFetch { .. } | Message::ClipData { .. } => {
                reqs.extend(self.clip.on_message_k2(cx, peer, msg))
            }
            Message::ClipResult { version, applied } => {
                let offer = self
                    .files
                    .iter()
                    .find(|(_, r)| {
                        r.target == Self::leg(cx, peer) && r.outgoing_version == Some(*version)
                    })
                    .map(|(o, r)| (*o, r.transfer_done));
                match offer {
                    Some((offer, _)) if !applied => reqs.extend(self.abort(
                        cx,
                        offer,
                        "The destination declined the clipboard offer",
                    )),
                    Some((_, false)) => return,
                    Some((offer, true)) => {
                        self.retire(cx, offer);
                        reqs.extend(self.clip.on_message_k2(cx, peer, msg));
                    }
                    None => reqs.extend(self.clip.on_message_k2(cx, peer, msg)),
                }
            }
            Message::ClipOffer {
                payload, version, ..
            } => {
                if let ClipPayload::Files { offer } = payload {
                    let Some(leg) = Self::leg(cx, peer) else {
                        return;
                    };
                    if matches!(self.files.get(offer).map(|r|r.owner),Some(Owner::Received(FileKey::Received {peer:p,generation:g,version:v,..})) if (p,g,v)==(peer,leg.1,*version))
                    {
                        return;
                    }
                    if self.was_retired(leg, *offer)
                        || self.files.contains_key(offer)
                        || !self.xfer.available(*offer)
                    {
                        if let Message::ClipOffer { version, .. } = msg {
                            let _ = cx.send(
                                peer,
                                Message::ClipResult {
                                    version: *version,
                                    applied: false,
                                },
                            );
                        }
                        return;
                    }
                    reqs.extend(self.clip.on_message_k2(cx, peer, msg));
                    self.pump(cx, std::mem::take(&mut reqs));
                    if let Some(key) = self.clip.staging_key(peer, leg.1, *offer) {
                        if !self.xfer.reserve_clipboard_slot(*offer) {
                            self.remember_terminal(leg, *offer);
                            let denied = self.clip.file_terminal(
                                cx,
                                key,
                                Endpoint::Peer(peer),
                                leg.1,
                                Err("All transfer slots are in use"),
                            );
                            self.pump(cx, denied);
                            self.publish(cx);
                            return;
                        }
                        self.files.insert(
                            *offer,
                            Reservation::new(Owner::Received(key), Some(leg), None, cx.now()),
                        );
                    }
                } else {
                    reqs.extend(self.clip.on_message_k2(cx, peer, msg));
                }
            }
            Message::TransferRequest {
                offer,
                version,
                destination,
            } => reqs.extend(self.request(cx, peer, *offer, *version, *destination)),
            Message::ClipPrepareProgress {
                offer,
                entries_seen,
                bytes_hashed,
            } => {
                if cx
                    .negotiated_caps(peer)
                    .contains(Caps::CLIP_PREPARE_PROGRESS)
                    && self
                        .files
                        .get(offer)
                        .is_some_and(|r| r.source.is_some() && r.source == Self::leg(cx, peer))
                {
                    self.preparing(cx, *offer, (*entries_seen, *bytes_hashed));
                }
            }
            Message::TransferOffer {
                offer,
                destination,
                purpose,
                entries,
                ..
            } => {
                let bound = self.files.get(offer).is_some_and(|r| {
                    r.source == Self::leg(cx, peer)
                        && r.source.is_some()
                        && *destination == r.target.map_or(self.me, |l| l.0)
                });
                let reject = if (*purpose == Purpose::Clipboard && !bound)
                    || (*purpose != Purpose::Clipboard && self.files.contains_key(offer))
                {
                    Some(RejectReason::Declined)
                } else if *purpose == Purpose::Clipboard
                    && entries
                        .iter()
                        .fold(0u64, |sum, e| sum.saturating_add(e.size))
                        > self.quota
                {
                    Some(RejectReason::NoSpace)
                } else {
                    None
                };
                if let Some(why) = reject {
                    let _ = cx.send(
                        peer,
                        Message::TransferAnswer {
                            offer: *offer,
                            accept: false,
                            resume: None,
                            why: Some(why),
                        },
                    );
                    if self
                        .files
                        .get(offer)
                        .is_some_and(|r| r.source == Self::leg(cx, peer) && r.source.is_some())
                    {
                        reqs.extend(self.abort(cx, *offer, "The manifest does not match"));
                    }
                } else {
                    self.xfer.on_message(cx, peer, msg, bound);
                }
            }
            Message::TransferCancel { offer, .. }
            | Message::TransferAnswer {
                offer,
                accept: false,
                ..
            } if self.files.contains_key(offer) => {
                if let Some(leg) = Self::leg(cx, peer) {
                    if [self.files[offer].source, self.files[offer].target].contains(&Some(leg)) {
                        reqs.extend(self.abort(cx, *offer, "peer membatalkan transfer"));
                    }
                }
            }
            Message::TransferPreparing { .. }
            | Message::TransferAnswer { .. }
            | Message::TransferVerified { .. }
            | Message::TransferDone { .. } => self.xfer.on_message(cx, peer, msg, false),
            Message::TransferCancel { offer, .. } => {
                if let Some(leg) = Self::leg(cx, peer) {
                    self.remember_terminal(leg, *offer);
                }
                self.xfer.on_message(cx, peer, msg, false);
            }
            _ => {}
        }
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) {
        self.reconcile(cx);
        let mut reqs = Vec::new();
        match cmd {
            EngineCommand::ClipboardSend { .. } | EngineCommand::ClipboardPause(_) => {
                if matches!(cmd, EngineCommand::ClipboardPause(true)) {
                    self.cancel_for(cx, None);
                }
                reqs.extend(self.clip.on_command_k2(cx, cmd));
            }
            EngineCommand::UpdateSettings(s) => {
                if s.clipboard_paused {
                    self.cancel_for(cx, None);
                }
                self.settings = s.clone();
                reqs.extend(self.clip.on_command_k2(cx, cmd));
                self.xfer.on_command(cx, cmd);
            }
            EngineCommand::Forget { peer } => {
                // B-3: kepercayaan dicabut. Engine meneruskan perintah ini SEBELUM
                // membuang keadaan peer (T5): izin lama dan sesi masih terbaca. Isi
                // clipboard milik peer dilepas dan semua tawaran yang melibatkannya
                // dibatalkan (staging bersih, bukan `Suspended`); `on_peer_gone`
                // menyusul dan tinggal membersihkan sisa sesi.
                self.cancel_for(cx, Some(*peer));
                reqs.extend(self.clip.revoke_k2(cx, *peer));
                self.xfer.on_command(cx, cmd);
            }
            EngineCommand::SetPerms { .. } => {
                // Izin dibaca ulang seketika: `reconcile` (awal fungsi) memberi izin baru
                // ke mgr transfer (pencabutan membatalkan), clip membacanya di sini.
                // Peer terputus tidak terlihat `reconcile`: xfer menerapkannya ke mgr.
                reqs.extend(self.clip.on_command_k2(cx, cmd));
                self.xfer.on_command(cx, cmd);
            }
            EngineCommand::SendFiles { .. }
            | EngineCommand::SendDroppedFiles { .. }
            | EngineCommand::SendFilesVia { .. }
            | EngineCommand::AnswerTransfer { .. }
            | EngineCommand::ResolveTransfer { .. } => self.xfer.on_command(cx, cmd),
            EngineCommand::CancelTransfer { offer } if self.files.contains_key(offer) => {
                reqs.extend(self.abort(cx, *offer, "Transfer canceled"))
            }
            EngineCommand::CancelTransfer { .. } => self.xfer.on_command(cx, cmd),
            _ => {}
        }
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_focus_changed(&mut self, cx: &mut HookCtx<'_>, _old: FocusView, new: FocusView) {
        self.reconcile(cx);
        let reqs = self.clip.on_focus_changed_k2(cx, new);
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_target_lease_changed(
        &mut self,
        cx: &mut HookCtx<'_>,
        active: Option<(DeviceId, LeasePurpose)>,
    ) {
        self.reconcile(cx);
        let reqs = self.clip.on_target_lease_changed_k2(cx, active);
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_peer_gone(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        // Sesi lama berakhir; bila peer sudah tersambung ulang, `reconcile` melihat
        // generasi baru.
        self.end_session(cx, peer);
        self.reconcile(cx);
        self.publish(cx);
    }

    fn on_data_connection(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        offer: OfferId,
        conn: Connection,
    ) {
        self.reconcile(cx);
        self.xfer.on_data_connection(cx, peer, offer, conn);
    }

    fn on_job(&mut self, cx: &mut HookCtx<'_>, job: Box<dyn Any + Send>) {
        self.reconcile(cx);
        let _ = self.xfer.on_job(cx, job);
        self.pump(cx, Vec::new());
        self.publish(cx);
    }

    fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant) {
        self.reconcile(cx);
        let offers: Vec<_> = self.files.keys().copied().collect();
        for offer in offers {
            let Some(r) = self.files.get(&offer) else {
                continue;
            };
            if !r.manifest {
                let counts = self.xfer.local_progress(offer).unwrap_or(r.counters);
                self.preparing(cx, offer, counts);
            }
        }
        self.xfer.tick(cx, now);
        let reqs = self.clip.tick_k2(cx, now);
        self.pump(cx, reqs);
        self.publish(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::xfer::test_support::*;
    use super::*;
    use crate::testkit::TempDir;

    const P: DeviceId = [2; 32];

    fn sharing(dir: &std::path::Path) -> Sharing {
        let s = Settings::secure_defaults("saya", 1, dir.to_path_buf());
        let cfg = EngineConfig::new("saya", 1, "uji", dir.to_path_buf(), dir.join("cache"));
        Sharing::new([1; 32], &cfg, &s)
    }

    #[test]
    fn clipboard_regression_only_offers_negotiated_formats_after_reconnect() {
        let dir = TempDir::new("clip-caps");
        let mut s = sharing(dir.path());
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.peers.get_mut(&P).unwrap().caps = Caps::CLIP_MESH | Caps::CLIP_FILES;
        let now = h.now;
        s.tick(&mut HookCtx::new(&mut h), now);
        h.clip.handle().external_set_text("text");
        let send = EngineCommand::ClipboardSend { peer: P };
        s.on_command(&mut HookCtx::new(&mut h), &send);
        assert!(h.sent.is_empty());
        assert_eq!(h.clip.handle().read_count(), 0);
        assert_eq!(
            s.clip.view().status,
            crate::engine::api::ClipboardStatus::Failed
        );
        h.reconnect(P, 2);
        h.peers.get_mut(&P).unwrap().caps = Caps::CLIP_MESH | Caps::CLIP_TEXT;
        s.on_command(&mut HookCtx::new(&mut h), &send);
        assert!(matches!(
            h.sent.as_slice(),
            [(P, Message::ClipOffer { explicit: true, .. })]
        ));
    }

    #[test]
    fn ws4_k2_clipboard_slot_blocks_drop_until_release() {
        use crate::proto::{EntryKindWire, EntryWire, Origin};

        let dir = TempDir::new("k2-mixed-slot");
        let path = dir.path().join("drop.txt");
        std::fs::write(&path, b"drop").unwrap();
        let settings = Settings::secure_defaults("saya", 1, dir.path().to_path_buf());
        let mut cfg = EngineConfig::new(
            "saya",
            1,
            "uji",
            dir.path().to_path_buf(),
            dir.path().join("cache"),
        );
        cfg.limits.max_concurrent_transfers = 1;
        let mut s = Sharing::new([1; 32], &cfg, &settings);
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.peers.get_mut(&P).unwrap().perms.control = true;
        let offer = [41; 16];
        let origin = Origin {
            id: P,
            name: "Hub".into(),
        };
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::ClipOffer {
                version: 1,
                origin: origin.clone(),
                explicit: true,
                payload: ClipPayload::Files { offer },
            },
        );
        assert!(s.files.contains_key(&offer));
        s.on_command(
            &mut HookCtx::new(&mut h),
            &EngineCommand::SendFiles {
                peer: P,
                paths: vec![path],
            },
        );
        let destination = s.me;
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::TransferOffer {
                offer,
                origin,
                destination,
                purpose: Purpose::Clipboard,
                entries: vec![EntryWire {
                    path: "clip.txt".into(),
                    kind: EntryKindWire::File,
                    size: 1,
                }],
                hashes: vec![[0; 32]],
            },
        );
        for job in h.drain_jobs() {
            s.on_job(&mut HookCtx::new(&mut h), job);
        }
        assert!(
            h.sent.iter().any(|(_, msg)| matches!(msg,
                Message::TransferAnswer { offer: id, accept: true, .. } if *id == offer
            )),
            "clipboard keeps its reserved slot"
        );
        assert!(
            !h.sent.iter().any(|(_, msg)| matches!(
                msg,
                Message::TransferOffer {
                    purpose: Purpose::Drop,
                    ..
                }
            )),
            "Drop waits in the existing queue"
        );
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::TransferCancel {
                offer,
                why: CancelReason::User,
            },
        );
        assert!(!s.files.contains_key(&offer));
        for job in h.drain_jobs() {
            s.on_job(&mut HookCtx::new(&mut h), job);
        }
        assert!(
            h.sent.iter().any(|(_, msg)| matches!(
                msg,
                Message::TransferOffer {
                    purpose: Purpose::Drop,
                    ..
                }
            )),
            "queued Drop resumes after the clipboard is cancelled"
        );
    }

    #[test]
    fn ws4_k2_hub_holds_outgoing_version_through_transfer_done() {
        let dir = TempDir::new("k2-hub-result");
        let file = dir.path().join("item");
        std::fs::write(&file, b"item").unwrap();
        let mut h = MockHost::new();
        h.controller = true;
        h.inline = false;
        h.add_peer(P, 7, false);
        h.peers.get_mut(&P).unwrap().caps |= Caps::CLIP_PREPARE_PROGRESS;
        let mut s = sharing(dir.path());
        s.reconcile(&mut HookCtx::new(&mut h));
        h.clip.handle().external_set_files(vec![file]);
        s.on_command(
            &mut HookCtx::new(&mut h),
            &EngineCommand::ClipboardSend { peer: P },
        );
        let (offer, version) = h
            .sent
            .iter()
            .find_map(|(_, m)| match m {
                Message::ClipOffer {
                    version,
                    payload: ClipPayload::Files { offer },
                    ..
                } => Some((*offer, *version)),
                _ => None,
            })
            .unwrap();
        assert!(s.files.contains_key(&offer));
        assert!(!h
            .sent
            .iter()
            .any(|(_, m)| matches!(m, Message::TransferOffer { .. })));
        for n in 1..=2 {
            h.now += Duration::from_secs(40);
            s.preparing(&mut HookCtx::new(&mut h), offer, (1, n));
            let now = h.now;
            s.tick(&mut HookCtx::new(&mut h), now);
        }
        let (_, manifest) = h.held.remove(0);
        manifest(crate::engine::api::JobTx::new(
            h.jobs_tx.clone(),
            std::sync::Arc::new(|| {}),
        ));
        for job in h.drain_jobs() {
            s.on_job(&mut HookCtx::new(&mut h), job);
        }
        assert!(s.files[&offer].manifest);
        let result = Message::ClipResult {
            version,
            applied: true,
        };
        s.on_message(&mut HookCtx::new(&mut h), P, &result);
        assert!(
            s.files.contains_key(&offer),
            "premature result cannot acknowledge a job"
        );
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::TransferAnswer {
                offer,
                accept: true,
                resume: None,
                why: None,
            },
        );
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::TransferVerified { offer },
        );
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::TransferDone {
                offer,
                entries: vec![(0, crate::proto::EntryOutcome::Published { renamed: None })],
            },
        );
        assert!(s.files[&offer].transfer_done);
        s.on_message(&mut HookCtx::new(&mut h), P, &result);
        assert!(s.files.is_empty());
        assert_eq!(
            s.clip.view().status,
            crate::engine::api::ClipboardStatus::Applied
        );
    }

    #[test]
    fn ws4_k2_busy_request_cancel_and_duplicate_never_schedule_old_manifest() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        let dir = TempDir::new("k2-busy");
        let file = dir.path().join("file");
        std::fs::write(&file, b"content").unwrap();
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.peers.get_mut(&P).unwrap().perms.control = true;
        let (clip, handle) = crate::testkit::MemoryClipboard::pair();
        let busy = Arc::new(AtomicBool::new(false));
        h.clip_override = Some(Box::new(BusyClipboard(clip, busy.clone())));
        let mut s = sharing(dir.path());
        let now = h.now;
        s.tick(&mut HookCtx::new(&mut h), now);
        handle.external_set_files(vec![file]);
        h.now += Duration::from_secs(1);
        let now = h.now;
        s.tick(&mut HookCtx::new(&mut h), now);
        let version = h
            .sent
            .iter()
            .find_map(|(_, m)| {
                if let Message::ClipAnnounce { version, .. } = m {
                    Some(*version)
                } else {
                    None
                }
            })
            .unwrap();
        let request = |n| Message::TransferRequest {
            offer: [n; 16],
            destination: P,
            version,
        };
        busy.store(true, Ordering::Relaxed);
        s.on_message(&mut HookCtx::new(&mut h), P, &request(1));
        s.on_message(&mut HookCtx::new(&mut h), P, &request(1));
        assert_eq!(s.files.len(), 1);
        s.on_message(
            &mut HookCtx::new(&mut h),
            P,
            &Message::TransferCancel {
                offer: [1; 16],
                why: CancelReason::User,
            },
        );
        busy.store(false, Ordering::Relaxed);
        h.now += Duration::from_secs(1);
        let now = h.now;
        s.tick(&mut HookCtx::new(&mut h), now);
        s.on_message(&mut HookCtx::new(&mut h), P, &request(1));
        assert!(s.xfer.views().is_empty());
        s.on_message(&mut HookCtx::new(&mut h), P, &request(2));
        s.on_message(&mut HookCtx::new(&mut h), P, &request(2));
        for j in h.drain_jobs() {
            s.on_job(&mut HookCtx::new(&mut h), j);
        }
        assert_eq!(
            h.sent
                .iter()
                .filter(|(_, m)| matches!(m,Message::TransferOffer {offer,..} if *offer==[2;16]))
                .count(),
            1
        );
    }

    #[test]
    fn ws4_k2_relay_negotiates_each_leg_and_rebind_cancels_only_live_leg() {
        let dir = TempDir::new("k2-mixed");
        let target = [3; 32];
        for source_new in [false, true] {
            for target_new in [false, true] {
                let mut h = MockHost::new();
                h.controller = true;
                h.add_peer(P, 1, false);
                h.add_peer(target, 4, false);
                if source_new {
                    h.peers.get_mut(&P).unwrap().caps |= Caps::CLIP_PREPARE_PROGRESS;
                }
                if target_new {
                    h.peers.get_mut(&target).unwrap().caps |= Caps::CLIP_PREPARE_PROGRESS;
                }
                let mut s = sharing(dir.path());
                s.reconcile(&mut HookCtx::new(&mut h));
                let offer = [42; 16];
                let job = FileJob {
                    id: 1,
                    source: Endpoint::Peer(P),
                    source_generation: 1,
                    token: None,
                    version: 3,
                    dst: Endpoint::Peer(target),
                    dst_generation: 4,
                    explicit: true,
                };
                let mut r =
                    Reservation::new(Owner::Job(job), Some((P, 1)), Some((target, 4)), h.now);
                r.source_notified = true;
                r.outgoing_version = Some(17);
                s.files.insert(offer, r);
                let report = |bytes_hashed| Message::ClipPrepareProgress {
                    offer,
                    entries_seen: 1,
                    bytes_hashed,
                };
                s.on_message(&mut HookCtx::new(&mut h), P, &report(20));
                s.on_message(&mut HookCtx::new(&mut h), P, &report(21));
                assert_eq!(
                    h.sent
                        .iter()
                        .filter(|(_, m)| matches!(m, Message::ClipPrepareProgress { .. }))
                        .count(),
                    usize::from(source_new && target_new)
                );
                h.now += Duration::from_secs(40);
                s.on_message(&mut HookCtx::new(&mut h), target, &report(100));
                s.on_message(&mut HookCtx::new(&mut h), P, &report(19));
                s.on_message(&mut HookCtx::new(&mut h), P, &report(u64::MAX));
                assert_eq!(s.files[&offer].counters.1, if source_new { 21 } else { 0 });
                s.on_message(&mut HookCtx::new(&mut h), P, &report(22));
                h.now += Duration::from_secs(25);
                let now = h.now;
                s.tick(&mut HookCtx::new(&mut h), now);
                assert_eq!(s.files.contains_key(&offer), source_new);
                if source_new {
                    h.sent.clear();
                    h.reconnect(P, 2);
                    s.reconcile(&mut HookCtx::new(&mut h));
                    assert!(!s.files.contains_key(&offer));
                    assert!(h
                        .sent
                        .iter()
                        .any(|(p, m)| *p == target && matches!(m, Message::TransferCancel { .. })));
                    assert!(!h
                        .sent
                        .iter()
                        .any(|(p, m)| *p == P && matches!(m, Message::TransferCancel { .. })));
                }
            }
        }
    }

    #[test]
    fn ws4_k2_cancel_and_decline_before_manager_leave_next_offer_usable() {
        let dir = TempDir::new("k2-cancel");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.peers.get_mut(&P).unwrap().perms.control = true;
        let mut s = sharing(dir.path());
        for (n, cancel) in [(1, true), (2, false)] {
            let offer = [n; 16];
            let origin = crate::proto::Origin {
                id: P,
                name: "Hub".into(),
            };
            let clip = Message::ClipOffer {
                version: n.into(),
                origin: origin.clone(),
                explicit: true,
                payload: ClipPayload::Files { offer },
            };
            let manifest = Message::TransferOffer {
                offer,
                origin,
                destination: s.me,
                purpose: Purpose::Clipboard,
                entries: vec![],
                hashes: vec![],
            };
            s.on_message(&mut HookCtx::new(&mut h), P, &clip);
            assert!(s.files.contains_key(&offer));
            if cancel {
                s.on_message(
                    &mut HookCtx::new(&mut h),
                    P,
                    &Message::TransferCancel {
                        offer,
                        why: CancelReason::User,
                    },
                );
            }
            s.on_message(&mut HookCtx::new(&mut h), P, &manifest);
            assert!(!s.files.contains_key(&offer));
            assert!(s.xfer.views().is_empty());
            assert!(h.sent.iter().any(|(_,m)|matches!(m, Message::ClipResult {version,applied:false} if *version==u64::from(n))));
        }
    }

    #[test]
    fn generasi_berganti_menyegarkan_sesi_dan_menerbitkan_state_parsial() {
        let tmp = TempDir::new("share-gen");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut s = sharing(tmp.path());
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
        }
        assert_eq!(s.sessions[&P].clip_session.generation, 1);
        h.reconnect(P, 2);
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
        }
        assert_eq!(s.sessions[&P].clip_session.generation, 2);
        // State parsial pertama diterbitkan sekali dan hanya transfers/clipboard bermakna.
        let states: Vec<_> = h
            .emitted
            .iter()
            .filter_map(|e| match e {
                EngineEvent::State(st) => Some(st),
                _ => None,
            })
            .collect();
        assert_eq!(states.len(), 1);
        assert!(states[0].transfers.is_empty() && states[0].peers.is_empty());
    }

    #[test]
    fn peer_hilang_membuang_sesi() {
        let tmp = TempDir::new("share-gone");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut s = sharing(tmp.path());
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
        }
        h.peers.remove(&P);
        {
            let mut cx = HookCtx::new(&mut h);
            s.on_peer_gone(&mut cx, P);
        }
        assert!(s.sessions.is_empty());
    }

    /// B-3(c): `Forget` melepas isi clipboard milik peer (`ClipPart::revoke`) dan
    /// membatalkan tawaran transfernya (bukan `Suspended`); peer lain tidak tersentuh.
    #[test]
    fn forget_melepas_clipboard_dan_membatalkan_transfer_peer() {
        use crate::engine::api::TransferState;
        use crate::ports::ClipContent;
        use crate::proto::{ClipPayload, Origin};
        let tmp = TempDir::new("share-forget");
        let mut h = MockHost::new();
        let (clip, handle) = crate::testkit::MemoryClipboard::pair();
        h.clip = clip;
        h.add_peer(P, 1, false);
        h.peers.get_mut(&P).unwrap().perms.control = true; // P = pengendali
        let mut s = sharing(tmp.path());
        let file = tmp.path().join("kirim.bin");
        std::fs::write(&file, b"isi").unwrap();
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
            s.on_message(
                &mut cx,
                P,
                &Message::ClipOffer {
                    version: 1,
                    origin: Origin {
                        id: P,
                        name: "P".into(),
                    },
                    explicit: true,
                    payload: ClipPayload::Text("milik-peer".into()),
                },
            );
            s.on_command(
                &mut cx,
                &EngineCommand::SendFiles {
                    peer: P,
                    paths: vec![file],
                },
            );
        }
        assert_eq!(handle.content(), ClipContent::Text("milik-peer".into()));
        for job in h.drain_jobs() {
            let mut cx = HookCtx::new(&mut h);
            s.on_job(&mut cx, job);
        }
        assert!(!s.xfer.views().is_empty(), "tawaran keluar ke P ada");
        {
            let mut cx = HookCtx::new(&mut h);
            s.on_command(&mut cx, &EngineCommand::Forget { peer: P });
        }
        assert_eq!(
            handle.content(),
            ClipContent::Empty,
            "isi clipboard milik peer yang dicabut harus dilepas"
        );
        assert!(s.xfer.views().iter().all(|v| matches!(
            &v.state,
            TransferState::Failed { why } if why == "revoked"
        )));
        // `on_peer_gone` yang menyusul tidak membangkitkan apa pun.
        h.peers.remove(&P);
        {
            let mut cx = HookCtx::new(&mut h);
            s.on_peer_gone(&mut cx, P);
        }
    }

    /// B-3: `SetPerms` dibaca seketika: izin kirim berkas dicabut membatalkan
    /// transfer tanpa menunggu `PermsChanged`/`tick`.
    #[test]
    fn setperms_mencabut_izin_dibaca_seketika() {
        use crate::engine::api::TransferState;
        let tmp = TempDir::new("share-setperms");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut s = sharing(tmp.path());
        let file = tmp.path().join("kirim.bin");
        std::fs::write(&file, b"isi").unwrap();
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
            s.on_command(
                &mut cx,
                &EngineCommand::SendFiles {
                    peer: P,
                    paths: vec![file],
                },
            );
        }
        for job in h.drain_jobs() {
            let mut cx = HookCtx::new(&mut h);
            s.on_job(&mut cx, job);
        }
        let mut np = h.peers[&P].perms;
        np.files_send = false;
        h.peers.get_mut(&P).unwrap().perms = np;
        {
            let mut cx = HookCtx::new(&mut h);
            s.on_command(&mut cx, &EngineCommand::SetPerms { peer: P, perms: np });
        }
        assert!(s.xfer.views().iter().all(|v| matches!(
            &v.state,
            TransferState::Failed { why } if why == "revoked"
        )));
    }

    /// `Hello.controller` adalah klaim diri peer; tanpa izin `control` lokal
    /// untuknya ia tak membuat peer dianggap pengendali.
    #[test]
    fn klaim_controller_tanpa_izin_control_tidak_membuat_pengendali() {
        use crate::ports::ClipContent;
        use crate::proto::{
            Caps, ClipPayload, EntryKindWire, EntryWire, Origin, Os, Perms, Purpose,
        };
        let tmp = TempDir::new("share-r1");
        let mut h = MockHost::new();
        let (clip, handle) = crate::testkit::MemoryClipboard::pair();
        h.clip = clip;
        h.add_peer(P, 1, false); // control = false
        let mut s = sharing(tmp.path());
        let hello = |c: bool| Message::Hello {
            version: crate::proto::PROTO_VERSION,
            name: "M".into(),
            os: Os::Linux,
            caps: Caps::empty(),
            controller: c,
            monitors: Vec::new(),
            perms: Perms::default(),
            receive_label: String::new(),
        };
        let other = Origin {
            id: [9; 32],
            name: "Kantor".into(),
        };
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
            s.on_message(&mut cx, P, &hello(true));
            s.on_message(
                &mut cx,
                P,
                &Message::ClipOffer {
                    version: 1,
                    origin: other.clone(),
                    // Tawaran otomatis hanya sah dari pengendali; eksplisit kini boleh
                    // dari peer berizin mana pun (clipboard tanpa hub).
                    explicit: false,
                    payload: ClipPayload::Text("palsu".into()),
                },
            );
            s.on_message(
                &mut cx,
                P,
                &Message::TransferOffer {
                    offer: [5; 16],
                    origin: other,
                    destination: [1; 32],
                    purpose: Purpose::Drop,
                    entries: vec![EntryWire {
                        path: "a.txt".into(),
                        kind: EntryKindWire::File,
                        size: 1,
                    }],
                    hashes: vec![[0; 32]],
                },
            );
        }
        assert_eq!(
            handle.content(),
            ClipContent::Empty,
            "tawaran otomatis ditolak"
        );
        assert!(h
            .sent
            .iter()
            .any(|(p, m)| *p == P && matches!(m, Message::ClipResult { applied: false, .. })));
        assert!(
            h.emitted.iter().any(|e| matches!(e,
                EngineEvent::Notice { message, .. } if message.contains("transfer_origin_spoofed"))),
            "origin transfer tak bisa dipalsukan"
        );
    }

    /// dengan izin `control` lokal, klaim benar tetap berfungsi, klaim salah
    /// mempersempit.
    #[test]
    fn controller_of_klaim_hanya_mempersempit() {
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let cx = HookCtx::new(&mut h);
        assert!(!Sharing::controller_of(&cx, P, Some(true)));
        h.peers.get_mut(&P).unwrap().perms.control = true;
        let cx = HookCtx::new(&mut h);
        assert!(Sharing::controller_of(&cx, P, None));
        assert!(Sharing::controller_of(&cx, P, Some(true)));
        assert!(!Sharing::controller_of(&cx, P, Some(false)));
    }
}
