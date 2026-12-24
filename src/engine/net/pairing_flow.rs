//! Alur pairing sisi aktor. Pekerja jaringan melaporkan kemajuan lewat PairNetEvent.

use super::*;
use crate::engine::api::{PairingDeadline, PairingProgress, PairingStatus};
use crate::engine::notice;
use crate::pair_sas::PairMsg;

/// Pemetaan `pairing::CloseReason` -> K-5 `PairingClosedReason` (kewajiban WS-11 m-3):
/// `Expired->Expired`, `AttemptsExhausted->AttemptsExhausted`, `Paired->Paired`,
/// `Cancelled|Rejected|Failed->Closed`. The window alone never determines a
/// decision. Each final result belongs to one local attempt.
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
    /// The responder's exact window session. Outgoing pairings have none.
    pub inbound: Option<InboundId>,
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
        supports_requests: bool,
    },
    Review {
        attempt: u64,
        request: Option<PairingRequest>,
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

impl PairingOut {
    fn prompt(attempt: u64, view: pairing::CandidateView, supports_requests: bool) -> Self {
        Self::Prompt {
            attempt,
            name: view.name,
            code: view.code.digits(),
            fingerprint: fp_hex(&view.fingerprint),
            initiator: view.initiator,
            supports_requests,
        }
    }
}

// An explicit review with no proposed permissions is distinct from waiting for Confirm.
struct ReceivedReview {
    request: Option<PairingRequest>,
}

/// Sisi jendela `PairingWindow` (penjawab): satu entri per sesi `pair/1` masuk.
struct InLink {
    link: PairLink,
    deadline: Option<Instant>,
    /// Terisi saat kode ditampilkan (pengenal untuk UI).
    attempt: Option<u64>,
    awaiting_decision: bool,
    review: Option<ReceivedReview>,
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
    /// A newer local access decision overrides even a pending confirmation.
    AccessChanged,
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
            Self::Hard | Self::AccessChanged | Self::TimedOut | Self::TargetClosed => link.close(),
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
            Self::TimedOut if !prompted => "connection_timeout",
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
            Self::AccessChanged => "access_changed",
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

impl PairTimeouts {
    // Each person gets one local dialog budget. The computer waiting for
    // that person's reply also allows one bounded round trip for delivery.
    fn remote_decision(self) -> Duration {
        self.dialog.saturating_add(self.confirm)
    }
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
///   = `pair_dialog_timeout`. Pada pair/2, penjawab mendapat satu tenggat dialog
///   baru saat menerima Confirm pertama. Setelahnya, pertukaran protokol
///   memakai `pair_confirm_timeout`. Habis -> tutup link dan `PairingWindow::disconnected`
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
    outgoing_status: Option<PairingProgress>,
    incoming_result: Option<PairingProgress>,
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
            outgoing_status: None,
            incoming_result: None,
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

    /// Called only after the network adapter accepted the dial. Synchronous
    /// failures have no attempt reply and must not reserve the outgoing slot.
    pub fn dial_started(&mut self, attempt: u64) {
        debug_assert_eq!(self.outbound.as_ref().map(|o| o.attempt), Some(attempt));
        self.outgoing_status = Some(PairingProgress {
            attempt,
            status: PairingStatus::Active,
        });
    }

    /// Record the same result as the event, after the local store transaction.
    /// Keep one per direction so that crossed requests cannot hide each other.
    pub fn record_result(&mut self, attempt: u64, ok: bool, why: Option<&str>) {
        let status = if ok {
            PairingStatus::Paired
        } else {
            match why {
                Some("rejected") => PairingStatus::Rejected,
                Some("expired") => PairingStatus::Expired,
                Some("access_changed") => PairingStatus::AccessChanged,
                Some(notice::STORE_FAILED) => PairingStatus::SaveFailed,
                Some("target_window_closed") => PairingStatus::TargetWindowClosed,
                Some("connection_timeout") => PairingStatus::ConnectionTimeout,
                _ => PairingStatus::Failed,
            }
        };
        let progress = Some(PairingProgress { attempt, status });
        if self
            .outgoing_status
            .is_some_and(|out| out.attempt == attempt)
        {
            self.outgoing_status = progress;
        } else {
            self.incoming_result = progress;
        }
    }

    /// Event dari pekerja pairing.
    pub fn on_net(&mut self, ev: PairNetEvent, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        match ev {
            PairNetEvent::Inbound {
                link,
                peer_cert,
                exporter,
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
                    } else if error.kind == io::ErrorKind::TimedOut {
                        End::TimedOut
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

    /// A user can dismiss the dialog and edit a peer while the other
    /// computer is reviewing. Invalidate the specific attempt in either role.
    pub fn cancel_access_change(&mut self, attempt: u64, now: Instant) -> Vec<PairingOut> {
        self.clock = Some(now);
        if self.outbound.as_ref().is_some_and(|o| o.attempt == attempt) {
            self.end_outbound(End::AccessChanged);
        } else if let Some(id) = self
            .inbound
            .iter()
            .find_map(|(&id, link)| (link.attempt == Some(attempt)).then_some(id))
        {
            self.end_inbound(id, now, End::AccessChanged);
        }
        self.sync(now);
        std::mem::take(&mut self.outbox)
    }

    /// A later, saved controller opt-out also overrides a pending opt-in.
    /// Keep pairing and the independently chosen peer grants intact.
    pub fn keep_controller_off(&mut self) {
        let incoming = self.inbound.values_mut().map(|link| &mut link.decision);
        let outgoing = self.outbound.iter_mut().map(|link| &mut link.decision);
        for (_, make_controller) in incoming.chain(outgoing).flatten() {
            *make_controller = false;
        }
    }

    pub fn save_failed(&mut self, id: InboundId) {
        self.window.save_failed(id);
    }

    /// `ConfirmPairing`. `accept = false` -> `decide(false)` (Abort `UserRejected`).
    /// `attempt` tak dikenal -> `Err(argumen_tidak_valid)`.
    pub fn confirm(
        &mut self,
        attempt: u64,
        accept: bool,
        perms: Perms,
        make_controller: bool,
        request: Option<PairingRequest>,
        now: Instant,
    ) -> Result<Vec<PairingOut>, EngineError> {
        self.clock = Some(now);
        let unknown = || EngineError::new(codes::INVALID_ARGUMENT, "Unknown pairing attempt.");
        if request.is_some()
            && !self.outbound.as_ref().is_some_and(|o| {
                accept
                    && o.attempt == attempt
                    && o.awaiting_decision
                    && o.link.as_ref().is_some_and(|l| l.supports_requests)
            })
        {
            return Err(EngineError::new(
                codes::INVALID_ARGUMENT,
                "This pairing attempt cannot send an access request.",
            ));
        }
        // Commands may be dequeued before the periodic tick. Do not let a
        // stale click replace the dialog deadline with a fresh I/O deadline.
        if self.outbound.as_ref().is_some_and(|o| {
            o.attempt == attempt && o.awaiting_decision && o.deadline.is_some_and(|d| d <= now)
        }) {
            return Ok(self.tick(now));
        }
        let decision = Some((perms, make_controller));
        let inbound_id = self
            .inbound
            .iter()
            .find(|(_, il)| il.attempt == Some(attempt) && il.awaiting_decision)
            .map(|(id, _)| *id);
        if let Some(id) = inbound_id {
            if self.inbound[&id].deadline.is_some_and(|d| d <= now) {
                return Ok(self.tick(now));
            }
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
                    self.on_outbound_progress(progress, request, now);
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

    /// Attempt numbers are local. Two computers dialing simultaneously can
    /// both see their incoming comparison as the newest. For the same peer,
    /// use a common device order so that one screen can send the request.
    /// A request already sent takes precedence over that initial order.
    fn preferred_attempt(&self) -> Option<u64> {
        let out = self.outbound.as_ref().filter(|o| o.awaiting_decision)?;
        if !self.inbound.values().any(|i| i.awaiting_decision) {
            return None;
        }
        let (id, peer) = self.window.candidate()?;
        let incoming = self.inbound.get(&id).filter(|i| i.awaiting_decision)?;
        if peer.fingerprint != out.pairing.as_ref()?.candidate()?.fingerprint {
            return None;
        }
        if incoming.review.is_some() || self.fp_self > peer.fingerprint {
            incoming.attempt
        } else {
            Some(out.attempt)
        }
    }

    /// A reloaded desktop may have missed the original prompt. Read only live
    /// candidates from the pairing sessions. Never retain a second copy of the
    /// comparison code, extend a deadline or send a decision to the other side.
    pub fn refresh_prompt(&mut self, now: Instant) -> Vec<PairingOut> {
        let mut out = self.tick(now);
        let incoming = self.window.candidate().and_then(|(id, view)| {
            let link = self.inbound.get(&id)?;
            if !link.awaiting_decision {
                return None;
            }
            Some((
                link.attempt?,
                view,
                link.link.supports_requests,
                link.review.as_ref(),
            ))
        });
        let outgoing = self.outbound.as_ref().and_then(|link| {
            if !link.awaiting_decision {
                return None;
            }
            Some((
                link.attempt,
                link.pairing.as_ref()?.candidate()?,
                link.link.as_ref()?.supports_requests,
                None,
            ))
        });
        // Keep newest-first ordering for requests from different peers.
        let preferred = self.preferred_attempt();
        if let Some((attempt, view, supports_requests, review)) = incoming
            .into_iter()
            .chain(outgoing)
            .max_by_key(|p| (Some(p.0) == preferred, p.0))
        {
            out.push(PairingOut::prompt(attempt, view, supports_requests));
            if let Some(review) = review {
                out.push(PairingOut::Review {
                    attempt,
                    request: review.request,
                });
            }
        }
        out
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
        if let Some(o) = self
            .outbound
            .as_ref()
            .filter(|o| o.deadline.is_some_and(|d| d <= now))
        {
            // The watch loop can still send an expiry reason while the
            // initiator is comparing codes. Do not leave the receiver waiting.
            self.end_outbound(if o.awaiting_decision {
                End::Abort(Abort::local(PairAbortReason::Timeout))
            } else {
                End::TimedOut
            });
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
        let incoming_attempt = self
            .inbound
            .values()
            .find_map(|link| link.attempt.filter(|_| link.awaiting_decision));
        let awaiting_decision = incoming_attempt.is_some()
            || self.outbound.as_ref().is_some_and(|o| o.awaiting_decision);
        let wall_time = |deadline: Instant| {
            unix_ms_now.saturating_add(deadline.saturating_duration_since(now).as_millis() as u64)
        };
        let (open_until, attempts_left, closed_reason) = match self.window.state(now) {
            WindowState::Open {
                until,
                attempts_left,
            } => (Some(wall_time(until)), attempts_left, None),
            // A local Confirm closes admission before the final ACK and storage
            // transaction. It cannot announce success yet.
            WindowState::Closed(reason) => (
                None,
                0,
                reason
                    .filter(|&r| r != CloseReason::Paired || !self.window.confirming())
                    .map(closed_reason),
            ),
        };
        let outgoing_review = self
            .outbound
            .as_ref()
            .filter(|o| o.awaiting_decision)
            .and_then(|o| {
                Some(PairingDeadline {
                    attempt: o.attempt,
                    until: wall_time(o.deadline?),
                })
            });
        let incoming_review = self.inbound.values().find_map(|link| {
            if !link.awaiting_decision || (link.link.supports_requests && link.review.is_none()) {
                return None;
            }
            let mut until = wall_time(link.deadline?);
            if !link.link.supports_requests {
                // Legacy peers share the original admission deadline.
                until = until.min(open_until?);
            }
            Some(PairingDeadline {
                attempt: link.attempt?,
                until,
            })
        });
        PairingView {
            open_until,
            attempts_left,
            closed_reason,
            awaiting_decision,
            incoming_attempt,
            preferred_attempt: self.preferred_attempt(),
            outgoing_status: self.outgoing_status,
            incoming_result: self.incoming_result,
            incoming_review,
            outgoing_review,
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
                        review: None,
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
                PairIo::Review(request) => {
                    let Some(il) = self.inbound.get_mut(&id) else {
                        return;
                    };
                    if !il.awaiting_decision || !il.link.supports_requests || il.review.is_some() {
                        return;
                    }
                    let (Some(attempt), Some(deadline)) =
                        (il.attempt, now.checked_add(self.timeouts.dialog))
                    else {
                        return;
                    };
                    // Hanya Confirm pertama pada dialog yang masih aktif.
                    // Jangan pernah membuka kembali gerbang koneksi masuk.
                    if self.window.set_candidate_deadline(id, now, deadline) {
                        il.review = Some(ReceivedReview { request });
                        il.deadline = Some(deadline);
                        self.outbox.push(PairingOut::Review { attempt, request });
                    }
                }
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
                    Some(Ok(progress)) => self.on_outbound_progress(progress, None, now),
                    Some(Err(abort)) => self.end_outbound(End::Abort(abort)),
                    None => self.end_outbound(End::Hard),
                }
            }
            PairIo::Failed(kind) => self.end_outbound(End::io_failure(kind)),
            PairIo::Review(_) => self.end_outbound(End::Hard),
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
                il.deadline = now.checked_add(if il.link.supports_requests {
                    self.timeouts.remote_decision()
                } else {
                    self.timeouts.dialog
                });
                if il.link.supports_requests {
                    if let Some(deadline) = il.deadline {
                        self.window.set_candidate_deadline(id, now, deadline);
                    }
                }
            }
            let supports_requests = self
                .inbound
                .get(&id)
                .is_some_and(|il| il.link.supports_requests);
            self.outbox
                .push(PairingOut::prompt(attempt, view, supports_requests));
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
            self.emit_paired(attempt, paired, decision, Some(id), None);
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

    fn on_outbound_progress(
        &mut self,
        progress: pairing::Progress,
        request: Option<PairingRequest>,
        now: Instant,
    ) {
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
            let supports_requests = o.link.as_ref().is_some_and(|link| link.supports_requests);
            self.outbox
                .push(PairingOut::prompt(attempt, view, supports_requests));
        }
        let Some(o) = self.outbound.as_mut() else {
            return;
        };
        // On pair/2 the receiver can only review after this Confirm, even
        // when no features are suggested. ConfirmAck still uses the I/O limit.
        let awaiting_review = o.link.as_ref().is_some_and(|link| link.supports_requests)
            && send.contains(&PairMsg::Confirm);
        if let (Some(link), false) = (&o.link, send.is_empty()) {
            link.send_with_request(send, request);
        }
        if let Some(paired) = paired {
            o.reported = true;
            let (decision, target) = (o.decision, o.target.clone());
            self.emit_paired(attempt, paired, decision, None, target);
            self.end_outbound(End::Graceful);
            return;
        }
        if o.awaiting_decision {
            if let Some(link) = &o.link {
                link.watch();
            }
            return;
        }
        let timeout = if awaiting_review {
            self.timeouts.remote_decision()
        } else if o.decision.is_some() {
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
        inbound: Option<InboundId>,
        dialed: Option<RouteTarget>,
    ) {
        let (perms, make_controller) = decision.unwrap_or_default();
        let peer = paired.fingerprint;
        self.outbox.push(PairingOut::Paired(PairedPeer {
            attempt,
            paired,
            perms,
            make_controller,
            inbound,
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

    /// Putus biasa setelah bertukar Confirm boleh menyimpan pending.
    /// Perubahan akses eksplisit membuang sesi, termasuk keputusan lama.
    fn end_inbound(&mut self, id: InboundId, now: Instant, how: End) {
        let Some(il) = self.inbound.remove(&id) else {
            return;
        };
        self.by_link.remove(&il.link.id);
        how.close_link(&il.link);
        let result = if matches!(how, End::AccessChanged) {
            self.window.discard(id);
            None
        } else {
            self.window.disconnected(id, now)
        };
        match result {
            Some(paired) => {
                let attempt = il.attempt.unwrap_or_else(|| self.next_attempt());
                self.emit_paired(attempt, paired, il.decision, Some(id), None);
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
        let result = if matches!(how, End::AccessChanged) {
            None
        } else {
            o.pairing.as_mut().and_then(OutboundPairing::disconnected)
        };
        match result {
            Some(paired) => self.emit_paired(o.attempt, paired, o.decision, None, o.target.take()),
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
