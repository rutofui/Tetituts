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
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::clip_sync::{
    ClipSync, ClipboardStatus as SyncStatus, Endpoint, Env, Output, PeerInfo, PublishFailure, Role,
    SendError,
};
use crate::engine::api::{
    codes, ClipboardStatus, ClipboardView, EngineCommand, EngineEvent, HookCtx, PeerName,
};
use crate::ports::{ClipContent, ClipWriteError};
use crate::proto::{Caps, ClipPayload, DeviceId, FocusView, LeasePurpose, Message, OfferId, Perms};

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
    /// Versi `ClipOffer` berkas yang sedang disiapkan, untuk `ClipResult` saat gagal.
    offer_versions: BTreeMap<(DeviceId, OfferId), u64>,
    failed: BTreeSet<(DeviceId, OfferId)>,
    /// (versi `ClipAnnounce`, token salinan lokal) terakhir yang kita umumkan: dasar
    /// pencocokan `TransferRequest` hub (`files_for_request`).
    announced: Option<(u64, u64)>,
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
            announced: None,
            write_token: None,
            quiet_until: None,
            status: ClipboardStatus::Idle,
            origin: None,
            recipient: None,
            files: BTreeMap::new(),
            offer_versions: BTreeMap::new(),
            failed: BTreeSet::new(),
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
    ) -> Vec<ClipReq> {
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
    fn refresh_perms(&mut self, cx: &mut HookCtx<'_>) -> Vec<ClipReq> {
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
    fn run(&mut self, cx: &mut HookCtx<'_>, outs: Vec<Output>) -> Vec<ClipReq> {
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
                    if let (Message::ClipAnnounce { version, .. }, Some(t)) =
                        (&msg, self.local_token)
                    {
                        self.announced = Some((*version, t));
                    }
                    let _ = cx.send(to, msg);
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
                    let paths = if source == Endpoint::Local {
                        match self.read_local_files(cx) {
                            Some(p) => p,
                            None => {
                                self.status = ClipboardStatus::Failed;
                                continue;
                            }
                        }
                    } else {
                        Vec::new()
                    };
                    reqs.push(ClipReq::NeedFiles {
                        source,
                        version,
                        dst,
                        paths,
                    });
                }
                Output::CancelFiles { peer, offer } => {
                    self.files.remove(&offer);
                    if let Endpoint::Peer(p) = peer {
                        self.offer_versions.remove(&(p, offer));
                        self.failed.remove(&(p, offer));
                    }
                    reqs.push(ClipReq::CancelFiles { peer, offer });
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
        reqs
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

    fn read_local_files(&mut self, cx: &mut HookCtx<'_>) -> Option<Vec<PathBuf>> {
        let r = cx.clipboard().read().ok()?;
        if r.sensitive || Some(r.token) != self.local_token {
            return None;
        }
        match r.content {
            ClipContent::Files(p) if !p.is_empty() => Some(p),
            _ => None,
        }
    }

    // ------------------------------------------------------------ sesi

    pub fn session_up(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        s: ClipSession,
    ) -> Vec<ClipReq> {
        let (mine, theirs) = cx.perms(peer).unwrap_or_default();
        let role = if s.peer_is_controller {
            Role::Controller
        } else {
            Role::Target
        };
        self.peers.insert(
            peer,
            PeerRec {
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

    pub fn session_down(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) -> Vec<ClipReq> {
        self.peers.remove(&peer);
        self.forget_files(peer);
        self.drive(cx, |c, env| c.peer_down(peer, env))
    }

    /// Izin/kepercayaan dicabut (perms berubah menjadi tanpa izin clipboard).
    pub fn revoke(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) -> Vec<ClipReq> {
        self.peers.remove(&peer);
        self.forget_files(peer);
        self.drive(cx, |c, env| c.revoke(peer, env))
    }

    fn forget_files(&mut self, peer: DeviceId) {
        self.offer_versions.retain(|(p, _), _| *p != peer);
        self.failed.retain(|(p, _)| *p != peer);
    }

    // ------------------------------------------------------------ pesan dan perintah

    /// Hanya pesan `Clip*`.
    pub fn on_message(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        msg: &Message,
    ) -> Vec<ClipReq> {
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
        reqs.extend(self.run(cx, outs));
        if let Message::ClipOffer {
            version,
            origin,
            payload,
            ..
        } = msg
        {
            if accepted {
                self.origin = Some(PeerName {
                    device: origin.id,
                    name: origin.name.clone(),
                });
                self.recipient = Some(self.me_name());
                if let ClipPayload::Files { offer } = payload {
                    self.offer_versions.insert((peer, *offer), *version);
                }
            }
        }
        reqs
    }

    /// `ClipboardSend`, `ClipboardPause`, `UpdateSettings`.
    pub fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) -> Vec<ClipReq> {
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
                        cx.emit(send_notice(e));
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

    fn set_paused(&mut self, cx: &mut HookCtx<'_>, on: bool) -> Vec<ClipReq> {
        self.paused = on;
        self.drive(cx, |s, env| s.set_paused(on, env))
    }

    pub fn on_focus_changed(&mut self, cx: &mut HookCtx<'_>, new: FocusView) -> Vec<ClipReq> {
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

    pub fn on_target_lease_changed(
        &mut self,
        cx: &mut HookCtx<'_>,
        active: Option<(DeviceId, LeasePurpose)>,
    ) -> Vec<ClipReq> {
        let mut reqs = self.refresh_perms(cx);
        reqs.extend(self.drive(cx, |s, env| s.on_target_lease_changed(active, env)));
        reqs
    }

    /// `Err(job)` bila bukan job milik bagian clipboard.
    pub fn on_job(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: Box<dyn Any + Send>,
    ) -> Result<Vec<ClipReq>, Box<dyn Any + Send>> {
        let _ = cx;
        Err(job)
    }

    // ------------------------------------------------------------ pemantau

    pub fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant) -> Vec<ClipReq> {
        let mut reqs = self.refresh_perms(cx);
        self.ensure(cx);
        let env = Env {
            now,
            token: cx.clipboard().change_token(),
        };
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
    ) -> io::Result<Vec<ClipReq>> {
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
    pub fn files_offered(
        &mut self,
        cx: &mut HookCtx<'_>,
        dst: Endpoint,
        source: Endpoint,
        version: u64,
        offer: OfferId,
    ) -> Vec<ClipReq> {
        self.drive(cx, |s, env| {
            s.files_offered(dst, source, version, offer, env)
        })
    }

    /// Berkas clipboard dari `from` untuk `offer` sudah ada di `Cache` (`paths`).
    pub fn files_ready(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: DeviceId,
        offer: OfferId,
        paths: Vec<PathBuf>,
    ) -> Vec<ClipReq> {
        if !self.expects_files(from, offer) {
            return Vec::new();
        }
        self.offer_versions.remove(&(from, offer));
        self.files.insert(offer, paths);
        let reqs = self.drive(cx, |s, env| s.files_ready(from, offer, env));
        // Simpan jalur jika tulisan tertunda retry `Busy`; selain itu buang agar tak bocor.
        if !self.sync().has_inflight_files(offer) {
            self.files.remove(&offer);
        }
        reqs
    }

    /// Transfer berkas clipboard gagal/batal.
    pub fn files_failed(
        &mut self,
        cx: &mut HookCtx<'_>,
        from: DeviceId,
        offer: OfferId,
    ) -> Vec<ClipReq> {
        if !self.expects_files(from, offer) {
            return Vec::new();
        }
        self.failed.insert((from, offer));
        self.files.remove(&offer);
        self.offer_versions.remove(&(from, offer));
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
        match self.announced {
            Some((v, t)) if v == version && Some(t) == self.local_token => {
                self.read_local_files(cx)
            }
            _ => None,
        }
    }

    pub fn expects_files(&self, peer: DeviceId, offer: OfferId) -> bool {
        !self.failed.contains(&(peer, offer))
            && self
                .sync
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
    use crate::proto::Origin;
    use crate::proto::RouteClass;
    use crate::testkit::{ClipHandle, MemoryClipboard};

    const ME: DeviceId = [1; 32];
    const HUB: DeviceId = [2; 32];
    const T1: DeviceId = [3; 32];
    const T2: DeviceId = [4; 32];
    const SECRET: &str = "kata-sandi-rahasia-12345";

    struct Host {
        clip: MemoryClipboard,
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
                clip,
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
