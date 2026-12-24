//! Thread tujuan. Memiliki sink, lease klasik dan slot para pengikut.

use super::*;
use crate::control_session::{Frame, LeaseEvent as LE, Out, Outbound, TargetLease};
use crate::lease::Control as InputControl;
use crate::proto::{Message, LEASE_FAST_DEFAULT, LEASE_SLOW_DEFAULT};
use std::collections::btree_map::Entry;
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError};

// Check the adapter's cached session state while it owns input. Waiting
// for the general OS poll can leave a silent controller captured for 2s.
const PORTAL_CHECK: Duration = Duration::from_millis(100);

/// Lease satu pengikut pointer bersama (aturan 10).
pub(super) struct Slot {
    gen: u64,
    lease: TargetLease,
    purpose: LeasePurpose,
}

/// Satu lease klasik dan satu slot per pengikut. Slot tidak dipakai ulang
/// sampai semua pelepasan tertunda selesai.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Classic,
    Shared(DeviceId),
}

#[derive(Default)]
struct HeldControls {
    by_owner: BTreeMap<Owner, BTreeSet<InputControl>>,
    // A disappearing portal can release a button without the pointer frame
    // some clients need. Remember this only for the affected lease.
    interrupted_buttons: BTreeSet<Owner>,
}

impl HeldControls {
    /// Sink OS hanya melihat Down pertama dan Up terakhir, termasuk Up
    /// sintetis saat lease berakhir. Up gagal tetap dimiliki sampai retry.
    fn dispatch(&mut self, sink: &mut dyn InputSink, owner: Owner, input: Input) -> io::Result<()> {
        match input {
            Input::Down(c) => {
                if !self.by_owner.values().any(|held| held.contains(&c)) {
                    sink.dispatch(input)?;
                }
                self.by_owner.entry(owner).or_default().insert(c);
            }
            Input::Up(c) => {
                // Down yang gagal juga memicu Up pengaman dari TargetLease.
                if !self
                    .by_owner
                    .iter()
                    .any(|(&other, held)| other != owner && held.contains(&c))
                {
                    let released = sink.dispatch(input);
                    if matches!(c, InputControl::Button(_))
                        && self
                            .by_owner
                            .get(&owner)
                            .is_some_and(|held| held.contains(&c))
                        && matches!(
                            sink.remote_input_status(),
                            Some(
                                RemoteInputStatus::Failed
                                    | RemoteInputStatus::PermissionDenied
                                    | RemoteInputStatus::Unsupported
                            )
                        )
                    {
                        self.interrupted_buttons.insert(owner);
                    }
                    released?;
                }
                if let Entry::Occupied(mut e) = self.by_owner.entry(owner) {
                    e.get_mut().remove(&c);
                    if e.get().is_empty() {
                        e.remove();
                    }
                }
            }
            _ => sink.dispatch(input)?,
        }
        Ok(())
    }

    fn shared_held(&self) -> bool {
        self.by_owner
            .keys()
            .any(|owner| matches!(owner, Owner::Shared(_)))
    }
}

/// Keadaan thread tujuan: `TargetLease` + `InputSink`. Murni terhadap waktu
/// seperti [`Ctl`].
pub(super) struct Tgt {
    pub(super) fence: Option<u64>,
    sink: Box<dyn InputSink>,
    held: HeldControls,
    /// Lease klasik tunggal (aturan lama tak berubah).
    pub(super) lease: TargetLease,
    /// Lease bersama: satu per pengikut, serentak, waktu lease per slot. Slot
    /// dibuang begitu lease-nya berakhir dan semua tutsnya terlepas.
    pub(super) shared: BTreeMap<DeviceId, Slot>,
    /// Kanal thread pengendali untuk umpan `Injected` (tidak pernah ditunggu).
    ctl: Sender<CtlIn>,
    lease_timing: LeaseTiming,
    monitors: Vec<MonitorInfo>,
    peers: BTreeMap<DeviceId, (u64, MuxHandle)>,
    /// Pemilik lease aktif (atau yang terakhir berakhir, untuk `LeaseEnded` tertunda).
    owner: Option<(DeviceId, u64)>,
    /// Tujuan permintaan terakhir; dipakai saat `Granted`.
    requested_purpose: Option<LeasePurpose>,
    /// Monitor Broadcast terpilih dari lease aktif (aturan 9).
    chosen: Option<u16>,
    ev: EvTx,
    latency: Option<Arc<LatencyLog>>,
    timings: Timings,
    /// `seq` frame input terakhir (hanya untuk log latensi).
    seq: u64,
    next_retry: Option<Instant>,
    portal_check: Option<Instant>,
    release_failed: bool,
    reset_due: bool,
}

impl Tgt {
    pub(super) fn new(
        sink: Box<dyn InputSink>,
        monitors: Vec<MonitorInfo>,
        ev: EvTx,
        latency: Option<Arc<LatencyLog>>,
        timings: Timings,
        ctl: Sender<CtlIn>,
    ) -> Tgt {
        Tgt {
            fence: None,
            sink,
            held: HeldControls::default(),
            shared: BTreeMap::new(),
            ctl,
            lease: TargetLease::new(LEASE_FAST_DEFAULT).expect("LEASE_FAST_DEFAULT sah"),
            lease_timing: LEASE_FAST_DEFAULT,
            monitors,
            peers: BTreeMap::new(),
            owner: None,
            requested_purpose: None,
            chosen: None,
            ev,
            latency,
            timings,
            seq: 0,
            next_retry: None,
            portal_check: None,
            release_failed: false,
            reset_due: false,
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.lease.next_deadline(),
            self.next_retry,
            self.portal_check,
        ]
        .into_iter()
        .flatten()
        .chain(self.shared.values().filter_map(|s| s.lease.next_deadline()))
        .min()
    }

    fn emit(&self, e: TargetEvent) {
        self.ev.ctl(CtlEvent::Target(e));
    }

    /// Jalankan `f` dengan `apply` = penggantian 0xFFFF lalu `InputSink::dispatch`.
    fn with_apply<R>(
        &mut self,
        f: impl FnOnce(&mut TargetLease, &mut dyn FnMut(Input) -> io::Result<()>) -> R,
    ) -> R {
        let chosen = self.chosen;
        let count = self.monitors.len();
        let id = self.lease.active_id();
        let seq = self.seq;
        let Tgt {
            sink,
            held,
            lease,
            latency,
            ..
        } = self;
        let mut apply = |input: Input| -> io::Result<()> {
            let input = resolve_broadcast_input(input, chosen, count)?;
            let r = held.dispatch(sink.as_mut(), Owner::Classic, input);
            if r.is_ok() {
                lat(latency, id, LatencyEvent::Dispatched, seq);
            }
            r
        };
        f(lease, &mut apply)
    }

    /// Hanya kirim pada generasi sesi yang meminta lease. Sesi yang sudah
    /// mati tidak menghalangi pelepasan tuts atau pelaporan ke aktor.
    fn send_lease(&self, peer: DeviceId, gen: u64, send: &[Outbound]) {
        let Some((_, mux)) = self.peers.get(&peer).filter(|(g, _)| *g == gen) else {
            return;
        };
        for o in send {
            let _ = match o {
                Outbound::Frame(f) => mux.send_frame(*f),
                Outbound::Msg(m) => mux.send_msg(m.clone()),
            };
        }
    }

    fn deliver(&mut self, out: Out, dest: Option<(DeviceId, u64)>) {
        if let Some((peer, gen)) = dest {
            self.send_lease(peer, gen, &out.send);
        }
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    if let Some((peer, gen)) = dest {
                        let purpose = self.requested_purpose.unwrap_or(LeasePurpose::Focus);
                        self.owner = Some((peer, gen));
                        // A late cleanup retry belongs to the previous lease.
                        self.held.interrupted_buttons.remove(&Owner::Classic);
                        self.chosen = match purpose {
                            LeasePurpose::Broadcast { monitor } => Some(monitor),
                            LeasePurpose::Focus | LeasePurpose::Follow => None,
                        };
                        lat(&self.latency, Some(id), LatencyEvent::Granted, gen);
                        self.emit(TargetEvent::LeaseStarted {
                            peer,
                            gen,
                            purpose,
                            shared: false,
                        });
                    }
                }
                LE::Ended { id, why } => {
                    self.reset_after_last_lease();
                    if let Some((peer, gen)) = self.owner {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, gen);
                        let interrupted_button =
                            self.held.interrupted_buttons.remove(&Owner::Classic);
                        self.emit(TargetEvent::LeaseEnded {
                            peer,
                            gen,
                            why,
                            shared: false,
                            interrupted_button,
                        });
                    }
                    self.chosen = None;
                }
                LE::ApplyFailed(kind) => self.emit(TargetEvent::ApplyFailed(kind)),
                LE::ReleaseFailed(kind) => self.report_release_failed(kind),
                _ => {}
            }
        }
    }

    /// Seperti `with_apply` untuk lease bersama `peer` (`None` bila tak ada
    /// slot): mencatat kontrol tertahan dan, setelah gerakan pointer, menyuapkan
    /// posisi ke thread pengendali (`CtlIn::Injected`).
    fn with_slot<R>(
        &mut self,
        peer: DeviceId,
        button_up: bool,
        f: impl FnOnce(&mut TargetLease, &mut dyn FnMut(Input) -> io::Result<()>) -> R,
    ) -> Option<R> {
        let count = self.monitors.len();
        let Tgt {
            sink, shared, held, ..
        } = self;
        let Slot { lease, .. } = shared.get_mut(&peer)?;
        let mut moved = None;
        let mut apply = |input: Input| -> io::Result<()> {
            // Lease bersama tidak pernah Broadcast: 0xFFFF tidak sah di sini.
            let input = resolve_broadcast_input(input, None, count)?;
            // Cancel BEFORE cleanup can deliver a synthetic OS button-up.
            // An actual drop also requires a successfully dispatched Up.
            const PRIMARY: InputControl = InputControl::Button(1);
            if input == Input::Up(PRIMARY) && !button_up {
                if let Some(drag) = sink.shared_drag() {
                    drag.end(peer, false);
                }
            }
            let dispatch = held.dispatch(sink.as_mut(), Owner::Shared(peer), input);
            if input == Input::Up(PRIMARY) && button_up {
                if let Some(drag) = sink.shared_drag() {
                    drag.end(peer, dispatch.is_ok());
                }
            }
            dispatch?;
            if let Some(drag) = sink.shared_drag() {
                match input {
                    Input::Down(PRIMARY) => drag.press(peer),
                    Input::Motion { dx, dy } if held.shared_held() => drag.motion(peer, dx, dy),
                    _ => {}
                }
            }
            match input {
                Input::Motion { dx, dy } => moved = Some((dx, dy)),
                Input::MoveTo { .. } => moved = Some((0, 0)),
                _ => {}
            }
            Ok(())
        };
        let r = f(lease, &mut apply);
        if let Some((dx, dy)) = moved {
            let _ = self.ctl.send(CtlIn::Injected {
                pos: self.sink.pointer(),
                dx,
                dy,
                held: self.held.shared_held(),
            });
        }
        Some(r)
    }

    /// `deliver` untuk slot `peer`: kirim ke sesi pemilik slot, terjemahkan
    /// `events` (dengan `shared: true`), lalu buang slot yang sudah tuntas.
    fn deliver_shared(&mut self, peer: DeviceId, out: Out) {
        let Some(slot) = self.shared.get(&peer) else {
            return;
        };
        let (gen, purpose) = (slot.gen, slot.purpose);
        let pending_release = slot.lease.has_pending_releases();
        self.send_lease(peer, gen, &out.send);
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    lat(&self.latency, Some(id), LatencyEvent::Granted, gen);
                    self.emit(TargetEvent::LeaseStarted {
                        peer,
                        gen,
                        purpose,
                        shared: true,
                    });
                }
                LE::Ended { id, why } => {
                    self.reset_after_last_lease();
                    lat(&self.latency, Some(id), LatencyEvent::Ended, gen);
                    // Clipboard access ends immediately. Keep the slot and the
                    // wire acknowledgement pending until the OS releases all keys.
                    if pending_release && purpose == LeasePurpose::Focus {
                        self.emit(TargetEvent::SharedFocusEnded { peer, gen });
                    }
                    // Tautan senyap: bagi pengikut itu pemegangnya hilang keras;
                    // pemegang mengumumkan diri lagi supaya ia ikut begitu pulih.
                    if why == EndReason::Expired {
                        let _ = self.ctl.send(CtlIn::FollowerExpired);
                    }
                }
                LE::ApplyFailed(kind) => self.emit(TargetEvent::ApplyFailed(kind)),
                LE::ReleaseFailed(kind) => self.report_release_failed(kind),
                _ => {}
            }
        }
        if self
            .shared
            .get(&peer)
            .is_some_and(|s| s.lease.active_conn().is_none() && !s.lease.has_pending_releases())
        {
            self.shared.remove(&peer);
            let interrupted_button = self.held.interrupted_buttons.remove(&Owner::Shared(peer));
            // LE::Ended menghentikan input segera. TargetLease baru membuat
            // LeaseEnded setelah semua tuts terlepas (mungkin lewat retry).
            // Laporkan pada saat yang sama, juga bila koneksi sudah putus.
            for o in &out.send {
                if let Outbound::Msg(Message::LeaseEnded { why, .. }) = o {
                    self.emit(TargetEvent::LeaseEnded {
                        peer,
                        gen,
                        why: *why,
                        shared: true,
                        interrupted_button,
                    });
                }
            }
        }
    }

    fn slot_op(
        &mut self,
        peer: DeviceId,
        f: impl FnOnce(&mut TargetLease, &mut dyn FnMut(Input) -> io::Result<()>) -> Out,
    ) {
        if let Some(out) = self.with_slot(peer, false, f) {
            self.deliver_shared(peer, out);
        }
    }

    /// Akhiri semua lease bersama; tuts yang ditahannya dilepas seperti lease klasik.
    fn end_shared(&mut self, why: EndReason) {
        let peers: Vec<DeviceId> = self.shared.keys().copied().collect();
        for peer in peers {
            self.slot_op(peer, |l, a| l.end(why, a));
        }
    }

    /// Sink menyimpan sisa yang harus disapu (`finish_cleanup`). Sink nyata
    /// melaporkan `cleanup_pending` selama ada kontrol tertahan, dan kontrol
    /// yang ditahan lease AKTIF (klasik maupun bersama) bukan sisa: tanpa
    /// syarat menganggur, tiap tuts/tombol dilepas paksa `RELEASE_RETRY`
    /// setelah ditekan.
    fn sink_idle(&self) -> bool {
        self.lease.active_conn().is_none()
            && self
                .shared
                .values()
                .all(|s| s.lease.active_conn().is_none())
    }

    fn sink_stale(&self) -> bool {
        self.sink_idle() && (self.reset_due || self.sink.cleanup_pending())
    }

    // Even a clean key-up can leave a partial wheel step, a click count or
    // a cached pointer position. Those belong to the previous controller.
    // Never sweep another follower's held keys during a shared session.
    fn reset_after_last_lease(&mut self) {
        if self.sink_idle() {
            self.reset_due = true;
            self.finish_idle_sink();
        }
    }

    fn finish_idle_sink(&mut self) {
        // A lease still owns any failed key-ups. Let its retry path release
        // them before clearing the adapter's remaining per-session state.
        if self.lease.has_pending_releases()
            || self.shared.values().any(|s| s.lease.has_pending_releases())
        {
            return;
        }
        match self.sink.finish_cleanup() {
            Ok(()) => self.reset_due = false,
            Err(e) => {
                self.reset_due = true;
                self.report_release_failed(e.kind());
            }
        }
    }

    /// A handoff or restart must wait for the last OS key-up, including
    /// retries from an expired or revoked classic lease.
    fn input_released(&self) -> bool {
        self.lease.active_conn().is_none()
            && !self.lease.has_pending_releases()
            && self.shared.is_empty()
            && !self.reset_due
            && !self.sink.cleanup_pending()
    }

    fn deny(&self, peer: DeviceId, why: DenyReason) {
        if let Some((_, mux)) = self.peers.get(&peer) {
            let _ = mux.send_msg(Message::LeaseDenied { why });
        }
    }

    fn report_release_failed(&mut self, kind: io::ErrorKind) {
        if !self.release_failed {
            self.release_failed = true;
            self.emit(TargetEvent::ReleaseFailed(kind));
        }
    }

    pub(super) fn on_in(&mut self, m: TgtIn, now: Instant) -> bool {
        match m {
            TgtIn::Network => unreachable!("handled by worker"),
            TgtIn::Cmd(TgtCmd::Shutdown) => {
                self.shutdown();
                return false;
            }
            TgtIn::Cmd(c) => self.on_cmd(c, now),
            TgtIn::Lease { peer, gen, item } => self.on_lease(peer, gen, item, now),
        }
        self.reschedule(now);
        true
    }

    fn end_active(&mut self, why: EndReason) {
        let out = self.with_apply(|l, a| l.end(why, a));
        let owner = self.owner;
        self.deliver(out, owner);
    }

    fn on_cmd(&mut self, cmd: TgtCmd, now: Instant) {
        match cmd {
            TgtCmd::RetryRemoteInput => {
                // Recheck on the owning thread. A resumed compositor or
                // a lease that is still releasing must never be replaced.
                if self.fence.is_none()
                    && self.input_released()
                    && self
                        .sink
                        .remote_input_status()
                        .is_some_and(RemoteInputStatus::can_retry)
                {
                    let _ = self.sink.retry_remote_input();
                }
                self.ev
                    .ctl(CtlEvent::RemoteInput(self.sink.remote_input_status()));
            }
            TgtCmd::PollSink(previous, status) => {
                let caps = self.sink.caps();
                let current = self.sink.remote_input_status();
                // A compositor can revoke the keyboard, pointer, or the
                // entire EIS session. Retire leases before readvertising.
                if (previous.keyboard && !caps.keyboard)
                    || (previous.buttons && !caps.buttons)
                    || (previous.scroll && !caps.scroll)
                    || (previous.pointer_absolute && !caps.pointer_absolute)
                    || (self.portal_check.is_some() && current != Some(RemoteInputStatus::Ready))
                {
                    self.end_active(EndReason::Error);
                    self.end_shared(EndReason::Error);
                }
                if caps != previous {
                    self.ev.ctl(CtlEvent::SinkCaps(caps));
                }
                if status != current {
                    self.ev.ctl(CtlEvent::RemoteInput(current));
                }
            }
            TgtCmd::Fence { epoch, until, ack } => {
                let idle = now < until && self.fence.is_none() && self.input_released();
                if idle {
                    self.fence = Some(epoch);
                }
                let _ = ack.send((epoch, idle));
            }
            TgtCmd::Unfence(epoch) => {
                if self.fence == Some(epoch) {
                    self.fence = None;
                }
            }
            TgtCmd::PeerUp { peer, gen, mux } => {
                if let Some(old_gen) = self.peers.get(&peer).map(|(g, _)| *g) {
                    if old_gen != gen && self.owner.is_some_and(|(p, g)| p == peer && g == old_gen)
                    {
                        let out = self.with_apply(|l, a| l.end_conn(old_gen, EndReason::Error, a));
                        let owner = self.owner;
                        self.deliver(out, owner);
                    }
                    if old_gen != gen {
                        self.slot_op(peer, |l, a| l.end_conn(old_gen, EndReason::Error, a));
                    }
                }
                self.peers.insert(peer, (gen, mux));
            }
            TgtCmd::PeerDown { peer, gen } => {
                self.slot_op(peer, |l, a| l.end_conn(gen, EndReason::Error, a));
                if self.owner.is_some_and(|(p, _)| p == peer) {
                    // Tuts yang ditahan sesi itu dilepas secara fisik (aturan 5);
                    // `LeaseEnded` tak terkirim karena sesinya sudah mati.
                    let out = self.with_apply(|l, a| l.end_conn(gen, EndReason::Error, a));
                    let owner = self.owner;
                    self.deliver(out, owner);
                }
                if self.peers.get(&peer).is_some_and(|(g, _)| *g == gen) {
                    self.peers.remove(&peer);
                }
            }
            TgtCmd::Grant {
                peer,
                gen,
                purpose,
                shared,
            } => {
                let caps = self.sink.caps();
                let session = self.sink.remote_input_status();
                if !crate::engine::sink_usable(caps)
                    || session.is_some_and(|s| s != RemoteInputStatus::Ready)
                {
                    if self.peers.get(&peer).is_some_and(|(g, _)| *g == gen) {
                        self.deny(peer, DenyReason::Unsupported);
                    }
                } else if self.fence.is_some() {
                    if self.peers.get(&peer).is_some_and(|(g, _)| *g == gen) {
                        self.deny(peer, DenyReason::Busy);
                    }
                } else {
                    if shared {
                        self.grant_shared(peer, gen, purpose, now);
                    } else {
                        self.grant(peer, gen, purpose, now);
                    }
                    if session.is_some() && !self.sink_idle() {
                        self.portal_check.get_or_insert(now + PORTAL_CHECK);
                    }
                }
            }
            TgtCmd::End { why } => {
                self.end_active(why);
                self.end_shared(why);
            }
            TgtCmd::EndShared { ack } => {
                // Host yang masih dikendalikan lease klasik tidak boleh menahan
                // inputnya (suntikan klasik akan jatuh di layar yang kursornya
                // tersembunyi): tolak tanpa mengusik pengikut; pemanggil gagal
                // diam-diam dan mencoba lagi.
                if self.lease.active_conn().is_none() && !self.lease.has_pending_releases() {
                    self.end_shared(EndReason::Released);
                }
                let _ = ack.send(self.input_released());
            }
            // Tanpa menunggu di aktor. Slot yang pelepasan tutsnya tertunda
            // diselesaikan oleh retry, lalu dilaporkan lewat LeaseEnded.
            TgtCmd::DisableShared => self.end_shared(EndReason::Released),
            TgtCmd::EndBroadcast { peer } => {
                // Only a granted Broadcast has a chosen monitor. Another
                // controller's rejected request must not change revocation.
                if self.owner.is_some_and(|(p, _)| p == peer) && self.chosen.is_some() {
                    self.end_active(EndReason::Revoked);
                }
            }
            TgtCmd::EndPeer { peer, why } => {
                if self.lease.active_conn().is_some() && self.owner.is_some_and(|(p, _)| p == peer)
                {
                    self.end_active(why);
                }
                self.slot_op(peer, |l, a| l.end(why, a));
            }
            TgtCmd::EndSlot { peer, why } => self.slot_op(peer, |l, a| l.end(why, a)),
            TgtCmd::MonitorsChanged(monitors) => {
                // Indeks `MoveTo.monitor` lawan menjadi basi hanya bila daftar id
                // berurutan berubah; perubahan geometri murni mempertahankan lease.
                if !self
                    .monitors
                    .iter()
                    .map(|m| &m.id)
                    .eq(monitors.iter().map(|m| &m.id))
                {
                    self.end_active(EndReason::MonitorsChanged);
                    self.end_shared(EndReason::MonitorsChanged);
                }
                self.sink.set_monitors(&monitors);
                self.monitors = monitors;
            }
            TgtCmd::Shutdown => {}
        }
    }

    /// Waktu lease sesi `gen` peer.
    fn timing_of(&self, peer: DeviceId, gen: u64) -> LeaseTiming {
        lock(&self.timings)
            .get(&peer)
            .filter(|(g, _)| *g == gen)
            .map(|(_, t)| *t)
            // Tak diketahui: masa terpanjang yang sah (pelepasan tetap <= 1,5 s).
            .unwrap_or(LEASE_SLOW_DEFAULT)
    }

    /// Samakan `TargetLease` dengan waktu lease sesi peer (hanya bila menganggur).
    fn sync_timing(&mut self, peer: DeviceId, gen: u64) {
        let wanted = self.timing_of(peer, gen);
        if wanted != self.lease_timing
            && self.lease.active_conn().is_none()
            && !self.lease.has_pending_releases()
        {
            if let Some(l) = TargetLease::new(wanted) {
                self.lease = l;
                self.lease_timing = wanted;
            }
        }
    }

    fn grant(&mut self, peer: DeviceId, gen: u64, purpose: LeasePurpose, now: Instant) {
        if self.peers.get(&peer).map(|(g, _)| *g) != Some(gen) {
            return;
        }
        // `request` tidak punya `apply`: bereskan kedaluwarsa dan pelepasan dulu.
        let out = self.with_apply(|l, a| l.tick(now, a));
        let owner = self.owner;
        self.deliver(out, owner);
        self.retry();
        if self.sink_stale() {
            self.deny(peer, DenyReason::Busy);
            return;
        }
        if let LeasePurpose::Broadcast { monitor } = purpose {
            if usize::from(monitor) >= self.monitors.len() {
                self.deny(peer, DenyReason::Unsupported);
                return;
            }
        }
        self.sync_timing(peer, gen);
        self.requested_purpose = Some(purpose);
        let out = self.lease.request(gen, now);
        self.deliver(out, Some((peer, gen)));
    }

    /// `Grant` lease bersama: slot baru per pengikut dengan waktu lease sesinya.
    /// Slot lama yang belum tuntas (masih aktif atau tutsnya belum terlepas) ->
    /// `Busy`. Tiap permintaan dijawab tepat satu kali (grant atau tolak).
    fn grant_shared(&mut self, peer: DeviceId, gen: u64, purpose: LeasePurpose, now: Instant) {
        if self.peers.get(&peer).map(|(g, _)| *g) != Some(gen) {
            return;
        }
        // Seperti `grant`: bereskan kedaluwarsa dan pelepasan tertunda dulu.
        self.slot_op(peer, |l, a| l.tick(now, a));
        self.retry();
        let timing = self.timing_of(peer, gen);
        let stale = self.sink_stale();
        let slot = match self.shared.entry(peer) {
            Entry::Vacant(e) if !stale => TargetLease::new(timing).map(|lease| {
                e.insert(Slot {
                    gen,
                    lease,
                    purpose,
                })
            }),
            _ => None,
        };
        let Some(slot) = slot else {
            self.deny(peer, DenyReason::Busy);
            return;
        };
        let out = slot.lease.request(gen, now);
        self.deliver_shared(peer, out);
    }

    fn on_lease(&mut self, peer: DeviceId, gen: u64, item: LeaseItem, now: Instant) {
        // Aturan 1: hanya frame dari koneksi pemilik lease aktif.
        let LeaseItem::Frame(frame) = item else {
            return;
        };
        #[cfg(feature = "dev-hooks")]
        let log = self.latency.clone();
        let on_frame = |lease: &mut TargetLease, apply: &mut dyn FnMut(Input) -> io::Result<()>| {
            #[cfg(feature = "dev-hooks")]
            let trace = match frame {
                Frame::Input { id, seq, event }
                    if lease.active_id() == Some(id)
                        && lease.next_deadline().is_some_and(|d| now < d) =>
                {
                    Some((id, seq, event))
                }
                _ => None,
            };
            lease.on_frame(frame, now, |input| {
                apply(input)?;
                #[cfg(feature = "dev-hooks")]
                if let (Some(log), Some((id, seq, event))) = (&log, trace) {
                    if input == event {
                        log.record_v2(
                            Some(id),
                            if matches!(input, Input::MoveTo { .. }) {
                                "dispatch_entry"
                            } else {
                                "dispatch"
                            },
                            seq,
                            (0, 0, 0),
                            Duration::ZERO,
                        );
                    }
                }
                Ok(())
            })
        };
        // Lease bersama peer ini; frame ber-id lain diabaikan mesinnya sendiri,
        // jadi frame yang sama aman diteruskan juga ke lease klasik di bawah.
        if let Some(slot) = self.shared.get(&peer).filter(|s| s.gen == gen) {
            let button_up = matches!(frame, Frame::Input {
                id, event: Input::Up(InputControl::Button(1)), ..
            } if slot.lease.active_id() == Some(id)
                && slot.lease.next_deadline().is_some_and(|deadline| now < deadline));
            if let Some(out) = self.with_slot(peer, button_up, on_frame) {
                self.deliver_shared(peer, out);
            }
        }
        if self.lease.active_conn() != Some(gen) || self.owner != Some((peer, gen)) {
            return;
        }
        if let Frame::Input { seq, .. } = frame {
            self.seq = seq;
        }
        let out = self.with_apply(on_frame);
        let owner = self.owner;
        self.deliver(out, owner);
    }

    pub(super) fn tick(&mut self, now: Instant) {
        if self.portal_check.is_some_and(|due| now >= due) {
            let current = self.sink.remote_input_status();
            if current == Some(RemoteInputStatus::Ready) {
                self.portal_check = Some(now + PORTAL_CHECK);
            } else {
                // Never request access or replay old input during recovery.
                self.end_active(EndReason::Error);
                self.end_shared(EndReason::Error);
                self.ev.ctl(CtlEvent::SinkCaps(self.sink.caps()));
                self.ev.ctl(CtlEvent::RemoteInput(current));
            }
        }
        if self.lease.next_deadline().is_some_and(|d| now >= d) {
            let out = self.with_apply(|l, a| l.tick(now, a));
            let owner = self.owner;
            self.deliver(out, owner);
        }
        let due: Vec<DeviceId> = self
            .shared
            .iter()
            .filter(|(_, s)| s.lease.next_deadline().is_some_and(|d| now >= d))
            .map(|(peer, _)| *peer)
            .collect();
        for peer in due {
            self.slot_op(peer, |l, a| l.tick(now, a));
        }
        if self.next_retry.is_some_and(|t| now >= t) {
            self.retry();
        }
        self.reschedule(now);
    }

    /// Ulangi pelepasan tuts dan pembersihan sink yang tertunda.
    fn retry(&mut self) {
        if self.lease.has_pending_releases() {
            match self.with_apply(|l, a| l.retry_releases(a)) {
                Ok(out) => {
                    let owner = self.owner;
                    self.deliver(out, owner);
                }
                Err(e) => self.report_release_failed(e.kind()),
            }
        }
        let pending: Vec<DeviceId> = self
            .shared
            .iter()
            .filter(|(_, s)| s.lease.has_pending_releases())
            .map(|(peer, _)| *peer)
            .collect();
        for peer in pending {
            match self.with_slot(peer, false, |l, a| l.retry_releases(a)) {
                Some(Ok(out)) => self.deliver_shared(peer, out),
                Some(Err(e)) => self.report_release_failed(e.kind()),
                None => {}
            }
        }
        if self.sink_stale() {
            self.finish_idle_sink();
        }
        self.next_retry = None;
    }

    fn reschedule(&mut self, now: Instant) {
        if self.portal_check.is_some() && self.sink_idle() {
            self.portal_check = None;
        }
        let pending = self.lease.has_pending_releases()
            || self.sink_stale()
            || self.shared.values().any(|s| s.lease.has_pending_releases());
        if pending {
            self.next_retry.get_or_insert(now + RELEASE_RETRY);
        } else {
            self.next_retry = None;
            self.release_failed = false;
        }
    }

    fn shutdown(&mut self) {
        self.end_active(EndReason::Error);
        self.end_shared(EndReason::Error);
        self.retry();
    }
}

pub(super) fn tgt_main(mut t: Tgt, rx: Receiver<TgtIn>, network: Arc<RemoteQueue<TgtIn>>) {
    loop {
        let now = Instant::now();
        let got = match t.next_deadline() {
            Some(d) => {
                let wait = d.saturating_duration_since(now);
                rx.recv_timeout(wait.max(Duration::from_millis(1)))
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(m) => {
                let m = if matches!(m, TgtIn::Network) {
                    network.pop()
                } else {
                    m
                };
                if !t.on_in(m, Instant::now()) {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                t.shutdown();
                return;
            }
        }
        t.tick(Instant::now());
    }
}
