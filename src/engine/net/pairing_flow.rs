//! Alur pairing sisi aktor. Pekerja jaringan melaporkan kemajuan lewat PairNetEvent.

use super::*;

/// Pemetaan `pairing::CloseReason` -> K-5 `PairingClosedReason` (kewajiban WS-11 m-3):
/// `Expired->Expired`, `AttemptsExhausted->AttemptsExhausted`, `Paired->Paired`,
/// `Cancelled|Rejected|Failed->Closed`. Sebab "ditolak"/"gagal" disampaikan lewat
/// `PairingResult.why` ("rejected"/"expired"/"failed"/"target_window_closed"), bukan lewat `PairingView`.
pub(crate) fn closed_reason(reason: CloseReason) -> PairingClosedReason {
    match reason {
        CloseReason::Expired => PairingClosedReason::Expired,
        CloseReason::AttemptsExhausted => PairingClosedReason::AttemptsExhausted,
        CloseReason::Paired => PairingClosedReason::Paired,
        CloseReason::Cancelled | CloseReason::Rejected | CloseReason::Failed => {
            PairingClosedReason::Closed
        }
    }
}

/// Hasil pairing yang harus disimpan aktor.
#[derive(Clone, Debug)]
pub(crate) struct PairedPeer {
    pub attempt: u64,
    pub paired: Paired,
    /// Izin awal dari dialog (`ConfirmPairing.perms`), disimpan atomik bersama entri.
    pub perms: Perms,
    pub make_controller: bool,
    /// `true` di pemrakarsa (`PairWith`).
    pub initiator: bool,
    /// Alamat yang berhasil di-dial (pemrakarsa) untuk `PeerRecord.addresses`.
    pub dialed: Option<RouteTarget>,
}

/// Keluaran `PairingFlow` yang diterapkan aktor secara berurutan.
#[derive(Clone, Debug)]
pub(crate) enum PairingOut {
    /// `EngineEvent::PairingPrompt`. SAS tidak boleh masuk log.
    Prompt {
        attempt: u64,
        name: String,
        code: String,
        fingerprint: String,
        initiator: bool,
    },
    /// Aktor menyimpan peer dan perubahan peran dalam satu transaksi
    /// sebelum memublikasikan kepercayaan baru.
    Paired(PairedPeer),
    /// `EngineEvent::PairingResult`.
    Result {
        attempt: u64,
        ok: bool,
        peer: Option<DeviceId>,
        why: Option<String>,
    },
    /// Jendela tertutup: aktor menutup `PairAcceptGate` dan menyegarkan `AppState.pairing`.
    WindowClosed(CloseReason),
    /// `AppState.pairing` berubah (kuota/status).
    Dirty,
}

/// Sisi jendela `PairingWindow` (penjawab): satu entri per sesi `pair/1` masuk.
struct InLink {
    link: PairLink,
    deadline: Option<Instant>,
    /// Terisi saat kode ditampilkan (pengenal untuk UI).
    attempt: Option<u64>,
    awaiting_decision: bool,
    decision: Option<(Perms, bool)>,
    /// `PairingOut::Paired` sudah dikeluarkan.
    reported: bool,
}

/// Pemrakarsa (`PairWith`): satu sekaligus.
struct OutLink {
    attempt: u64,
    deadline: Option<Instant>,
    target: Option<RouteTarget>,
    link: Option<PairLink>,
    pairing: Option<OutboundPairing>,
    awaiting_decision: bool,
    decision: Option<(Perms, bool)>,
    reported: bool,
}

/// Cara menutup satu sesi.
enum End {
    /// Putus sekarang (galat I/O, dibatalkan).
    Hard,
    /// Putus sekarang karena tenggat. Lawan hanya mengetahui EOF jika tidak ada Abort.
    TimedOut,
    /// TLS lawan menolak dengan `unknown_ca` saat jendela pemasangan tertutup.
    TargetClosed,
    /// Tuntaskan kiriman yang antre lalu tutup (selesai wajar).
    Graceful,
    /// Penghentian protokol: kirim `Abort` (bila lokal) lalu tutup.
    Abort(Abort),
}

impl End {
    fn io_failure(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::TimedOut,
            _ => Self::Hard,
        }
    }

    fn close_link(&self, link: &PairLink) {
        match self {
            Self::Hard | Self::TimedOut | Self::TargetClosed => link.close(),
            Self::Graceful => link.finish(),
            Self::Abort(abort) => match abort.to_send() {
                Some(msg) => {
                    link.send(vec![msg]);
                    link.finish();
                }
                None => link.close(),
            },
        }
    }

    fn reason(&self, prompted: bool) -> &'static str {
        match self {
            Self::TimedOut
            | Self::Abort(Abort {
                why: PairAbortReason::Timeout,
                ..
            }) if prompted => "expired",
            Self::Abort(Abort {
                why: PairAbortReason::UserRejected,
                ..
            }) => "rejected",
            Self::TargetClosed => "target_window_closed",
            _ => "failed",
        }
    }
}

#[derive(Clone, Copy)]
struct PairTimeouts {
    handshake: Duration,
    dialog: Duration,
    confirm: Duration,
}

/// Mesin alur pairing: membungkus `PairingWindow` (penjawab) dan satu
/// `OutboundPairing` (pemrakarsa), mengatur pekerja [`PairLink`], menegakkan
/// tenggat yang tidak dimiliki WS-11 (`pair_dialog_timeout`, `pair_confirm_timeout`,
/// tenggat jabat tangan sampai `Commit`), dan menyinkronkan `PairAcceptGate`.
///
/// Aturan yang ditegakkan (rujukan D-08 + kewajiban WS-11/WS-10 di papan):
/// * `open` -> `PairingWindow::open` lalu `gate.open_until(tenggat jendela)`; JANGAN
///   `gate.open()` tanpa tenggat. `close`, kedaluwarsa, 3 percobaan habis, atau
///   pairing sukses -> `gate.close()`.
/// * Aktor MENGGERAKKAN I/O: setelah tiap `step/decide` kirim `Progress.send` via
///   `PairLink::send` lalu `PairLink::read(tenggat)` kecuali sedang menunggu keputusan
///   pengguna (kode tampil) atau sesi `Done`.
/// * Tenggat: sampai `Commit` (penjawab) = `handshake_timeout`; kode tampil -> keputusan
///   = `pair_dialog_timeout`; setelah keputusan lokal -> `Confirm`/`ConfirmAck` =
///   `pair_confirm_timeout`; habis -> tutup link dan `PairingWindow::disconnected`
///   / `OutboundPairing::disconnected` (menghasilkan `Paired { pending: true }` bila
///   `Confirm` kedua sisi sudah bertukar).
/// * `PairMsg`, `CandidateView`, `Progress`, `SasCode` TIDAK pernah di-log (Debug
///   `SasCode` sudah tersamar; `PairMsg` tidak).
/// * Hanya satu pairing keluar sekaligus; `PairWith` kedua -> galat `Busy`
///   (`EngineError { code: "sibuk" }`).
pub(crate) struct PairingFlow {
    window: PairingWindow,
    gate: PairAcceptGate,
    fp_self: [u8; 32],
    name: String,
    rename_due: bool,
    outbound: Option<OutLink>,
    next_attempt: u64,
    inbound: BTreeMap<InboundId, InLink>,
    by_link: BTreeMap<PairLinkId, InboundId>,
    /// Keluaran yang muncul di luar pemanggilan yang mengembalikannya (mis. `view`/`open`);
    /// dikembalikan `tick` berikutnya. Selama tak kosong, `next_deadline` = sekarang.
    outbox: Vec<PairingOut>,
    gate_open: bool,
    last_state: Option<WindowState>,
    needs_poll: bool,
    clock: Option<Instant>,
    timeouts: PairTimeouts,
    rng: OsNonces,
}

impl PairingFlow {
    pub fn new(identity: &Identity, name: String, gate: PairAcceptGate) -> Self {
        let fp_self = identity.fingerprint();
        let defaults = NetTuning::default();
        PairingFlow {
            window: PairingWindow::new(fp_self, name.clone()),
            gate,
            fp_self,
            name,
            rename_due: false,
            outbound: None,
            next_attempt: 0,
            inbound: BTreeMap::new(),
            by_link: BTreeMap::new(),
            outbox: Vec::new(),
            gate_open: false,
            last_state: None,
            needs_poll: false,
            clock: None,
            timeouts: PairTimeouts {
                handshake: defaults.handshake_timeout,
                dialog: defaults.pair_dialog_timeout,
                confirm: defaults.pair_confirm_timeout,
            },
            rng: OsNonces,
        }
    }

    /// Tambahan: terapkan tenggat dari `NetTuning` (tes memakai nilai kecil). Tanpa
    /// pemanggilan ini berlaku nilai produksi (`NetTuning::default()`).
    pub fn set_tuning(&mut self, tuning: &NetTuning) {
        self.timeouts = PairTimeouts {
            handshake: tuning.handshake_timeout,
            dialog: tuning.pair_dialog_timeout,
            confirm: tuning.pair_confirm_timeout,
        };
    }

    /// Nama lokal berubah (dipakai `Commit`/`Nonce`); berlaku di jendela berikutnya.
    pub fn set_name(&mut self, name: String) {
        self.name = name;
        self.rename_due = true;
    }

    /// Penghitung `attempt` untuk `PairWith`/prompt (monoton dari 1).
    pub fn next_attempt(&mut self) -> u64 {
        self.next_attempt += 1;
        self.next_attempt
    }

    /// `OpenPairing` (aksi eksplisit). `Err(argumen_tidak_valid)` bila ada kandidat
    /// menunggu keputusan (`OpenError::CandidateWaiting`, F-8).
    pub fn open(&mut self, now: Instant) -> Result<(), EngineError> {
        self.clock = Some(now);
        if self.rename_due
            && self.inbound.is_empty()
            && matches!(self.window.state(now), WindowState::Closed(_))
        {
            self.window = PairingWindow::new(self.fp_self, self.name.clone());
            self.rename_due = false;
        }
        self.window.open(now).map_err(|_| {
            EngineError::new(
                codes::INVALID_ARGUMENT,
                "A pairing request is waiting for a response.",
            )
        })?;
        // Gerbang transport dibuka SAMPAI tenggat jendela (K30-16), bukan tanpa batas.
        if let WindowState::Open { until, .. } = self.window.state(now) {
            self.gate.open_until(until);
            self.gate_open = true;
        }
        self.last_state = None;
        // `PairingWindow::open` mengantre `Abort Busy` untuk sesi lama; `tick` memprosesnya.
        self.needs_poll = true;
        Ok(())
    }

    /// `ClosePairing`: `Cancelled`. Mengembalikan keluaran (mis. `WindowClosed`).
    pub fn close(&mut self, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        self.window.close(now);
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    /// `PairWith`: catat percobaan keluar yang menunggu koneksi (`attempt`).
    pub fn expect_outbound(&mut self, attempt: u64, now: Instant) -> Result<(), EngineError> {
        self.clock = Some(now);
        if self.outbound.is_some() {
            return Err(EngineError::new(
                ERR_BUSY,
                "Another outgoing pairing attempt is in progress.",
            ));
        }
        self.outbound = Some(OutLink {
            attempt,
            deadline: now.checked_add(PAIR_DIAL_BUDGET),
            target: None,
            link: None,
            pairing: None,
            awaiting_decision: false,
            decision: None,
            reported: false,
        });
        Ok(())
    }

    /// Event dari pekerja pairing.
    pub fn on_net(&mut self, ev: PairNetEvent, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        match ev {
            PairNetEvent::Inbound {
                link,
                peer_cert,
                exporter,
                ..
            } => self.on_inbound(link, peer_cert, exporter, now),
            PairNetEvent::Outbound {
                attempt,
                link,
                peer_cert,
                exporter,
                target,
            } => self.on_outbound(attempt, link, peer_cert, exporter, target, now),
            PairNetEvent::OutboundFailed { attempt, error } => {
                if self.outbound.as_ref().is_some_and(|o| o.attempt == attempt) {
                    self.end_outbound(if error.unknown_ca {
                        End::TargetClosed
                    } else {
                        End::Hard
                    });
                }
            }
            PairNetEvent::Io { link, io } => self.on_io(link, io, now),
        }
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    /// `ConfirmPairing`. `accept = false` -> `decide(false)` (Abort `UserRejected`).
    /// `attempt` tak dikenal -> `Err(argumen_tidak_valid)`.
    pub fn confirm(
        &mut self,
        attempt: u64,
        accept: bool,
        perms: Perms,
        make_controller: bool,
        now: Instant,
    ) -> Result<Vec<PairingOut>, EngineError> {
        self.clock = Some(now);
        let unknown = || EngineError::new(codes::INVALID_ARGUMENT, "Unknown pairing attempt.");
        let decision = Some((perms, make_controller));
        let inbound_id = self
            .inbound
            .iter()
            .find(|(_, il)| il.attempt == Some(attempt) && il.awaiting_decision)
            .map(|(id, _)| *id);
        if let Some(id) = inbound_id {
            match self.window.decide(id, accept, now) {
                Ok(progress) => {
                    if let Some(il) = self.inbound.get_mut(&id) {
                        il.decision = decision;
                        il.awaiting_decision = false;
                    }
                    self.on_inbound_progress(id, progress, now);
                }
                Err(abort) => self.end_inbound(id, now, End::Abort(abort)),
            }
        } else if self
            .outbound
            .as_ref()
            .is_some_and(|o| o.attempt == attempt && o.awaiting_decision)
        {
            let outcome = self
                .outbound
                .as_mut()
                .and_then(|o| o.pairing.as_mut())
                .map(|p| p.decide(accept, now));
            match outcome {
                Some(Ok(progress)) => {
                    if let Some(o) = self.outbound.as_mut() {
                        o.decision = decision;
                        o.awaiting_decision = false;
                    }
                    self.on_outbound_progress(progress, now);
                }
                Some(Err(abort)) => self.end_outbound(End::Abort(abort)),
                None => return Err(unknown()),
            }
        } else {
            return Err(unknown());
        }
        self.sync(now);
        Ok(std::mem::take(&mut self.outbox))
    }

    /// Tenggat: `PairingWindow::poll`, tenggat dialog/konfirmasi/jabat tangan.
    pub fn tick(&mut self, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        self.needs_poll = false;
        self.sync(now);
        let due: Vec<InboundId> = self
            .inbound
            .iter()
            .filter(|(_, il)| il.deadline.is_some_and(|d| d <= now))
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.end_inbound(id, now, End::TimedOut);
        }
        if self
            .outbound
            .as_ref()
            .is_some_and(|o| o.deadline.is_some_and(|d| d <= now))
        {
            self.end_outbound(End::TimedOut);
        }
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        if self.needs_poll || !self.outbox.is_empty() {
            return self.clock;
        }
        self.inbound
            .values()
            .filter_map(|il| il.deadline)
            .chain(self.outbound.as_ref().and_then(|o| o.deadline))
            .chain(self.window.next_deadline())
            .min()
    }

    /// `AppState.pairing`. `unix_ms_now` = jam dinding mesin untuk `open_until`.
    pub fn view(&mut self, now: Instant, unix_ms_now: u64) -> PairingView {
        self.clock = Some(now);
        self.sync(now);
        match self.window.state(now) {
            WindowState::Open {
                until,
                attempts_left,
            } => PairingView {
                open_until: Some(
                    unix_ms_now
                        .saturating_add(until.saturating_duration_since(now).as_millis() as u64),
                ),
                attempts_left,
                closed_reason: None,
            },
            WindowState::Closed(reason) => PairingView {
                open_until: None,
                attempts_left: 0,
                closed_reason: reason.map(closed_reason),
            },
        }
    }

    pub fn lifecycle_busy(&self) -> bool {
        self.gate_open || self.outbound.is_some() || !self.inbound.is_empty()
    }

    /// Tutup semua link dan jendela (`Shutdown`).
    pub fn shutdown(&mut self) {
        let now = Instant::now();
        for il in self.inbound.values() {
            il.link.close();
        }
        self.inbound.clear();
        self.by_link.clear();
        if let Some(link) = self.outbound.take().and_then(|o| o.link) {
            link.close();
        }
        self.window.close(now);
        self.gate.close();
        self.gate_open = false;
        self.outbox.clear();
    }

    // ---- internal ----

    fn on_inbound(
        &mut self,
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        now: Instant,
    ) {
        match self.window.accept(peer_cert, exporter, now, &mut self.rng) {
            Err(abort) => {
                // Jendela tertutup/penuh/sertifikat buruk: `Abort` lalu tutup anggun.
                if let Some(msg) = abort.to_send() {
                    link.send(vec![msg]);
                }
                link.finish();
            }
            Ok(id) => {
                // Sampai `Commit`: tenggat jabat tangan 2 detik (K30-17).
                link.read(self.timeouts.handshake);
                self.by_link.insert(link.id, id);
                self.inbound.insert(
                    id,
                    InLink {
                        link,
                        deadline: now.checked_add(self.timeouts.handshake),
                        attempt: None,
                        awaiting_decision: false,
                        decision: None,
                        reported: false,
                    },
                );
            }
        }
    }

    fn on_outbound(
        &mut self,
        attempt: u64,
        link: PairLink,
        peer_cert: CertificateDer<'static>,
        exporter: [u8; 32],
        target: Option<RouteTarget>,
        now: Instant,
    ) {
        if !self.outbound.as_ref().is_some_and(|o| o.attempt == attempt) {
            link.close();
            return;
        }
        match OutboundPairing::new(
            peer_cert,
            exporter,
            self.fp_self,
            self.name.clone(),
            &mut self.rng,
        ) {
            Ok((pairing, commit)) => {
                link.send(vec![commit]);
                link.read(self.timeouts.handshake);
                if let Some(o) = self.outbound.as_mut() {
                    o.link = Some(link);
                    o.pairing = Some(pairing);
                    o.target = target;
                    o.deadline = now.checked_add(self.timeouts.handshake);
                }
            }
            Err(_) => {
                link.close();
                self.end_outbound(End::Hard);
            }
        }
    }

    fn on_io(&mut self, link: PairLinkId, io: PairIo, now: Instant) {
        if let Some(&id) = self.by_link.get(&link) {
            match io {
                PairIo::Msg(msg) => match self.window.step(id, msg, now) {
                    Ok(progress) => self.on_inbound_progress(id, progress, now),
                    Err(abort) => self.end_inbound(id, now, End::Abort(abort)),
                },
                PairIo::Failed(kind) => self.end_inbound(id, now, End::io_failure(kind)),
                PairIo::TargetClosed => self.end_inbound(id, now, End::Hard),
            }
            return;
        }
        let ours = self
            .outbound
            .as_ref()
            .and_then(|o| o.link.as_ref())
            .is_some_and(|l| l.id == link);
        if !ours {
            return;
        }
        match io {
            PairIo::Msg(msg) => {
                let outcome = self
                    .outbound
                    .as_mut()
                    .and_then(|o| o.pairing.as_mut())
                    .map(|p| p.step(msg, now));
                match outcome {
                    Some(Ok(progress)) => self.on_outbound_progress(progress, now),
                    Some(Err(abort)) => self.end_outbound(End::Abort(abort)),
                    None => self.end_outbound(End::Hard),
                }
            }
            PairIo::Failed(kind) => self.end_outbound(End::io_failure(kind)),
            PairIo::TargetClosed => self.end_outbound(End::TargetClosed),
        }
    }

    fn on_inbound_progress(&mut self, id: InboundId, progress: pairing::Progress, now: Instant) {
        let pairing::Progress {
            send,
            prompt,
            paired,
        } = progress;
        if let Some(view) = prompt {
            let attempt = self.next_attempt();
            if let Some(il) = self.inbound.get_mut(&id) {
                il.attempt = Some(attempt);
                il.awaiting_decision = true;
                il.deadline = now.checked_add(self.timeouts.dialog);
            }
            self.outbox.push(PairingOut::Prompt {
                attempt,
                name: view.name,
                code: view.code.digits(),
                fingerprint: fp_hex(&view.fingerprint),
                initiator: view.initiator,
            });
        }
        let Some(il) = self.inbound.get_mut(&id) else {
            return;
        };
        if !send.is_empty() {
            il.link.send(send);
        }
        if let Some(paired) = paired {
            let attempt = il.attempt;
            let decision = il.decision;
            il.reported = true;
            let attempt = attempt.unwrap_or_else(|| self.next_attempt());
            self.emit_paired(attempt, paired, decision, false, None);
            self.end_inbound(id, now, End::Graceful);
            return;
        }
        if il.awaiting_decision {
            il.link.watch();
            return;
        }
        let timeout = if il.decision.is_some() {
            self.timeouts.confirm
        } else {
            self.timeouts.handshake
        };
        il.deadline = now.checked_add(timeout);
        il.link.read(timeout);
    }

    fn on_outbound_progress(&mut self, progress: pairing::Progress, now: Instant) {
        let pairing::Progress {
            send,
            prompt,
            paired,
        } = progress;
        let Some(o) = self.outbound.as_mut() else {
            return;
        };
        let attempt = o.attempt;
        if let Some(view) = prompt {
            o.awaiting_decision = true;
            o.deadline = now.checked_add(self.timeouts.dialog);
            self.outbox.push(PairingOut::Prompt {
                attempt,
                name: view.name,
                code: view.code.digits(),
                fingerprint: fp_hex(&view.fingerprint),
                initiator: view.initiator,
            });
        }
        let Some(o) = self.outbound.as_mut() else {
            return;
        };
        if let (Some(link), false) = (&o.link, send.is_empty()) {
            link.send(send);
        }
        if let Some(paired) = paired {
            o.reported = true;
            let (decision, target) = (o.decision, o.target.clone());
            self.emit_paired(attempt, paired, decision, true, target);
            self.end_outbound(End::Graceful);
            return;
        }
        if o.awaiting_decision {
            if let Some(link) = &o.link {
                link.watch();
            }
            return;
        }
        let timeout = if o.decision.is_some() {
            self.timeouts.confirm
        } else {
            self.timeouts.handshake
        };
        o.deadline = now.checked_add(timeout);
        if let Some(link) = &o.link {
            link.read(timeout);
        }
    }

    fn emit_paired(
        &mut self,
        attempt: u64,
        paired: Paired,
        decision: Option<(Perms, bool)>,
        initiator: bool,
        dialed: Option<RouteTarget>,
    ) {
        let (perms, make_controller) = decision.unwrap_or_default();
        let peer = paired.fingerprint;
        self.outbox.push(PairingOut::Paired(PairedPeer {
            attempt,
            paired,
            perms,
            make_controller,
            initiator,
            dialed,
        }));
        self.outbox.push(PairingOut::Result {
            attempt,
            ok: true,
            peer: Some(peer),
            why: None,
        });
        self.outbox.push(PairingOut::Dirty);
    }

    fn emit_failed(&mut self, attempt: u64, why: &str) {
        self.outbox.push(PairingOut::Result {
            attempt,
            ok: false,
            peer: None,
            why: Some(why.to_owned()),
        });
        self.outbox.push(PairingOut::Dirty);
    }

    /// Akhiri satu sesi masuk. `PairingWindow::disconnected` SELALU dipanggil (membebaskan
    /// slot dan menghasilkan `Paired { pending }` bila `Confirm` sudah bertukar).
    fn end_inbound(&mut self, id: InboundId, now: Instant, how: End) {
        let Some(il) = self.inbound.remove(&id) else {
            return;
        };
        self.by_link.remove(&il.link.id);
        how.close_link(&il.link);
        match self.window.disconnected(id, now) {
            Some(paired) => {
                let attempt = il.attempt.unwrap_or_else(|| self.next_attempt());
                self.emit_paired(attempt, paired, il.decision, false, None);
            }
            None if !il.reported => {
                if let Some(attempt) = il.attempt {
                    self.emit_failed(attempt, how.reason(true));
                }
            }
            None => {}
        }
    }

    /// Akhiri pairing keluar (K30-20: koneksinya ditutup engine sendiri).
    fn end_outbound(&mut self, how: End) {
        let Some(mut o) = self.outbound.take() else {
            return;
        };
        if let Some(link) = &o.link {
            how.close_link(link);
        }
        match o.pairing.as_mut().and_then(OutboundPairing::disconnected) {
            Some(paired) => self.emit_paired(o.attempt, paired, o.decision, true, o.target.take()),
            None if !o.reported => self.emit_failed(
                o.attempt,
                how.reason(o.awaiting_decision || o.decision.is_some()),
            ),
            None => {}
        }
    }

    /// Selaraskan dengan `PairingWindow`: penghentian antre, gerbang transport, dan
    /// `Dirty`/`WindowClosed`. Gerbang tertutup begitu jendela tertutup (kedaluwarsa,
    /// percobaan habis, dibatalkan, atau berpasangan).
    fn sync(&mut self, now: Instant) {
        for (id, abort) in self.window.poll(now) {
            self.end_inbound(id, now, End::Abort(abort));
        }
        let state = self.window.state(now);
        match state {
            WindowState::Open { until, .. } => {
                if !self.gate_open {
                    self.gate.open_until(until);
                    self.gate_open = true;
                }
            }
            WindowState::Closed(reason) => {
                if self.gate_open {
                    self.gate.close();
                    self.gate_open = false;
                    self.outbox.push(PairingOut::WindowClosed(
                        reason.unwrap_or(CloseReason::Cancelled),
                    ));
                }
            }
        }
        if self.last_state != Some(state) {
            self.last_state = Some(state);
            self.outbox.push(PairingOut::Dirty);
        }
    }
}

#[cfg(test)]
impl PairingFlow {
    pub(super) fn has_inbound(&self) -> bool {
        !self.inbound.is_empty()
    }

    pub(super) fn outbound_link(&self) -> Option<&PairLink> {
        self.outbound.as_ref()?.link.as_ref()
    }
}
