//! Thread pengendali. Memiliki router, sumber input dan lease keluar.

use super::*;
use crate::broadcast::TargetInput;
use crate::control_session::{ControllerLease, LeaseEvent as LE, Out, Outbound};
use crate::link::SendError;
use crate::ports::ChordAction;
use crate::proto::Message;
use crate::router::{HeldProbe, LeaseEvent as RLease, Router, RouterIn, RouterOut};
use crate::shared::{hard_deny, hard_end, Act, Belief, Shared};
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};

/// Antrean `SyncSender<Captured>` yang diberikan ke `InputSource::start`.
const CAPTURE_QUEUE: usize = 1024;
/// Batas atas item `Captured` yang belum diproses di kanal `CtlIn` sebelum jembatan menahan baca
/// (menjaga backpressure `CAPTURE_QUEUE` dan `ForceLocal(Overflow)` tanpa memblokir `CtlCmd`).
const CAPTURE_PENDING_CAP: usize = 256;
/// Selang pengecekan bendera henti jembatan capture.
const BRIDGE_POLL: Duration = Duration::from_millis(100);

/// Jembatan `Captured` -> `CtlIn::Captured` sampai `stop`, `Stopped`, atau kanal putus.
pub(super) fn bridge(
    rx: &Receiver<Captured>,
    stop: &AtomicBool,
    me: &Sender<CtlIn>,
    gen: u64,
    pending: &AtomicUsize,
) {
    loop {
        while pending.load(Ordering::Acquire) >= CAPTURE_PENDING_CAP {
            if stop.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        match rx.recv_timeout(BRIDGE_POLL) {
            Ok(c) => {
                let last = matches!(c, Captured::Stopped(_));
                if stop.load(Ordering::Acquire) {
                    return;
                }
                pending.fetch_add(1, Ordering::AcqRel);
                if me.send(CtlIn::Captured { gen, item: c }).is_err() {
                    pending.fetch_sub(1, Ordering::AcqRel);
                    return;
                }
                if last {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                // Sumber mati tanpa `Stopped` (utas capture panik) dan bukan karena kita:
                // perlakukan sebagai Fatal agar router kembali Local dan sumber dimulai ulang.
                if !stop.load(Ordering::Acquire) {
                    pending.fetch_add(1, Ordering::AcqRel);
                    if me
                        .send(CtlIn::Captured {
                            gen,
                            item: Captured::Stopped(StopReason::Fatal),
                        })
                        .is_err()
                    {
                        pending.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                return;
            }
        }
    }
}

/// Pembaca "tuts tertahan" saat sumber belum/tidak hidup: tidak pernah menahan.
struct NoHeld;

impl HeldProbe for NoHeld {
    fn any_held(&self) -> io::Result<bool> {
        Ok(false)
    }
}

fn probe(capture: &Option<Box<dyn CaptureControl>>) -> &dyn HeldProbe {
    match capture {
        Some(c) => c,
        None => &NoHeld,
    }
}

/// Satu koneksi kendali ke peer (sisi pengendali).
pub(super) struct PeerCtl {
    pub(super) gen: u64,
    mux: MuxHandle,
    lease: ControllerLease,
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
            pointer_absolute: self.pointer_absolute,
            grant_timeout: self.timing.2,
            lease_lifetime: self.timing.0,
            swap_ctrl_cmd: self.swap_ctrl_cmd,
            broadcast_approved: self.broadcast_approved,
            shared: self.shared && shared_mode,
        }
    }
}

/// Masukan router yang berarti "pengguna/OS membatalkan", bukan tenggat.
fn is_cancel(input: &RouterIn) -> bool {
    matches!(
        input,
        RouterIn::Captured(
            Captured::Chord(_)
                | Captured::ForceLocal(_)
                | Captured::Stopped(_)
                | Captured::Pointer { .. }
        ) | RouterIn::Focus(FocusTarget::Local)
            | RouterIn::BroadcastStop
            | RouterIn::PeerOffline { .. }
            | RouterIn::LayoutApplied { .. }
    )
}

#[derive(Clone, Copy)]
enum RestoreCapture {
    Release {
        activation: Option<u64>,
        at: Option<(i32, i32)>,
    },
    Observe,
}

impl RestoreCapture {
    fn run(self, cap: &dyn CaptureControl) -> io::Result<()> {
        match self {
            Self::Release { activation, at } => cap.release(activation, at),
            Self::Observe => cap.set_mode(CaptureMode::Observe),
        }
    }
}

struct CaptureRecovery {
    action: RestoreCapture,
    retries: u8,
    // None after retiring the failed source. Only a new Observe ACK can unblock it.
    next: Option<Instant>,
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
    recovery: Option<CaptureRecovery>,
    watchdog: Option<Duration>,
    pub(super) peers: BTreeMap<DeviceId, PeerCtl>,
    /// Antrean anggota Broadcast: `peer -> (req, antrean)`.
    pub(super) members: BTreeMap<DeviceId, (u64, TargetInput)>,
    last_broadcast: u64,
    pub(super) broadcast_attempt: Option<u64>,
    pending_focus: Option<(DeviceId, u64)>,
    /// Lease `Focus` yang sudah `Granted` tetapi router belum `Remote`
    /// (menunggu tuts dilepas): bila router membatalkannya karena tenggat,
    /// aktor/UI diberi `Unavailable` (K30-42).
    granted_wait: Option<(DeviceId, u64)>,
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
            recovery: None,
            watchdog,
            peers: BTreeMap::new(),
            members: BTreeMap::new(),
            last_broadcast: 0,
            broadcast_attempt: None,
            pending_focus: None,
            granted_wait: None,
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
            self.apply(outs, false, &mut q, now);
            acted = true;
        }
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
            CtlCmd::PollSource => self.poll_source(),
            CtlCmd::Fence { epoch, until, ack } => {
                let idle = now < until
                    && self.fence.is_none()
                    && self.router.is_local()
                    && !self.starting
                    && self.recovery.is_none()
                    && self.router.capture_mode() == CaptureMode::Observe
                    && self.granted_wait.is_none()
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

    /// Laporkan hasil lease `cur` ke aktor dan, untuk peer bersama, ke keyakinan
    /// (keras vs sementara: `hard_end`/`hard_deny`; tenggat lokal = keras).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn report(
        ev: &EvTx,
        belief: &mut Shared,
        shared: bool,
        peer: DeviceId,
        gen: u64,
        (req, purpose): (u64, LeasePurpose),
        outcome: LeaseOutcome,
        now: Instant,
    ) {
        // Lease Broadcast ke peer bersama tetap lease klasik: Notice dan
        // pengeluaran anggota jalan, keyakinan tidak disentuh.
        let shared = shared && !matches!(purpose, LeasePurpose::Broadcast { .. });
        let quiet = purpose == LeasePurpose::Follow
            || (shared && !matches!(outcome, LeaseOutcome::Denied(_)));
        ev.ctl(CtlEvent::LeaseOutcome {
            peer,
            gen,
            req,
            outcome,
            quiet,
        });
        if shared {
            let hard = match outcome {
                LeaseOutcome::Granted => return,
                LeaseOutcome::Denied(why) => hard_deny(why),
                LeaseOutcome::Expired => true,
                LeaseOutcome::Ended(why) => hard_end(why),
            };
            belief.on_follow_ended(peer, hard, now);
        }
    }

    // ------------------------------------------------------------ sumber

    fn control_blocked(&self) -> bool {
        self.locked || self.recovery.is_some()
    }

    fn confirm_release(&mut self) {
        if self.recovery.take().is_some() {
            self.ev.ctl(CtlEvent::Source(SourceState::Recovered));
        }
    }

    fn restore_capture(&mut self, action: RestoreCapture, now: Instant) {
        let Some(cap) = self.capture.as_deref() else {
            return;
        };
        // Releasing an obsolete barrier activation is a successful no-op.
        // Only an explicit Observe ACK can resolve that ambiguity on retry.
        let activation_only = matches!(
            action,
            RestoreCapture::Release {
                activation: Some(_),
                ..
            }
        );
        if action.run(cap).is_ok() {
            if !activation_only {
                self.confirm_release();
            }
        } else if self.recovery.is_none() {
            self.recovery = Some(CaptureRecovery {
                action: if activation_only {
                    RestoreCapture::Observe
                } else {
                    action
                },
                retries: CAPTURE_RELEASE_RETRIES,
                next: Some(now + RELEASE_RETRY),
            });
            self.ev.ctl(CtlEvent::Source(SourceState::Recovering));
        }
    }

    fn retry_release(&mut self, now: Instant, q: &mut VecDeque<RouterIn>) {
        let Some(recovery) = &mut self.recovery else {
            return;
        };
        let Some(cap) = self.capture.as_deref() else {
            recovery.next = None;
            return;
        };
        if recovery.action.run(cap).is_ok() {
            self.confirm_release();
            return;
        }
        recovery.retries -= 1;
        if recovery.retries > 0 {
            recovery.next = Some(now + RELEASE_RETRY);
            return;
        }
        // A hung adapter must not keep suppressing input while we wait for a
        // user action. Retire its bridge and require Observe on the new source.
        recovery.next = None;
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            cap.stop();
        }
        q.push_back(RouterIn::Captured(Captured::Stopped(StopReason::Fatal)));
        if self.want_source {
            self.start_source();
        }
    }

    fn poll_source(&mut self) {
        if self.source_caps != SourceCaps::default() {
            return;
        }
        // Never wait on a start worker that owns the portal consent dialog.
        let Ok(source) = self.source.try_lock() else {
            return;
        };
        let caps = source.caps();
        if caps.barriers && !caps.pointer_observe {
            self.router.enable_barriers();
            self.source_caps = caps;
            self.ev.ctl(CtlEvent::SourceCaps(caps));
        }
    }

    fn set_controller(&mut self, on: bool, q: &mut VecDeque<RouterIn>) {
        if on {
            self.want_source = true;
            if self.capture.is_none() && !self.starting {
                self.start_source();
            }
            return;
        }
        self.want_source = false;
        if let Some(cap) = self.capture.take() {
            // Sumber dianggap mati bagi router: kembali lokal tanpa memanggil `cap`.
            q.push_back(RouterIn::Captured(Captured::Stopped(StopReason::Fatal)));
            self.stop_bridge();
            cap.stop();
        }
        if !self.starting {
            self.source_off();
        }
    }

    /// Disabling capture is also a safe exit from recovery. The native
    /// control has stopped, and no pending start or bridge may outlive it.
    fn source_off(&mut self) {
        debug_assert!(!self.want_source && !self.starting && self.capture.is_none());
        if self.recovery.is_some() {
            for worker in self.source_workers.drain(..) {
                let _ = worker.join();
            }
            self.confirm_release();
        }
        self.ev.ctl(CtlEvent::Source(SourceState::Off));
    }

    fn stop_bridge(&mut self) {
        if let Some(flag) = self.bridge_stop.take() {
            flag.store(true, Ordering::Release);
        }
    }

    /// `InputSource::start` boleh memblokir (dialog izin): jalankan di pekerja
    /// yang juga menjadi jembatan `Captured` -> `CtlIn::Captured`.
    fn start_source(&mut self) {
        self.starting = true;
        self.source_gen = self.source_gen.wrapping_add(1).max(1);
        let gen = self.source_gen;
        let stop = Arc::new(AtomicBool::new(false));
        self.bridge_stop = Some(stop.clone());
        let source = self.source.clone();
        let me = self.me.clone();
        let pending = self.captured_pending.clone();
        let spawned = std::thread::Builder::new()
            .name("tetituts-src".into())
            .spawn(move || {
                let (tx, rx) = mpsc::sync_channel::<Captured>(CAPTURE_QUEUE);
                let started = lock(&source).start(tx);
                match started {
                    Ok(cap) => {
                        if me.send(CtlIn::SourceReady { gen, res: Ok(cap) }).is_ok() {
                            bridge(&rx, &stop, &me, gen, &pending);
                        }
                    }
                    Err(e) => {
                        let _ = me.send(CtlIn::SourceReady { gen, res: Err(e) });
                    }
                }
            });
        self.source_workers.retain(|worker| !worker.is_finished());
        match spawned {
            Ok(worker) => self.source_workers.push(worker),
            Err(e) => {
                self.starting = false;
                self.stop_bridge();
                self.ev
                    .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
            }
        }
    }

    fn on_source_ready(&mut self, gen: u64, r: io::Result<Box<dyn CaptureControl>>) {
        if gen != self.source_gen {
            if let Ok(cap) = r {
                cap.stop();
            }
            return;
        }
        self.starting = false;
        self.poll_source();
        if !self.want_source {
            // Disabled while start was running, possibly during recovery.
            self.stop_bridge();
            if let Ok(cap) = r {
                cap.stop();
            }
            self.source_off();
            return;
        }
        match r {
            Ok(cap) => {
                if self.recovery.is_some() {
                    if let Err(e) = cap.set_mode(CaptureMode::Observe) {
                        self.stop_bridge();
                        cap.stop();
                        self.ev
                            .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
                        return;
                    }
                    self.confirm_release();
                }
                // Galat di sini tidak fatal: sumber memakai chord/watchdog bawaannya.
                let _ = cap.set_chord(&self.chord);
                cap.set_hide_cursor(self.shared);
                let _ = cap.set_watchdog(self.watchdog);
                self.capture = Some(cap);
                self.ev
                    .ctl(CtlEvent::Source(SourceState::Started(self.source_caps)));
            }
            Err(e) => {
                self.stop_bridge();
                self.ev
                    .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
            }
        }
    }

    fn on_captured(&mut self, gen: u64, c: Captured, now: Instant, q: &mut VecDeque<RouterIn>) {
        // Sisa kiriman jembatan lama setelah sumber dimatikan/mati/diganti.
        if gen != self.source_gen || self.capture.is_none() {
            return;
        }
        if self.control_blocked() {
            match c {
                // Keep the router's pre-lock held-key bookkeeping current.
                Captured::Input {
                    input: Input::Up(_),
                    ..
                } => {}
                Captured::Input { .. } | Captured::Pointer { .. } => return,
                Captured::Activated { activation, .. } => {
                    // A barrier can already be holding the local pointer. Never
                    // let the router defer this handoff until after unlock.
                    self.restore_capture(
                        RestoreCapture::Release {
                            activation: Some(activation),
                            at: None,
                        },
                        now,
                    );
                    return;
                }
                _ => {}
            }
        }
        match &c {
            Captured::Input { input, at } => {
                self.inputs += 1;
                #[cfg(feature = "dev-hooks")]
                if let Some(log) = &self.latency {
                    log.record_v2(
                        None,
                        "capture",
                        self.inputs,
                        (self.inputs, self.inputs, 1),
                        at.elapsed(),
                    );
                }
                lat(&self.latency, None, LatencyEvent::InputIn, self.inputs);
                if let (true, Input::Motion { dx, dy }) = (self.shared, *input) {
                    // C1: hanya gerakan fisik dari jembatan capture yang boleh
                    // mengklaim (bukan `Pointer`, bukan umpan `Injected`).
                    let idle = self.router.is_local()
                        && self.router.capture_mode() == CaptureMode::Observe;
                    let acts = self.belief.on_physical_motion(dx, dy, *at, idle);
                    self.act(acts, q);
                }
            }
            Captured::Chord(_) => {
                // C2: chord darurat selagi fokus bukan lokal.
                self.claim_after |= self.router.focus() != FocusView::Local;
            }
            Captured::Stopped(why) => {
                // Bendera jembatan dulu: `cap.stop()` menjatuhkan pengirim.
                self.stop_bridge();
                if let Some(cap) = self.capture.take() {
                    cap.stop();
                }
                self.ev.ctl(CtlEvent::Source(SourceState::Stopped(*why)));
                if *why != StopReason::PermissionLost && self.recovery.is_some() && self.want_source
                {
                    self.start_source();
                }
            }
            _ => {}
        }
        q.push_back(RouterIn::Captured(c));
    }

    fn set_capture(&mut self, mode: CaptureMode) -> io::Result<()> {
        let n = u64::from(mode == CaptureMode::Suppress);
        lat(&self.latency, None, LatencyEvent::CaptureMode, n);
        self.capture
            .as_ref()
            .ok_or_else(|| io::Error::other("capture stopped"))?
            .set_mode(mode)
    }

    // ------------------------------------------------------------ router

    /// Jalankan masukan hingga tidak ada keluaran yang menghasilkan masukan baru,
    /// lalu kuras antrean Broadcast dan segarkan bendera `controlling`.
    fn settle(&mut self, q: &mut VecDeque<RouterIn>, now: Instant) {
        loop {
            while let Some(input) = q.pop_front() {
                let cancel = is_cancel(&input);
                let granted = match &input {
                    RouterIn::Lease {
                        peer,
                        req,
                        event: RLease::Granted,
                    } => Some((*peer, *req)),
                    _ => None,
                };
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
                let outs = self.router.handle(input, now, probe(&self.capture));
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
                self.apply(outs, cancel, q, now);
                if let Some((peer, req)) = granted {
                    self.note_granted(peer, req);
                }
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
            if let Some(attempt) = self.broadcast_attempt.take() {
                self.ev.ctl(CtlEvent::BroadcastEnded(attempt));
            }
        }
        self.refresh_controlling();
    }

    fn note_granted(&mut self, peer: DeviceId, req: u64) {
        let focus_lease = self
            .peers
            .get(&peer)
            .and_then(|p| p.cur)
            .is_some_and(|(r, purpose)| r == req && purpose == LeasePurpose::Focus);
        let remote = matches!(self.router.focus(), FocusView::Peer(p) if p == peer);
        if focus_lease && !remote {
            self.granted_wait = Some((peer, req));
        }
    }

    fn apply(
        &mut self,
        outs: Vec<RouterOut>,
        cancel: bool,
        q: &mut VecDeque<RouterIn>,
        now: Instant,
    ) {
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
                RouterOut::Send { peer, input } => self.send_input(peer, input, false, now, q),
                RouterOut::SendEntry { peer, input } => self.send_input(peer, input, true, now, q),
                RouterOut::EndLease { peer, req } => {
                    if self.granted_wait == Some((peer, req)) {
                        self.granted_wait = None;
                        if !cancel {
                            // Perpindahan gagal karena tenggat setelah `Granted`
                            // tertunda (tuts masih tertahan): beri tahu UI (K30-42).
                            self.ev.ctl(CtlEvent::Unavailable {
                                action: UnavailableAction::Focus(FocusTarget::Peer(peer)),
                                reason: UnavailableReason::Held,
                            });
                        }
                    }
                    self.end_lease(peer, req, now);
                }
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
                        Err(e) => capture_failure = Some(e.kind()),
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
                        }
                    }
                }
                RouterOut::FocusChanged(view) => {
                    match &view {
                        FocusView::Local => {
                            lat(&self.latency, None, LatencyEvent::FocusLocal, 0);
                            self.belief.on_became_local(now);
                        }
                        FocusView::Peer(p) => {
                            if self.granted_wait.is_some_and(|(gp, _)| gp == *p) {
                                self.granted_wait = None;
                            }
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
                    self.ev.ctl(CtlEvent::Unavailable { action, reason });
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

    // ------------------------------------------------------------ lease

    fn request_lease(
        &mut self,
        peer: DeviceId,
        req: u64,
        purpose: LeasePurpose,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        if self.fence.is_some() || self.control_blocked() {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Denied(DenyReason::Busy),
            });
            return;
        }
        let Some(p) = self.peers.get_mut(&peer) else {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Denied(DenyReason::Unsupported),
            });
            return;
        };
        p.want = Some((req, purpose));
        let out = p.lease.request(now, purpose);
        self.handle_out(peer, out, now, q);
    }

    /// Kirim isi `Out` berurutan ke mux peer lalu terjemahkan `events`
    /// `ControllerLease` menjadi masukan router dan event aktor.
    fn handle_out(&mut self, peer: DeviceId, out: Out, now: Instant, q: &mut VecDeque<RouterIn>) {
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        if out
            .msgs()
            .any(|m| matches!(m, Message::LeaseRequest { .. }))
        {
            p.cur = p.want.take();
        }
        let gen = p.gen;
        let shared = self.shared && p.shared;
        let mut overflow = false;
        for o in &out.send {
            let r = match o {
                Outbound::Frame(f) => p.mux.send_frame(*f),
                Outbound::Msg(m) => p.mux.send_msg(m.clone()),
            };
            overflow |= matches!(r, Err(SendError::Overflow | SendError::Backpressure));
        }
        let belief = &mut self.belief;
        let mut outcome = |ev: &EvTx, cur: (u64, LeasePurpose), o: LeaseOutcome| {
            // Router still needs stray grants to return the lease, but an old
            // denial or timeout must not evict a new selection of this peer.
            if matches!(cur.1, LeasePurpose::Broadcast { .. })
                && !self.router.broadcast_request(peer, cur.0)
            {
                return;
            }
            Self::report(ev, belief, shared, peer, gen, cur, o, now);
        };
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    if let Some(cur @ (req, _)) = p.cur {
                        lat(&self.latency, Some(id), LatencyEvent::Granted, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Granted,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Granted);
                    }
                }
                LE::Ended { id, why } => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Ended(why),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Ended(why));
                    }
                    self.members.remove(&peer);
                }
                LE::Denied { why } => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(why),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Denied(why));
                    }
                }
                LE::Expired(_) => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        lat(&self.latency, None, LatencyEvent::Expired, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Expired);
                    }
                    self.members.remove(&peer);
                }
                LE::CloseConnection => {
                    self.ev.ctl(CtlEvent::LinkFault {
                        peer,
                        gen,
                        fault: LinkFault::Redial,
                    });
                    // Permintaan yang ditahan tidak akan pernah terkirim.
                    if let Some(cur @ (req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Expired);
                    }
                }
                LE::Held => {}
                LE::Busy => {
                    if let Some(cur @ (req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(DenyReason::Busy),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Denied(DenyReason::Busy));
                    }
                }
                LE::ApplyFailed(_) | LE::ReleaseFailed(_) => {}
            }
        }
        if overflow {
            self.overflow(peer, now, q);
        }
    }

    /// Router meminta mengakhiri lease `req` ke `peer`.
    fn end_lease(&mut self, peer: DeviceId, req: u64, now: Instant) {
        // Anggota Broadcast: router menaruh `Up` terakhir di antreannya tepat sebelum
        // `EndLease`; kirim dulu agar tuts di tujuan dilepas, bukan menunggu masa lease.
        if self.members.get(&peer).is_some_and(|(id, _)| *id == req) {
            let (_, queue) = self
                .members
                .remove(&peer)
                .expect("matching Broadcast member");
            if let Some(id) = self.peers.get(&peer).and_then(|p| p.lease.active_id()) {
                let mux = &self.peers[&peer].mux;
                while let Ok(input) = queue.try_recv() {
                    if mux.send_input(id, input).is_err() {
                        break;
                    }
                }
            }
        }
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        if p.want.is_some_and(|(pending, _)| pending == req) {
            p.want = None;
            p.lease.cancel_queued();
            return;
        }
        let Some(cur) = p.cur.filter(|(r, _)| *r == req) else {
            return;
        };
        let was_active = p.lease.active_id();
        let out = p.lease.end(now);
        p.cur = None;
        if let Some(id) = was_active {
            p.ending = Some((id, cur));
        }
        // `End` (bila ada) hanya upaya terbaik.
        for o in &out.send {
            if let Outbound::Frame(f) = o {
                let _ = p.mux.send_frame(*f);
            }
        }
    }

    /// Antrean tinggi mux penuh (aturan 5): akhiri lease peer itu, laporkan
    /// `Expired` ke router (fokus kembali lokal / anggota Broadcast dikeluarkan).
    fn overflow(&mut self, peer: DeviceId, now: Instant, q: &mut VecDeque<RouterIn>) {
        self.members.remove(&peer);
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        let out = p.lease.end(now);
        for o in &out.send {
            if let Outbound::Frame(f) = o {
                let _ = p.mux.send_frame(*f);
            }
        }
        p.ending = None;
        let gen = p.gen;
        let shared = self.shared && p.shared;
        if let Some(cur @ (req, _)) = p.cur.take().or_else(|| p.want.take()) {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Expired,
            });
            let expired = LeaseOutcome::Expired;
            Self::report(
                &self.ev,
                &mut self.belief,
                shared,
                peer,
                gen,
                cur,
                expired,
                now,
            );
        }
        self.ev.ctl(CtlEvent::LinkFault {
            peer,
            gen,
            fault: LinkFault::Overflow,
        });
    }

    fn send_input(
        &mut self,
        peer: DeviceId,
        input: Input,
        entry: bool,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        let Some(p) = self.peers.get(&peer) else {
            return;
        };
        // Lease sudah mati (router akan segera diberi tahu): jangan kirim.
        let Some(id) = p.lease.active_id() else {
            return;
        };
        #[cfg(feature = "dev-hooks")]
        if let Some(log) = &self.latency {
            let n = if entry { 0 } else { self.routing_capture };
            let trace = crate::link::InputTrace {
                log: log.clone(),
                first: n,
                last: n,
                count: u64::from(n != 0),
            };
            if matches!(
                p.mux.send_traced_input(id, input, entry, trace),
                Err(SendError::Overflow | SendError::Backpressure)
            ) {
                self.overflow(peer, now, q);
            }
            return;
        }
        let result = if entry {
            p.mux.send_entry_input(id, input)
        } else {
            p.mux.send_input(id, input)
        };
        match result {
            Err(SendError::Overflow | SendError::Backpressure) => self.overflow(peer, now, q),
            Ok(()) | Err(SendError::Closed) => {}
        }
    }

    /// Kuras antrean anggota Broadcast (aturan 6): anggota lambat dikeluarkan
    /// tanpa menahan yang lain.
    fn drain_members(&mut self, now: Instant, q: &mut VecDeque<RouterIn>) {
        if self.members.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        let mut slow = Vec::new();
        for (peer, (_, queue)) in &self.members {
            let Some(p) = self.peers.get(peer) else {
                gone.push(*peer);
                continue;
            };
            loop {
                match queue.try_recv() {
                    Ok(input) => {
                        let Some(id) = p.lease.active_id() else {
                            continue;
                        };
                        match p.mux.send_input(id, input) {
                            Ok(()) => {}
                            Err(SendError::Closed) => break,
                            Err(_) => {
                                slow.push(*peer);
                                break;
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        gone.push(*peer);
                        break;
                    }
                }
            }
        }
        for peer in gone {
            self.members.remove(&peer);
        }
        for peer in slow {
            self.overflow(peer, now, q);
        }
    }

    fn on_lease(
        &mut self,
        peer: DeviceId,
        gen: u64,
        item: LeaseItem,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        if let LeaseItem::Msg(Message::Holder { holder, epoch }) = item {
            // Keyakinan pemegang dari peer bersama pada sesi yang masih berlaku.
            if self.is_shared(peer) && self.peers[&peer].gen == gen {
                let acts = self
                    .belief
                    .on_holder_msg(peer, Belief { epoch, holder }, now);
                self.act(acts, q);
            }
            return;
        }
        let shared = self.is_shared(peer);
        let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) else {
            return;
        };
        if let LeaseItem::Msg(Message::LeaseEnded { id, why }) = &item {
            if let Some((eid, cur @ (req, _))) = p.ending {
                if eid == *id {
                    // Pengakuan atas `End` kita: `ControllerLease` mengabaikannya
                    // (sudah Idle), router (A -> B) justru menunggunya.
                    p.ending = None;
                    lat(&self.latency, Some(eid), LatencyEvent::Ended, req);
                    q.push_back(RouterIn::Lease {
                        peer,
                        req,
                        event: RLease::Ended(*why),
                    });
                    let ended = LeaseOutcome::Ended(*why);
                    if matches!(cur.1, LeasePurpose::Broadcast { .. })
                        && !self.router.broadcast_request(peer, req)
                    {
                        // The actor must retire the old lease by request ID.
                        // It must not report an eviction in a newer Broadcast.
                        self.ev.ctl(CtlEvent::LeaseOutcome {
                            peer,
                            gen,
                            req,
                            outcome: ended,
                            quiet: true,
                        });
                    } else {
                        Self::report(
                            &self.ev,
                            &mut self.belief,
                            shared,
                            peer,
                            gen,
                            cur,
                            ended,
                            now,
                        );
                    }
                }
            }
        }
        let out = match item {
            LeaseItem::Frame(f) => p.lease.on_frame(f, now),
            LeaseItem::Msg(m) => p.lease.on_message(&m, now),
        };
        self.handle_out(peer, out, now, q);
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
        self.want_source = false;
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            cap.stop();
        }
        for worker in self.source_workers.drain(..) {
            let _ = worker.join();
        }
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
