//! Thread pengendali. Memiliki router, sumber input dan lease keluar.

mod capture;
mod edges;
mod lease;

#[cfg(test)]
pub(super) use capture::bridge;
use capture::{probe, CaptureRecovery, RestoreCapture};

use super::*;
use crate::broadcast::TargetInput;
use crate::control_session::{ControllerLease, Outbound};
use crate::ports::ChordAction;
use crate::proto::Message;
use crate::router::{Router, RouterIn, RouterOut};
use crate::shared::{Act, Shared};
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, RecvTimeoutError};

/// Satu koneksi kendali ke peer (sisi pengendali).
pub(super) struct PeerCtl {
    pub(super) gen: u64,
    mux: MuxHandle,
    lease: ControllerLease,
    input_ready: bool,
    pointer_absolute: bool,
    swap_ctrl_cmd: bool,
    broadcast_approved: bool,
    /// Bendera `shared` peer dari aktor. Berlaku hanya bersama setelan sendiri
    /// (`Ctl::is_shared`): setelah setelan diubah, bendera ini basi sampai sesi
    /// tersambung ulang.
    shared: bool,
    /// `Hello.monitors` peer. Router menerimanya lewat `LayoutApplied` dari aktor.
    monitors: Vec<MonitorInfo>,
    timing: LeaseTiming,
    /// `req` router yang kini tertunda atau aktif di `lease`.
    pub(super) cur: Option<(u64, LeasePurpose)>,
    /// `req` yang baru diminta tetapi `LeaseRequest`-nya belum terkirim
    /// (ditahan `ControllerLease` karena permintaan lama kedaluwarsa-tertunda).
    want: Option<(u64, LeasePurpose)>,
    /// `end()` pada lease aktif: `LeaseEnded { id }` yang menyusul disintesis
    /// menjadi `Ended` untuk router (aturan 1).
    pub(super) ending: Option<(SessionId, (u64, LeasePurpose))>,
}

impl PeerCtl {
    /// `shared_mode` = setelan pointer bersama host ini.
    fn params(&self, shared_mode: bool) -> PeerParams {
        PeerParams {
            connection: self.gen,
            input_ready: self.input_ready,
            pointer_absolute: self.pointer_absolute,
            grant_timeout: self.timing.2,
            lease_lifetime: self.timing.0,
            swap_ctrl_cmd: self.swap_ctrl_cmd,
            broadcast_approved: self.broadcast_approved,
            shared: self.shared && shared_mode,
        }
    }
}

/// Keadaan thread pengendali. Murni terhadap waktu (`now` disuntik) agar tes
/// dapat menjalankannya serempak dengan jam manual; thread hanya memutar
/// [`ctl_main`].
pub(super) struct Ctl {
    self_id: DeviceId,
    pub(super) fence: Option<u64>,
    ev: EvTx,
    /// Pengirim ke kanal masukan sendiri (untuk pekerja `InputSource::start`).
    me: Sender<CtlIn>,
    /// Kanal thread tujuan: grant lease bersama dan `EndShared` (aturan 10).
    tgt: Sender<TgtIn>,
    controlling: Arc<AtomicBool>,
    latency: Option<Arc<LatencyLog>>,
    source: Arc<Mutex<Box<dyn InputSource>>>,
    pub(super) source_caps: SourceCaps,
    pub(super) router: Router,
    edges: edges::Edges,
    capture: Option<Box<dyn CaptureControl>>,
    /// Pengguna menyalakan sumber (tetap benar setelah `Stopped`, untuk `RestartSource`).
    want_source: bool,
    pub(super) starting: bool,
    source_gen: u64,
    captured_pending: Arc<AtomicUsize>,
    bridge_stop: Option<Arc<AtomicBool>>,
    pub(super) source_workers: Vec<std::thread::JoinHandle<()>>,
    chord: Chord,
    /// `settings.shared_pointer` (`CtlCmd::SetShared`).
    shared: bool,
    /// Keyakinan pemegang pointer bersama; diam selagi `shared` mati.
    pub(super) belief: Shared,
    /// Chord darurat/pengguna meminta kembali: klaim setelah router `Local`.
    claim_after: bool,
    locked: bool,
    resumed_at: Option<Instant>,
    recovery: Option<CaptureRecovery>,
    watchdog: Option<Duration>,
    pub(super) peers: BTreeMap<DeviceId, PeerCtl>,
    /// Antrean anggota Broadcast: `peer -> (req, antrean)`.
    pub(super) members: BTreeMap<DeviceId, (u64, TargetInput)>,
    last_broadcast: u64,
    pub(super) broadcast_attempt: Option<u64>,
    waiting_members: Vec<DeviceId>,
    pending_focus: Option<(DeviceId, u64)>,
    #[cfg(feature = "dev-hooks")]
    routing_capture: u64,
    inputs: u64,
}

impl Ctl {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        self_id: DeviceId,
        ev: EvTx,
        me: Sender<CtlIn>,
        tgt: Sender<TgtIn>,
        controlling: Arc<AtomicBool>,
        latency: Option<Arc<LatencyLog>>,
        source: Box<dyn InputSource>,
        chord: Chord,
        watchdog: Option<Duration>,
    ) -> Ctl {
        let source_caps = source.caps();
        Ctl {
            self_id,
            fence: None,
            edges: edges::Edges::new(ev.diagnostics.clone()),
            ev,
            me,
            tgt,
            controlling,
            latency,
            source: Arc::new(Mutex::new(source)),
            source_caps,
            router: Router::new(self_id, source_caps),
            capture: None,
            want_source: false,
            starting: false,
            source_gen: 0,
            captured_pending: Arc::new(AtomicUsize::new(0)),
            bridge_stop: None,
            source_workers: Vec::new(),
            chord,
            shared: false,
            belief: Shared::new(self_id),
            claim_after: false,
            locked: false,
            resumed_at: None,
            recovery: None,
            watchdog,
            peers: BTreeMap::new(),
            members: BTreeMap::new(),
            last_broadcast: 0,
            broadcast_attempt: None,
            waiting_members: Vec::new(),
            pending_focus: None,
            #[cfg(feature = "dev-hooks")]
            routing_capture: 0,
            inputs: 0,
        }
    }

    /// Tenggat terdekat: `ControllerLease` tiap peer, router, dan coba-ulang follow.
    fn next_deadline(&self) -> Option<Instant> {
        self.peers
            .values()
            .filter_map(|p| p.lease.next_deadline())
            .chain(self.router.next_deadline())
            .chain(self.edges.deadline())
            .chain(self.belief.next_deadline())
            .chain(self.recovery.as_ref().and_then(|r| r.next))
            .min()
    }

    /// Proses satu masukan. `false` = thread harus berhenti (`Shutdown`).
    pub(super) fn on_in(&mut self, m: CtlIn, now: Instant) -> bool {
        let mut q = VecDeque::new();
        match m {
            CtlIn::Network => unreachable!("handled by worker"),
            CtlIn::Cmd(CtlCmd::Shutdown) => {
                self.shutdown(now);
                return false;
            }
            CtlIn::Cmd(c) => self.on_cmd(c, now, &mut q),
            CtlIn::Lease { peer, gen, item } => self.on_lease(peer, gen, item, now, &mut q),
            CtlIn::Captured { gen, item } => {
                self.captured_pending.fetch_sub(1, Ordering::AcqRel);
                self.on_captured(gen, item, now, &mut q);
            }
            CtlIn::SourceReady { gen, res } => self.on_source_ready(gen, res),
            CtlIn::Injected { pos, dx, dy, held } => {
                // Hanya pemegang yang diam yang menilai tepi; umpan yang tiba
                // setelah host ini berhenti `Local` (atau selagi drag) dibuang.
                let idle = self.shared
                    && !self.control_blocked()
                    && self.capture.is_some()
                    && self.router.is_local()
                    && self.router.capture_mode() == CaptureMode::Observe;
                if let (Some((x, y)), false, true) = (pos, held, idle) {
                    q.push_back(RouterIn::Injected { x, y, dx, dy });
                }
            }
            CtlIn::FollowerExpired => {
                let acts = self.belief.reassert();
                self.act(acts, &mut q);
            }
        }
        self.settle(&mut q, now);
        true
    }

    /// Jalankan tenggat yang jatuh tempo (`ControllerLease::tick`, `Router::tick`).
    pub(super) fn tick(&mut self, now: Instant) {
        let mut q = VecDeque::new();
        let mut acted = false;
        if self
            .recovery
            .as_ref()
            .and_then(|r| r.next)
            .is_some_and(|t| t <= now)
        {
            self.retry_release(now, &mut q);
            acted = true;
        }
        let due: Vec<DeviceId> = self
            .peers
            .iter()
            .filter(|(_, p)| p.lease.next_deadline().is_some_and(|d| now >= d))
            .map(|(k, _)| *k)
            .collect();
        for peer in due {
            let Some(p) = self.peers.get_mut(&peer) else {
                continue;
            };
            let out = p.lease.tick(now);
            self.handle_out(peer, out, now, &mut q);
            acted = true;
        }
        if self.router.next_deadline().is_some_and(|d| now >= d) {
            let outs = self.router.tick(now, probe(&self.capture));
            self.apply(outs, &mut q, now, Some(EdgeFailure::Timeout));
            acted = true;
        }
        self.edges.tick(now, &self.ev);
        if self.belief.next_deadline().is_some_and(|d| now >= d) {
            let acts = self.belief.tick(now);
            self.act(acts, &mut q);
            acted = true;
        }
        if acted {
            self.settle(&mut q, now);
        }
    }

    // ------------------------------------------------------------ perintah

    fn on_cmd(&mut self, cmd: CtlCmd, now: Instant, q: &mut VecDeque<RouterIn>) {
        match cmd {
            CtlCmd::EdgeAttempts(reply) => {
                reply.send(Ok(crate::engine::api::Reply::EdgeAttempts {
                    attempts: self.edge_attempts(now),
                }));
            }
            CtlCmd::PollSource => self.poll_source(),
            CtlCmd::Fence { epoch, until, ack } => {
                let idle = now < until
                    && self.fence.is_none()
                    && self.router.is_local()
                    && !self.starting
                    && self.recovery.is_none()
                    && self.router.capture_mode() == CaptureMode::Observe
                    && self.members.is_empty()
                    // The last belief survives disabling sharing or losing a
                    // peer. Neither can produce a new follow request.
                    && self.belief.holder().is_none_or(|holder| {
                        holder == self.self_id || !self.shared || !self.belief.usable(holder)
                    })
                    && self.peers.values().all(|p| {
                        p.cur.is_none()
                            && p.want.is_none()
                            && p.ending.is_none()
                            // A cancelled or expired request can only answer a
                            // late Grant with End. Its cleanup timer is harmless.
                            && !p.lease.is_active()
                    });
                if idle {
                    self.fence = Some(epoch);
                    // FIFO after every shared grant already forwarded by this worker.
                    let _ = self
                        .tgt
                        .send(TgtIn::Cmd(TgtCmd::Fence { epoch, until, ack }));
                } else {
                    let _ = ack.send((epoch, false));
                }
            }
            CtlCmd::Unfence(epoch) => {
                if self.fence == Some(epoch) {
                    self.fence = None;
                    let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::Unfence(epoch)));
                }
            }
            CtlCmd::PeerUp(up) => self.peer_up(up, now, q),
            CtlCmd::PeerDown { peer, gen } => {
                if self.peers.get(&peer).is_some_and(|p| p.gen == gen) {
                    self.peers.remove(&peer);
                    self.members.remove(&peer);
                    self.belief.peer_down(peer);
                    q.push_back(RouterIn::PeerOffline { peer });
                }
            }
            CtlCmd::PeerParams {
                peer,
                gen,
                input_ready,
                pointer_absolute,
                swap_ctrl_cmd,
                broadcast_approved,
                monitors,
                shared,
            } => {
                let was = self.is_shared(peer);
                let mode = self.shared;
                if let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) {
                    p.shared = shared;
                    p.input_ready = input_ready;
                    p.pointer_absolute = pointer_absolute;
                    p.swap_ctrl_cmd = swap_ctrl_cmd;
                    p.broadcast_approved = broadcast_approved;
                    p.monitors = monitors;
                    q.push_back(RouterIn::PeerOnline {
                        peer,
                        params: p.params(mode),
                    });
                }
                self.sync_shared(peer, was, now, q);
            }
            CtlCmd::LayoutApplied {
                geometry,
                local_monitors,
                peer_monitors,
            } => q.push_back(RouterIn::LayoutApplied {
                geometry,
                local_monitors,
                peer_monitors,
            }),
            CtlCmd::Focus(target, request_id) => {
                // A second tagged request cannot inherit or replace a switch
                // already in progress, even when it names the same peer.
                let busy = self.control_blocked()
                    || (request_id.is_some() && self.router.switching_focus().is_some());
                if matches!(target, FocusTarget::Peer(_)) && (self.capture.is_none() || busy) {
                    self.ev.ctl(CtlEvent::Unavailable {
                        action: UnavailableAction::Focus(target),
                        reason: if busy {
                            UnavailableReason::Busy
                        } else {
                            UnavailableReason::NoSource
                        },
                    });
                    if let Some(id) = request_id {
                        self.ev.ctl(CtlEvent::FocusRequestFinished(id));
                    }
                } else {
                    if let (FocusTarget::Peer(peer), Some(id)) = (target, request_id) {
                        self.pending_focus = Some((peer, id));
                    }
                    // C3: pengguna menarik pointer ke sini selagi mengikuti.
                    self.claim_after |=
                        matches!(target, FocusTarget::Local) && self.belief.following().is_some();
                    q.push_back(RouterIn::Focus(target));
                }
            }
            CtlCmd::BroadcastStart { members, mode } => {
                if !members.is_empty() && (self.capture.is_none() || self.control_blocked()) {
                    self.last_broadcast += 1;
                    self.ev.ctl(CtlEvent::BroadcastEnded(self.last_broadcast));
                    self.ev.ctl(CtlEvent::Unavailable {
                        action: UnavailableAction::Broadcast,
                        reason: if self.control_blocked() {
                            UnavailableReason::Busy
                        } else {
                            UnavailableReason::NoSource
                        },
                    });
                } else {
                    q.push_back(RouterIn::BroadcastStart { members, mode });
                }
            }
            CtlCmd::BroadcastStop => q.push_back(RouterIn::BroadcastStop),
            CtlCmd::ReturnLocal => q.push_back(RouterIn::Captured(Captured::Chord(
                ChordAction::ReturnLocal,
            ))),
            CtlCmd::SetController(on) => self.set_controller(on, q),
            CtlCmd::SetChord(chord) => {
                if let Some(c) = &self.capture {
                    // Chord tidak sah ditolak sumber; yang lama tetap berlaku.
                    let _ = c.set_chord(&chord);
                }
                self.chord = chord;
            }
            CtlCmd::SetShared(on) => self.set_shared(on, now, q),
            CtlCmd::SharedOnly(on) => q.push_back(RouterIn::SharedOnly(on)),
            CtlCmd::TakeOver => {
                // Ordered after all previously queued SharedGrant commands.
                let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::End {
                    why: EndReason::Takeover,
                }));
            }
            CtlCmd::SetLocked(locked) => {
                if self.locked && !locked {
                    // Capture runs on a separate thread. Its backlog can
                    // arrive after the desktop has already resumed.
                    self.resumed_at = Some(now);
                    self.router.resume_observation();
                }
                self.locked = locked;
                if locked {
                    self.claim_after = false;
                    q.push_back(RouterIn::Focus(FocusTarget::Local));
                }
                // `SharedGrant` yang antre sebelum kunci bisa dikabulkan SETELAH
                // `End { Locked }` aktor lewat di thread tujuan: akhiri lagi dari
                // sini, di belakang `Grant` kita sendiri (kanal FIFO).
                if locked && self.shared {
                    let why = EndReason::Locked;
                    let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::End { why }));
                }
                let acts = self.belief.set_locked(locked, now);
                self.act(acts, q);
            }
            CtlCmd::SharedGrant { peer, gen, purpose } => {
                self.shared_grant(peer, gen, purpose, now, q)
            }
            CtlCmd::RestartSource => {
                if self.want_source && self.capture.is_none() && !self.starting {
                    self.start_source();
                }
            }
            CtlCmd::Shutdown => {}
        }
    }

    fn peer_up(&mut self, up: PeerUp, now: Instant, q: &mut VecDeque<RouterIn>) {
        // Parameter lease tak sah: peer tidak didaftarkan, sehingga fokus ke sana
        // ditolak router (`PeerOffline`) dan lease tidak pernah dimulai.
        let Some(lease) = ControllerLease::new(up.timing) else {
            return;
        };
        if self.peers.contains_key(&up.peer) {
            self.members.remove(&up.peer);
            self.belief.peer_down(up.peer);
            q.push_back(RouterIn::PeerOffline { peer: up.peer });
        }
        let p = PeerCtl {
            gen: up.gen,
            mux: up.mux,
            lease,
            input_ready: up.input_ready,
            pointer_absolute: up.pointer_absolute,
            swap_ctrl_cmd: up.swap_ctrl_cmd,
            broadcast_approved: up.broadcast_approved,
            shared: up.shared,
            monitors: up.monitors,
            timing: up.timing,
            cur: None,
            want: None,
            ending: None,
        };
        q.push_back(RouterIn::PeerOnline {
            peer: up.peer,
            params: p.params(self.shared),
        });
        self.peers.insert(up.peer, p);
        self.sync_shared(up.peer, false, now, q);
    }

    // ------------------------------------------------------------ pointer bersama

    fn set_shared(&mut self, on: bool, now: Instant, q: &mut VecDeque<RouterIn>) {
        if on == self.shared {
            return;
        }
        self.shared = on;
        if !on {
            // FIFO yang sama dengan Grant. Semua grant lama ikut
            // diakhiri, permintaan berikutnya ditolak oleh is_shared.
            let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::DisableShared));
        }
        if let Some(c) = &self.capture {
            c.set_hide_cursor(on);
        }
        // Setelan sendiri ikut menentukan `shared` tiap peer (bendera
        // per peer basi sampai sesi tersambung ulang).
        let mut acts = self.belief.set_enabled(on, now);
        for (peer, p) in self.peers.iter().filter(|(_, p)| p.shared) {
            q.push_back(RouterIn::PeerOnline {
                peer: *peer,
                params: p.params(on),
            });
            if on {
                acts.extend(self.belief.peer_up(*peer, now));
            } else {
                self.belief.peer_down(*peer);
            }
        }
        self.act(acts, q);
    }

    /// Peer ikut pointer bersama: setelan sendiri DAN bendera per peer.
    fn is_shared(&self, peer: DeviceId) -> bool {
        self.shared && self.peers.get(&peer).is_some_and(|p| p.shared)
    }

    /// Samakan keanggotaan `peer` di keyakinan setelah `shared`-nya mungkin berubah.
    fn sync_shared(&mut self, peer: DeviceId, was: bool, now: Instant, q: &mut VecDeque<RouterIn>) {
        let is = self.is_shared(peer);
        if is && !was {
            let acts = self.belief.peer_up(peer, now);
            self.act(acts, q);
        } else if was && !is {
            self.belief.peer_down(peer);
            // Seperti pada kunci: slot yang dikabulkan dari `SharedGrant` lama
            // setelah `EndPeer { Revoked }` aktor tidak boleh tertinggal.
            let why = EndReason::Revoked;
            let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::EndSlot { peer, why }));
            // Sesi follow ke peer yang tak lagi bersama tidak dibiarkan hidup.
            if self.router.heading() == Some(peer) {
                q.push_back(RouterIn::Focus(FocusTarget::Local));
            }
        }
    }

    /// Jalankan `Act` keyakinan berurutan.
    fn act(&mut self, acts: Vec<Act>, q: &mut VecDeque<RouterIn>) {
        for a in acts {
            match a {
                Act::Announce { to, belief } => {
                    if let Some(p) = self.peers.get(&to) {
                        // Hilang di jalan tidak apa: coba-ulang follow mengirimnya lagi.
                        let _ = p.mux.send_msg(Message::Holder {
                            holder: belief.holder,
                            epoch: belief.epoch,
                        });
                    }
                }
                // Tanpa sumber berjalan tidak ada yang diteruskan, dan sesi klasik
                // (ke peer non-bersama) tidak direbut; coba-ulang sudah terjadwal.
                Act::Follow(peer) => {
                    let free = self.router.heading().is_none_or(|h| self.is_shared(h));
                    if self.capture.is_some() && free && !self.control_blocked() {
                        q.push_back(RouterIn::Follow { peer });
                    }
                }
                Act::Local => q.push_back(RouterIn::Focus(FocusTarget::Local)),
                Act::HolderChanged(holder) => {
                    self.ev.ctl(CtlEvent::Holder(holder));
                }
            }
        }
    }

    /// Keputusan grant untuk peer bersama (aturan 10). `Follow`: hanya bila
    /// router `Local`. `Focus` ("pointer pindah ke sini"): `Local`, atau mengalah
    /// dulu bila host ini sedang mengikuti/menuju `peer` yang diyakini pemegang.
    /// Selain itu `LeaseDenied { Busy }` + keyakinan saya. Mengalah TIDAK mengklaim.
    fn shared_grant(
        &mut self,
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        // Sesi itu sudah mati: tidak ada yang menunggu jawaban.
        if self.peers.get(&peer).is_none_or(|p| p.gen != gen) {
            return;
        }
        let grant = self.fence.is_none()
            && !self.control_blocked()
            && self.is_shared(peer)
            && match purpose {
                LeasePurpose::Follow => self.router.is_local(),
                LeasePurpose::Focus => self.router.is_local() || self.yield_to(peer, now),
                LeasePurpose::Broadcast { .. } => false,
            };
        // Kanal FIFO thread tujuan mengurutkan "lepas capture, baru terima suntikan".
        if grant
            && self
                .tgt
                .send(TgtIn::Cmd(TgtCmd::Grant {
                    peer,
                    gen,
                    purpose,
                    shared: true,
                }))
                .is_ok()
        {
            return;
        }
        // Jendela setelah setelan diubah (bendera per peer basi): `Follow` ke
        // host yang tidak ikut pointer bersama tetap `Unsupported`.
        let why = if purpose == LeasePurpose::Follow && !self.is_shared(peer) {
            DenyReason::Unsupported
        } else {
            DenyReason::Busy
        };
        if let Some(p) = self.peers.get(&peer) {
            let _ = p.mux.send_msg(Message::LeaseDenied { why });
        }
        let acts = self.belief.denied_request(peer).into_iter().collect();
        self.act(acts, q);
    }

    /// Mengalah kepada `peer` (pemegang yang diyakini) yang menyerahkan pointer
    /// ke sini: kembali lokal dan lepas capture secara sinkron. `false` bila
    /// router tidak sedang mengikuti/menuju `peer` atau pelepasan gagal.
    fn yield_to(&mut self, peer: DeviceId, now: Instant) -> bool {
        if self.router.heading() != Some(peer) || self.belief.holder() != Some(peer) {
            return false;
        }
        let mut q = VecDeque::from([RouterIn::Focus(FocusTarget::Local)]);
        self.settle(&mut q, now);
        self.router.is_local() && !self.control_blocked()
    }

    /// Tunggu konfirmasi bahwa tujuan aman untuk masuk ke Suppress.
    fn prepare_suppress(&self) -> bool {
        let (ack, done) = mpsc::channel();
        self.tgt.send(TgtIn::Cmd(TgtCmd::EndShared { ack })).is_ok()
            && done.recv_timeout(END_SHARED_WAIT).unwrap_or(false)
    }

    // ------------------------------------------------------------ router

    /// Jalankan masukan hingga tidak ada keluaran yang menghasilkan masukan baru,
    /// lalu kuras antrean Broadcast dan segarkan bendera `controlling`.
    fn settle(&mut self, q: &mut VecDeque<RouterIn>, now: Instant) {
        loop {
            while let Some(input) = q.pop_front() {
                #[cfg(feature = "dev-hooks")]
                {
                    self.routing_capture =
                        if matches!(input, RouterIn::Captured(Captured::Input { .. })) {
                            self.inputs
                        } else {
                            0
                        };
                }
                let start = match &input {
                    RouterIn::BroadcastStart { members, mode } => Some((members.clone(), *mode)),
                    _ => None,
                };
                let injected = matches!(input, RouterIn::Injected { .. });
                let cause = self.edges.cause(&input, now, &self.ev);
                let outs = self.router.handle(input, now, probe(&self.capture));
                self.observe_edge(injected, now);
                if let Some((members, mode)) = start {
                    self.last_broadcast += 1;
                    let attempt = self.last_broadcast;
                    if outs.iter().any(|o| {
                        matches!(
                            o,
                            RouterOut::Unavailable {
                                action: UnavailableAction::Broadcast,
                                ..
                            }
                        )
                    }) {
                        // A rejected reselect must not replace the pending attempt.
                        self.ev.ctl(CtlEvent::BroadcastEnded(attempt));
                    } else {
                        let replaced = self.broadcast_attempt.replace(attempt);
                        self.waiting_members = members.iter().map(|(peer, _)| *peer).collect();
                        self.ev.ctl(CtlEvent::BroadcastStarted {
                            attempt,
                            members,
                            mode,
                        });
                        if let Some(prev) = replaced {
                            self.ev.ctl(CtlEvent::BroadcastEnded(prev));
                        }
                    }
                }
                self.apply(outs, q, now, cause);
            }
            // Finish releasing input and leases before touching the portal.
            // Activations already queued are still rejected in on_captured.
            let changes = self.router.suspend_barriers(self.control_blocked());
            if !changes.is_empty() {
                self.apply(changes, q, now, None);
            }
            self.drain_members(now, q);
            // C2/C3 (W1): klaim baru setelah router benar-benar `Local`.
            if std::mem::take(&mut self.claim_after)
                && self.router.is_local()
                && !self.control_blocked()
            {
                let acts = self.belief.claim();
                self.act(acts, q);
            }
            if q.is_empty() {
                break;
            }
        }
        // The last request can fail without ever changing the visible focus.
        if let Some((peer, id)) = self.pending_focus {
            if self.router.switching_focus() != Some(peer) {
                self.pending_focus = None;
                self.ev.ctl(CtlEvent::FocusRequestFinished(id));
            }
        }
        if !self.router.broadcasting() {
            self.waiting_members.clear();
            if let Some(attempt) = self.broadcast_attempt.take() {
                self.ev.ctl(CtlEvent::BroadcastEnded(attempt));
            }
        } else if let Some(attempt) = self.broadcast_attempt {
            // Joined members are reported by FocusChanged. A pending peer
            // can disappear without a grant or a focus change.
            self.waiting_members.retain(|&peer| {
                if self.members.contains_key(&peer) {
                    return false;
                }
                if self.router.broadcast_selected(peer) {
                    return true;
                }
                self.ev.ctl(CtlEvent::BroadcastRemoved { attempt, peer });
                false
            });
        }
        self.refresh_controlling();
    }

    fn apply(
        &mut self,
        outs: Vec<RouterOut>,
        q: &mut VecDeque<RouterIn>,
        now: Instant,
        mut cause: Option<EdgeFailure>,
    ) {
        let mut entered = None;
        let mut entry = None;
        let mut capture_failure = None;
        for out in outs {
            // Pertahankan efek cleanup dari batch yang sama, termasuk EndLease.
            if capture_failure.is_some() && out.requires_capture() {
                continue;
            }
            match out {
                RouterOut::RequestLease { peer, req, purpose } => {
                    self.request_lease(peer, req, purpose, now, q)
                }
                RouterOut::Send { peer, input } => {
                    self.send_input(peer, input, false, now, q);
                }
                RouterOut::SendEntry { peer, input } => {
                    entry = Some(self.send_input(peer, input, true, now, q));
                }
                RouterOut::EndLease { peer, req } => self.end_lease(peer, req, now),
                RouterOut::SetCapture(mode) => {
                    if mode == CaptureMode::Observe {
                        lat(&self.latency, None, LatencyEvent::CaptureMode, 0);
                        self.restore_capture(RestoreCapture::Observe, now);
                        continue;
                    }
                    // Berhenti menjadi pemegang (aturan 10): lease bersama di
                    // tujuan diakhiri dan diakui SEBELUM input lokal ditahan.
                    let result =
                        if self.control_blocked() || (self.shared && !self.prepare_suppress()) {
                            Err(io::Error::from(io::ErrorKind::TimedOut))
                        } else {
                            self.set_capture(mode)
                        };
                    match result {
                        Ok(()) => {
                            let at = self
                                .capture
                                .as_ref()
                                .and_then(|c| c.suppress_started_at())
                                .unwrap_or_else(Instant::now);
                            self.router.capture_confirmed(at);
                        }
                        Err(e) => {
                            capture_failure = Some(e.kind());
                            cause = Some(EdgeFailure::Suppress);
                        }
                    }
                }
                RouterOut::SetBarriers { rev, barriers } => {
                    if let Some(c) = &self.capture {
                        // Tidak fatal: tanpa penghalang hanya tidak ada `Activated`.
                        let _ = c.set_barriers(rev, &barriers);
                    }
                }
                RouterOut::Release { activation, at } => {
                    if activation.is_none() {
                        lat(&self.latency, None, LatencyEvent::CaptureMode, 0);
                    }
                    self.restore_capture(RestoreCapture::Release { activation, at }, now);
                }
                RouterOut::WarpLocal { x, y } => {
                    if self.source_caps.pointer_observe {
                        if let Some(c) = &self.capture {
                            capture_failure = c.park_cursor(x, y).err().map(|e| e.kind());
                            if capture_failure.is_some() {
                                cause = Some(EdgeFailure::Park);
                            }
                        }
                    }
                }
                RouterOut::FocusChanged(view) => {
                    match &view {
                        FocusView::Local => {
                            self.edges.leave();
                            lat(&self.latency, None, LatencyEvent::FocusLocal, 0);
                            self.belief.on_became_local(now);
                        }
                        FocusView::Peer(p) => {
                            entered = Some(*p);
                            if self.is_shared(*p) {
                                let focus = self
                                    .peers
                                    .get(p)
                                    .and_then(|pc| pc.cur)
                                    .is_some_and(|(_, purpose)| purpose == LeasePurpose::Focus);
                                if focus {
                                    // W2: pointer baru saja diserahkan ke `p`.
                                    let acts = self.belief.handed_off(*p, now);
                                    self.act(acts, q);
                                } else {
                                    self.belief.on_following(*p, now);
                                }
                            }
                        }
                        FocusView::Broadcast { .. } => {}
                    }
                    self.ev.ctl(CtlEvent::Focus(view));
                }
                RouterOut::BroadcastJoined {
                    peer, req, queue, ..
                } => {
                    self.members.insert(peer, (req, queue));
                }
                RouterOut::Unavailable { action, reason } => {
                    if self.edges.pending()
                        && matches!(action, UnavailableAction::Focus(_))
                        && matches!(
                            reason,
                            UnavailableReason::Held
                                | UnavailableReason::PeerOffline
                                | UnavailableReason::TargetNotReady
                        )
                    {
                        cause = Some(match reason {
                            UnavailableReason::Held => EdgeFailure::Held,
                            UnavailableReason::TargetNotReady => {
                                EdgeFailure::Denied(DenyReason::Unsupported)
                            }
                            _ => EdgeFailure::Offline,
                        });
                    } else {
                        self.ev.ctl(CtlEvent::Unavailable { action, reason });
                    }
                }
            }
        }
        if self.edges.pending() {
            if let Some(peer) = entered {
                let failure = match entry {
                    Some(true) => None,
                    Some(false) => Some(EdgeFailure::Interrupted),
                    None => Some(EdgeFailure::Relative),
                };
                self.edges
                    .resolve(failure, self.is_shared(peer), now, &self.ev);
            } else if capture_failure.is_some() || self.router.is_local() {
                if cause.is_some() {
                    self.edges.resolve(cause, false, now, &self.ev);
                } else {
                    self.edges.cancel(now);
                }
            }
        }
        if let Some(kind) = capture_failure {
            q.push_front(RouterIn::Captured(Captured::ForceLocal(
                force_reason_for_suppress_error(kind),
            )));
        } else if self.recovery.is_some() && !self.router.is_local() {
            q.push_front(RouterIn::Focus(FocusTarget::Local));
        }
    }

    fn refresh_controlling(&mut self) {
        let any = self
            .peers
            .values()
            .any(|p| p.lease.is_pending() || p.lease.is_active() || p.want.is_some());
        // H5 (K30-41): router yang masih menahan `Suppress` dianggap mengendalikan.
        let flag = controlling_flag(&self.router.focus(), any)
            || self.recovery.is_some()
            || self.router.capture_mode() == CaptureMode::Suppress;
        self.controlling.store(flag, Ordering::Release);
    }

    /// `Shutdown`: kembali lokal, akhiri semua lease, hentikan sumber.
    fn shutdown(&mut self, now: Instant) {
        let mut q = VecDeque::new();
        q.push_back(RouterIn::Captured(Captured::Chord(
            ChordAction::ReturnLocal,
        )));
        self.settle(&mut q, now);
        for p in self.peers.values_mut() {
            let out = p.lease.end(now);
            for o in &out.send {
                if let Outbound::Frame(f) = o {
                    let _ = p.mux.send_frame(*f);
                }
            }
        }
        self.members.clear();
        self.retire_source();
        for worker in self.source_workers.drain(..) {
            let _ = worker.join();
        }
        self.controlling.store(false, Ordering::Release);
    }

    fn retire_source(&mut self) {
        self.want_source = false;
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            cap.stop();
        }
    }
}

// Normal shutdown also releases leases and joins the workers. If the
// controller exits early, an adapter may still retain its event sender.
// Signal the bridge explicitly so it never depends on that sender dropping.
impl Drop for Ctl {
    fn drop(&mut self) {
        self.retire_source();
        self.controlling.store(false, Ordering::Release);
    }
}

pub(super) fn ctl_main(mut c: Ctl, rx: Receiver<CtlIn>, network: Arc<RemoteQueue<CtlIn>>) {
    loop {
        let now = Instant::now();
        let got = match c.next_deadline() {
            Some(d) => {
                let wait = d.saturating_duration_since(now);
                // Tenggat yang tak tersingkirkan `tick` tidak boleh memutar CPU.
                rx.recv_timeout(wait.max(Duration::from_millis(1)))
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(m) => {
                let m = if matches!(m, CtlIn::Network) {
                    network.pop()
                } else {
                    m
                };
                if !c.on_in(m, Instant::now()) {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                c.shutdown(Instant::now());
                return;
            }
        }
        c.tick(Instant::now());
    }
}
