//! Subsistem berbagi (clipboard, transfer, clipboard-file, zona drop) lewat
//! `engine::api::SharingHooks` (K-4).
//!
//! Susunan (WS-31):
//! - `sharing.rs` (berkas ini): [`Sharing`] = koordinator. Melacak sesi per peer
//!   (generasi `cx.binding(peer).generation()`), meneruskan kait ke bagian clipboard
//!   (`clip`) dan transfer (`xfer`), menjembatani clipboard-file (`ClipReq`), dan
//!   menerbitkan tampilan parsial `AppState.transfers`/`clipboard`.
//! - `sharing/clip.rs`: `ClipSync` (D-12) + pemantau clipboard + tulis clipboard OS.
//! - `sharing/xfer.rs`: `TransferMgr` (D-13) + pekerja kanal data, parkir, relay.
//!
//! Sebelum `Hello` tiba, peer dianggap pengendali jika izin `mine.control`
//! aktif dan perangkat lokal bukan pengendali. Klaim dalam `Hello` hanya
//! boleh mempersempit izin itu (R-1).

mod clip;
mod xfer;

use std::any::Any;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::engine::api::{
    AppState, EngineCommand, EngineConfig, EngineEvent, HookCtx, MeView, Settings, SharingHooks,
    TailscaleState, TailscaleView, TransferView,
};
use crate::ports::{PermState, PermStatus};
use crate::proto::{DeviceId, FocusView, LeasePurpose, Message, OfferId};
use crate::transport::Connection;

use clip::{ClipReq, ClipSession};
use xfer::Bridge;

/// Laju terbit tampilan untuk perubahan progres semata (4 Hz).
const STATE_EVERY: Duration = Duration::from_millis(250);

struct Sess {
    gen: u64,
    /// `(nama, controller)` dari `Hello` bila sudah tiba.
    hello: Option<(String, bool)>,
    /// Nilai yang diberikan ke `clip.session_up`.
    given: (String, bool),
}

/// Kait berbagi clipboard dan berkas untuk sesi kendali aktif.
pub struct Sharing {
    clip: clip::ClipPart,
    xfer: xfer::XferPart,
    sessions: HashMap<DeviceId, Sess>,
    settings: Settings,
    last: Option<(Vec<TransferView>, crate::engine::api::ClipboardView)>,
    last_emit: Option<Instant>,
    dirty: bool,
}

impl Sharing {
    /// `me` = id perangkat ini (sidik jari identitas); `cfg` memberi `cache_dir`,
    /// `limits`; `settings` memberi nama, `receive_dir`, `auto_accept_files`,
    /// `clipboard_paused`. Perubahan berikutnya lewat `on_command(UpdateSettings)`.
    pub fn new(me: DeviceId, cfg: &EngineConfig, settings: &Settings) -> Self {
        Sharing {
            clip: clip::ClipPart::new(me, settings.name.clone(), settings.clipboard_paused),
            xfer: xfer::XferPart::new(me, cfg, settings),
            sessions: HashMap::new(),
            settings: settings.clone(),
            last: None,
            last_emit: None,
            dirty: false,
        }
    }

    // ------------------------------------------------------------ sesi

    fn controller_of(cx: &HookCtx<'_>, peer: DeviceId, hello: Option<&(String, bool)>) -> bool {
        let mine = cx.perms(peer).map(|(m, _)| m).unwrap_or_default();
        // Klaim `Hello.controller` tak terautentikasi: hanya boleh MEMPERSEMPIT
        // izin lokal (`mine.control`), tak pernah memberi pengendali.
        mine.control && hello.is_none_or(|(_, c)| *c) && !cx.is_controller()
    }

    /// Rekonsiliasi `cx.peers()` + generasi sesi + izin/rute/lease ke clip dan xfer.
    fn reconcile(&mut self, cx: &mut HookCtx<'_>) {
        let live: Vec<(DeviceId, u64)> = cx
            .peers()
            .into_iter()
            .filter_map(|p| {
                cx.binding(p)
                    .filter(|b| b.is_alive())
                    .map(|b| (p, b.generation()))
            })
            .collect();
        let gone: Vec<DeviceId> = self
            .sessions
            .keys()
            .filter(|p| !live.iter().any(|(l, _)| l == *p))
            .copied()
            .collect();
        let mut reqs = Vec::new();
        for p in gone {
            self.sessions.remove(&p);
            reqs.extend(self.clip.session_down(cx, p));
            self.xfer.peer_gone(cx, p);
        }
        for (p, gen) in live {
            if self.sessions.get(&p).is_some_and(|s| s.gen != gen) {
                self.sessions.remove(&p);
                reqs.extend(self.clip.session_down(cx, p));
            }
            if !self.sessions.contains_key(&p) {
                let given = (String::new(), Self::controller_of(cx, p, None));
                reqs.extend(self.clip.session_up(
                    cx,
                    p,
                    ClipSession {
                        name: given.0.clone(),
                        peer_is_controller: given.1,
                        generation: gen,
                    },
                ));
                self.sessions.insert(
                    p,
                    Sess {
                        gen,
                        hello: None,
                        given,
                    },
                );
            }
            let hello = self.sessions[&p].hello.clone();
            let ctrl = Self::controller_of(cx, p, hello.as_ref());
            let role_changed = {
                let s = self.sessions.get_mut(&p).expect("sess ada");
                let changed = s.given.1 != ctrl;
                if changed {
                    s.given.1 = ctrl;
                }
                changed
            };
            if role_changed {
                let s = &self.sessions[&p];
                reqs.extend(self.clip.session_down(cx, p));
                reqs.extend(self.clip.session_up(
                    cx,
                    p,
                    ClipSession {
                        name: s.given.0.clone(),
                        peer_is_controller: ctrl,
                        generation: gen,
                    },
                ));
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
        s.hello = Some((name.to_owned(), controller));
        let want = (
            name.to_owned(),
            Self::controller_of(cx, peer, s.hello.as_ref()),
        );
        if s.given == want {
            return;
        }
        s.given = want.clone();
        let gen = s.gen;
        let mut reqs = self.clip.session_down(cx, peer);
        reqs.extend(self.clip.session_up(
            cx,
            peer,
            ClipSession {
                name: want.0,
                peer_is_controller: want.1,
                generation: gen,
            },
        ));
        self.pump(cx, reqs);
    }

    // ------------------------------------------------------------ jembatan

    /// Proses permintaan clipboard dan jembatan berkas sampai habis.
    fn pump(&mut self, cx: &mut HookCtx<'_>, reqs: Vec<ClipReq>) {
        let mut reqs = reqs;
        for _ in 0..16 {
            let mut next = Vec::new();
            for r in std::mem::take(&mut reqs) {
                match r {
                    ClipReq::NeedFiles {
                        source,
                        version,
                        dst,
                        paths,
                    } => {
                        // `files_offered` SEBELUM manifest selesai: `ClipOffer` harus
                        // sampai ke tujuan lebih dulu daripada `TransferOffer`.
                        if let Some(offer) =
                            self.xfer.clip_need_files(cx, source, version, dst, paths)
                        {
                            next.extend(self.clip.files_offered(cx, dst, source, version, offer));
                        }
                    }
                    ClipReq::CancelFiles { peer, offer } => self.xfer.clip_cancel(cx, peer, offer),
                }
            }
            for b in self.xfer.take_bridges() {
                match b {
                    Bridge::Ready { from, offer, paths } => {
                        next.extend(self.clip.files_ready(cx, from, offer, paths))
                    }
                    Bridge::Failed { from, offer } => {
                        next.extend(self.clip.files_failed(cx, from, offer))
                    }
                }
            }
            if next.is_empty() {
                return;
            }
            reqs = next;
        }
    }

    // ------------------------------------------------------------ tampilan

    fn publish(&mut self, cx: &mut HookCtx<'_>) {
        let now = cx.now();
        let views = self.xfer.views();
        let cv = self.clip.view();
        let cur = (views, cv);
        if self.last.as_ref() == Some(&cur) {
            self.dirty = false;
            return;
        }
        let strip = |v: &[TransferView]| -> Vec<TransferView> {
            v.iter()
                .cloned()
                .map(|mut t| {
                    t.done = 0;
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
            self.dirty = true;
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
        self.dirty = false;
        cx.emit(EngineEvent::State(st));
    }
}

impl SharingHooks for Sharing {
    fn on_message(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId, msg: &Message) {
        self.reconcile(cx);
        let mut reqs = Vec::new();
        match msg {
            Message::Hello {
                name, controller, ..
            } => self.on_hello(cx, peer, name, *controller),
            Message::ClipAnnounce { .. }
            | Message::ClipFetch { .. }
            | Message::ClipData { .. }
            | Message::ClipOffer { .. }
            | Message::ClipResult { .. } => reqs.extend(self.clip.on_message(cx, peer, msg)),
            Message::TransferRequest {
                offer,
                version,
                destination,
            } => {
                if let Some(paths) = self.clip.files_for_request(cx, *version) {
                    self.xfer
                        .on_transfer_request(cx, peer, *offer, *destination, paths);
                } else {
                    let _ = cx.send(
                        peer,
                        Message::TransferCancel {
                            offer: *offer,
                            why: crate::proto::CancelReason::Error,
                        },
                    );
                }
            }
            Message::TransferOffer {
                offer, destination, ..
            } => {
                let expects = self.clip.expects_files(peer, *offer);
                let _ = destination;
                self.xfer.on_message(cx, peer, msg, expects);
            }
            Message::TransferAnswer { .. }
            | Message::TransferCancel { .. }
            | Message::TransferVerified { .. }
            | Message::TransferDone { .. } => self.xfer.on_message(cx, peer, msg, false),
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
                reqs.extend(self.clip.on_command(cx, cmd));
            }
            EngineCommand::UpdateSettings(s) => {
                self.settings = s.clone();
                reqs.extend(self.clip.on_command(cx, cmd));
                self.xfer.on_command(cx, cmd);
            }
            EngineCommand::Forget { peer } => {
                // B-3: kepercayaan dicabut. Engine meneruskan perintah ini SEBELUM
                // membuang keadaan peer (T5): izin lama dan sesi masih terbaca. Isi
                // clipboard milik peer dilepas dan semua tawaran yang melibatkannya
                // dibatalkan (staging bersih, bukan `Suspended`); `on_peer_gone`
                // menyusul dan tinggal membersihkan sisa sesi.
                reqs.extend(self.clip.revoke(cx, *peer));
                self.xfer.on_command(cx, cmd);
            }
            EngineCommand::SetPerms { .. } => {
                // Izin dibaca ulang seketika: `reconcile` (awal fungsi) memberi izin baru
                // ke mgr transfer (pencabutan membatalkan), clip membacanya di sini.
                // Peer terputus tidak terlihat `reconcile`: xfer menerapkannya ke mgr.
                reqs.extend(self.clip.on_command(cx, cmd));
                self.xfer.on_command(cx, cmd);
            }
            EngineCommand::SendFiles { .. }
            | EngineCommand::AnswerTransfer { .. }
            | EngineCommand::ResolveTransfer { .. }
            | EngineCommand::CancelTransfer { .. } => self.xfer.on_command(cx, cmd),
            _ => {}
        }
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_focus_changed(&mut self, cx: &mut HookCtx<'_>, _old: FocusView, new: FocusView) {
        self.reconcile(cx);
        let reqs = self.clip.on_focus_changed(cx, new);
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_target_lease_changed(
        &mut self,
        cx: &mut HookCtx<'_>,
        active: Option<(DeviceId, LeasePurpose)>,
    ) {
        self.reconcile(cx);
        let reqs = self.clip.on_target_lease_changed(cx, active);
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn on_peer_gone(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        // Sesi lama berakhir; bila peer sudah tersambung ulang, `reconcile` melihat
        // generasi baru.
        if self.sessions.remove(&peer).is_some() {
            let reqs = self.clip.session_down(cx, peer);
            self.xfer.peer_gone(cx, peer);
            self.pump(cx, reqs);
        }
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
        let reqs = match self.clip.on_job(cx, job) {
            Ok(r) => r,
            Err(job) => {
                let _ = self.xfer.on_job(cx, job);
                Vec::new()
            }
        };
        self.pump(cx, reqs);
        self.publish(cx);
    }

    fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant) {
        self.reconcile(cx);
        self.xfer.tick(cx, now);
        let reqs = self.clip.tick(cx, now);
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
    fn generasi_berganti_menyegarkan_sesi_dan_menerbitkan_state_parsial() {
        let tmp = TempDir::new("share-gen");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut s = sharing(tmp.path());
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
        }
        assert_eq!(s.sessions[&P].gen, 1);
        h.reconnect(P, 2);
        {
            let mut cx = HookCtx::new(&mut h);
            s.tick(&mut cx, Instant::now());
        }
        assert_eq!(s.sessions[&P].gen, 2);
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

    /// R-1: `Hello.controller` adalah klaim diri peer; tanpa izin `control` lokal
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
                    explicit: true,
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
        assert_eq!(handle.content(), ClipContent::Empty, "explicit ditolak");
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

    /// R-1: dengan izin `control` lokal, klaim benar tetap berfungsi, klaim salah
    /// mempersempit.
    #[test]
    fn controller_of_klaim_hanya_mempersempit() {
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let cx = HookCtx::new(&mut h);
        assert!(!Sharing::controller_of(
            &cx,
            P,
            Some(&(String::new(), true))
        ));
        h.peers.get_mut(&P).unwrap().perms.control = true;
        let cx = HookCtx::new(&mut h);
        assert!(Sharing::controller_of(&cx, P, None));
        assert!(Sharing::controller_of(&cx, P, Some(&(String::new(), true))));
        assert!(!Sharing::controller_of(
            &cx,
            P,
            Some(&(String::new(), false))
        ));
    }
}
